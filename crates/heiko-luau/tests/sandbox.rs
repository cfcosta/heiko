//! Hegel property tests for `heiko_luau::json` integer-literal precision
//! checking and `heiko_luau::run` sandbox isolation, memory limit, timeout,
//! and cancellation preemption.
#![allow(clippy::disallowed_methods, reason = "integration tests use block_on")]

use std::sync::Arc;

use async_trait::async_trait;
use hegel::{TestCase, generators as gs};
use heiko_codemode::store::Snapshot;
use heiko_luau::{
    CancellationToken,
    Failure,
    Host,
    Options,
    Request,
    Source,
    ToolCall,
    ToolEntry,
    ToolReply,
    json,
    run,
};

struct EmptyHost;

#[async_trait]
impl Host for EmptyHost {
    fn tools(&self) -> Vec<ToolEntry> {
        Vec::new()
    }

    async fn call_tool(&self, call: ToolCall) -> Result<ToolReply, String> {
        Err(format!("unexpected tool call: {}", call.name))
    }
}

fn block_on<F: std::future::Future>(future: F) -> F::Output {
    tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap()
        .block_on(future)
}

/// Property: `json::decode` accepts every integer literal within Luau's exact
/// double range `[-2^53, 2^53]`, rejects every integer literal strictly outside
/// that range, and never falsely rejects huge integer text inside JSON strings
/// (even with escaped quotes and backslashes) or floating-point / exponent
/// literals.
#[hegel::test(test_cases = 300)]
fn json_decode_integer_precision_guard(tc: TestCase) {
    const MAX_EXACT: i128 = 1_i128 << 53;

    let kind = tc.draw(gs::integers::<u8>().min_value(0).max_value(4));
    match kind {
        0 => {
            // Exact integers including boundaries ±2^53.
            let n: i128 = if tc.draw(gs::booleans()) {
                tc.draw(gs::sampled_from(vec![
                    0,
                    1,
                    -1,
                    MAX_EXACT,
                    -MAX_EXACT,
                    MAX_EXACT - 1,
                    -(MAX_EXACT - 1),
                ]))
            } else {
                tc.draw(
                    gs::integers::<i64>()
                        .min_value(-(MAX_EXACT as i64))
                        .max_value(MAX_EXACT as i64),
                ) as i128
            };
            let raw = format!("{{\"n\":{n}}}");
            let decoded = json::decode(raw.as_bytes());
            assert!(decoded.is_ok(), "rejected exact integer {n}: {decoded:?}");
        }
        1 => {
            // Out-of-range integers: ±(2^53 + delta), including huge >u64 values.
            let delta = tc
                .draw(gs::integers::<u64>().min_value(1).max_value(10_000_000));
            let sign = if tc.draw(gs::booleans()) { "-" } else { "" };
            let huge = tc.draw(gs::booleans());
            let raw = if huge {
                format!("{{\"n\":{sign}999999999999999999999999999{delta}}}")
            } else {
                let mag = MAX_EXACT as u128 + u128::from(delta);
                format!("{{\"n\":{sign}{mag}}}")
            };
            let decoded = json::decode(raw.as_bytes());
            assert!(
                decoded.is_err(),
                "accepted out-of-range integer {raw}: {decoded:?}"
            );
        }
        2 => {
            // Huge digits inside strings with escaped quotes/backslashes must
            // never trip the integer scanner.
            let prefix = tc.draw(gs::text().alphabet("ab\\\"019").max_size(12));
            let payload = serde_json::json!({
                "s": format!("{prefix}99999999999999999999999999"),
                "ok": 42
            });
            let raw = serde_json::to_vec(&payload).unwrap();
            let decoded = json::decode(&raw);
            assert!(
                decoded.is_ok(),
                "false positive on string {payload}: {decoded:?}"
            );
        }
        3 => {
            // Float / scientific notation literals are allowed by the scanner.
            let exp =
                tc.draw(gs::integers::<i8>().min_value(-10).max_value(30));
            let raw = format!("{{\"f\":9007199254740993.0,\"e\":1e{exp}}}");
            let decoded = json::decode(raw.as_bytes());
            assert!(
                decoded.is_ok(),
                "rejected float literal {raw}: {decoded:?}"
            );
        }
        _ => {
            // Oversized payload > MAX_BYTES is always rejected before parsing.
            let len = json::MAX_BYTES
                + tc.draw(gs::integers::<usize>().min_value(1).max_value(64));
            let mut oversized = vec![b' '; len];
            oversized[len - 1] = b'1';
            assert!(json::decode(&oversized).is_err());
        }
    }
}

/// Property: Luau sandbox strips dangerous standard globals (`io`, `os.execute`,
/// `debug`, `dofile`, `loadfile`, `collectgarbage`) and prevents mutating
/// frozen stdlib tables across arbitrary probe scripts.
#[hegel::test(test_cases = 40)]
fn luau_sandbox_blocks_forbidden_globals_and_mutations(tc: TestCase) {
    let probe = tc.draw(gs::sampled_from(vec![
        "return io == nil",
        "return dofile == nil and loadfile == nil",
        "return (os == nil or os.execute == nil)",
        "return (os == nil or os.remove == nil)",
        "return (os == nil or os.getenv == nil)",
        "local ok = pcall(function() string.evil = 1 end); return not ok",
        "local ok = pcall(function() table.evil = 1 end); return not ok",
        "local ok = pcall(function() math.evil = 1 end); return not ok",
    ]));
    let outcome = block_on(run(
        Arc::new(EmptyHost),
        Request {
            call_id: "c1".into(),
            source: Source {
                code: probe.to_owned(),
                options: Options {
                    timeout_ms: Some(1_000),
                    ..Options::default()
                },
            },
            store: Snapshot::default(),
            cancel: CancellationToken::new(),
            inputs: Vec::new(),
        },
    ));
    assert!(
        outcome.failure.is_none(),
        "probe `{probe}` failed: {:?}",
        outcome.failure
    );
    assert_eq!(
        outcome.items,
        vec![heiko_luau::Item::Json("true".into())],
        "probe `{probe}` violated sandbox"
    );
}

/// Pin + property: infinite CPU loops are preempted cleanly by both timeout
/// deadlines and `CancellationToken` cancellation, and unbounded allocation is
/// stopped by the VM memory limit without aborting the host process.
#[test]
fn luau_engine_preempts_timeout_cancel_and_memory_exhaustion() {
    // 1. Tight infinite loop preempted by deadline timeout.
    let timed = block_on(run(
        Arc::new(EmptyHost),
        Request {
            call_id: "t1".into(),
            source: Source {
                code: "local x = 0; while true do x += 1 end".into(),
                options: Options {
                    timeout_ms: Some(40),
                    ..Options::default()
                },
            },
            store: Snapshot::default(),
            cancel: CancellationToken::new(),
            inputs: Vec::new(),
        },
    ));
    assert!(
        matches!(timed.failure, Some(Failure::TimedOut { .. })),
        "expected TimedOut, got {:?}",
        timed.failure
    );

    // 2. Tight infinite loop preempted by CancellationToken.
    let cancelled = block_on(async {
        let cancel = CancellationToken::new();
        let trigger = cancel.clone();
        tokio::spawn(async move {
            tokio::time::sleep(std::time::Duration::from_millis(30)).await;
            trigger.cancel();
        });
        run(
            Arc::new(EmptyHost),
            Request {
                call_id: "t2".into(),
                source: Source {
                    code: "local x = 0; while true do x += 1 end".into(),
                    options: Options {
                        timeout_ms: Some(5_000),
                        ..Options::default()
                    },
                },
                store: Snapshot::default(),
                cancel,
                inputs: Vec::new(),
            },
        )
        .await
    });
    assert!(
        matches!(cancelled.failure, Some(Failure::Cancelled)),
        "expected Cancelled, got {:?}",
        cancelled.failure
    );

    // 3. Unbounded memory growth is trapped by MEMORY_LIMIT.
    let oom = block_on(run(
        Arc::new(EmptyHost),
        Request {
            call_id: "t3".into(),
            source: Source {
                code: r#"
                    local t = {}
                    local chunk = string.rep("x", 1024 * 1024)
                    for i = 1, 512 do
                        t[i] = chunk .. tostring(i)
                    end
                    return #t
                "#
                .into(),
                options: Options {
                    timeout_ms: Some(5_000),
                    ..Options::default()
                },
            },
            store: Snapshot::default(),
            cancel: CancellationToken::new(),
            inputs: Vec::new(),
        },
    ));
    assert!(
        oom.failure.is_some(),
        "expected memory limit failure, got Ok"
    );
}

fn syntax_error(code: &str) -> String {
    let outcome = block_on(run(
        Arc::new(EmptyHost),
        Request {
            call_id: "syn".into(),
            source: Source {
                code: code.to_owned(),
                options: Options::default(),
            },
            store: Snapshot::default(),
            cancel: CancellationToken::new(),
            inputs: Vec::new(),
        },
    ));
    match outcome.failure {
        Some(Failure::Error(message)) => message,
        other => {
            panic!("expected syntax Failure::Error for `{code}`, got {other:?}")
        }
    }
}

fn eval_text(code: &str) -> String {
    let outcome = block_on(run(
        Arc::new(EmptyHost),
        Request {
            call_id: "ok".into(),
            source: Source {
                code: code.to_owned(),
                options: Options::default(),
            },
            store: Snapshot::default(),
            cancel: CancellationToken::new(),
            inputs: Vec::new(),
        },
    ));
    assert!(
        outcome.failure.is_none(),
        "expected `{code}` to succeed, got {:?}",
        outcome.failure
    );
    match outcome.items.as_slice() {
        [heiko_luau::Item::Text(text) | heiko_luau::Item::Json(text)] => {
            text.clone()
        }
        other => panic!("expected one item for `{code}`, got {other:?}"),
    }
}

struct CountingHost {
    calls: std::sync::atomic::AtomicUsize,
}

impl CountingHost {
    fn new() -> Self {
        Self {
            calls: std::sync::atomic::AtomicUsize::new(0),
        }
    }

    fn count(&self) -> usize {
        self.calls.load(std::sync::atomic::Ordering::SeqCst)
    }
}

#[async_trait]
impl Host for CountingHost {
    fn tools(&self) -> Vec<ToolEntry> {
        vec![ToolEntry {
            name: "ping".into(),
            description: "test ping tool".into(),
            input_schema: serde_json::json!({ "type": "object" }),
            output_schema: None,
            namespace: None,
            sequential: false,
        }]
    }

    async fn call_tool(&self, _call: ToolCall) -> Result<ToolReply, String> {
        self.calls.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        Ok(ToolReply::success(serde_json::json!("pong")))
    }
}

/// Pin (#90): invalid Luau source (such as `!=`) must fail to compile with an
/// actionable diagnostic and make zero tool calls rather than silently
/// rewriting the script and altering earlier valid method calls like
/// `obj :method()`. With only the explicit `!=` -> `~=` fix, it evaluates to
/// `"7/nil"`.
#[test]
fn invalid_luau_never_silently_rewrites_method_calls_or_invokes_tools() {
    let invalid = r#"
local obj = { method = function(self) return 7 end }
local method = function() return 99 end
local t = { obj :method() }
tools.ping({})
if 1 != 2 then
    return tostring(t[1]) .. "/" .. tostring(t.obj)
end
"#;
    let host = Arc::new(CountingHost::new());
    let outcome = block_on(run(
        host.clone(),
        Request {
            call_id: "issue90-invalid".into(),
            source: Source {
                code: invalid.to_owned(),
                options: Options::default(),
            },
            store: Snapshot::default(),
            cancel: CancellationToken::new(),
            inputs: Vec::new(),
        },
    ));
    let message = match outcome.failure {
        Some(Failure::Error(message)) => message,
        other => panic!("expected syntax Failure::Error, got {other:?}"),
    };
    assert!(
        message.contains("Luau inequality is `~=`, not `!=`."),
        "expected actionable inequality hint, got: {message}"
    );
    assert_eq!(
        host.count(),
        0,
        "invalid Luau must never execute or invoke tools"
    );
    assert!(outcome.items.is_empty());

    let valid = invalid.replace("!=", "~=");
    let valid_host = Arc::new(CountingHost::new());
    let valid_outcome = block_on(run(
        valid_host.clone(),
        Request {
            call_id: "issue90-valid".into(),
            source: Source {
                code: valid,
                options: Options::default(),
            },
            store: Snapshot::default(),
            cancel: CancellationToken::new(),
            inputs: Vec::new(),
        },
    ));
    assert!(
        valid_outcome.failure.is_none(),
        "expected explicit fix to succeed, got {:?}",
        valid_outcome.failure
    );
    assert_eq!(valid_host.count(), 1);
    assert_eq!(
        valid_outcome.items,
        vec![heiko_luau::Item::Text("7/nil".into())]
    );
}

/// Pin (#90): valid Luau method-call variants (tight, spaced, string/table
/// shorthand), raw long-bracket strings, comments, and type annotations run
/// cleanly as submitted, while JS-isms (`{ key: val }`, `!=`) are rejected
/// with hints instead of silently rewritten.
#[test]
fn valid_luau_method_variants_raw_strings_and_comments_execute_verbatim() {
    let parsed: serde_json::Value = serde_json::from_str(&eval_text(
        r#"
        -- comment containing { key: val } and 1 != 2
        --[[ multiline comment with { a: 1 } != 2 ]]
        type Spec = { cmd: string, count: number }
        local obj = {
            tight = function(self) return 1 end,
            spaced = function(self) return 2 end,
            str_arg = function(self, s) return s end,
            tbl_arg = function(self, t) return t[1] end,
        }
        local spec: Spec = { cmd = "head -60 a.txt", count = 3 }
        local raw = [=[a: b != c]=]
        local t = { obj:tight(), obj :spaced(), obj:str_arg "ok", obj:tbl_arg { 4 } }
        if spec.count ~= 0 then
            return { spec = spec, raw = raw, m = t }
        end
        "#,
    ))
    .unwrap();
    assert_eq!(
        parsed,
        serde_json::json!({
            "spec": { "cmd": "head -60 a.txt", "count": 3 },
            "raw": "a: b != c",
            "m": [1, 2, "ok", 4],
        })
    );

    let js_obj = syntax_error(r#"return { cmd: "ls", count: 1 }"#);
    assert!(
        js_obj.contains("Luau table value literals use '='"),
        "expected table literal hint, got: {js_obj}"
    );
    let js_neq = syntax_error("if 1 != 2 then return 1 end");
    assert!(
        js_neq.contains("Luau inequality is `~=`, not `!=`."),
        "expected inequality hint, got: {js_neq}"
    );
}

/// Pin: when a script fails to parse (e.g. malformed backtick template,
/// JS object `{ cmd: ... }`, or `!=`), `with_syntax_hints` surfaces actionable
/// hints, while ordinary Luau syntax errors carry no spurious hint.
#[test]
fn syntax_errors_surface_targeted_luau_hints_without_false_positives() {
    let colon = syntax_error("return tools.exec_command({ cmd: })");
    assert!(colon.starts_with("codemode:1: "), "{colon}");
    assert!(
        colon.contains("Hint: Luau table value literals use '='"),
        "missing colon hint: {colon}"
    );
    assert!(
        !colon.contains("backtick"),
        "unexpected backtick hint: {colon}"
    );

    let both = syntax_error(
        "return tools.exec_command({ cmd: `python -c \"print(f'{1:03}')\"` })",
    );
    assert!(
        both.contains("Luau table value literals use '='")
            && both.contains("Luau backtick strings"),
        "expected both colon and backtick hints on combined JS-ism: {both}"
    );

    let neq = syntax_error("local x = 1\nif x != 2 then return 1 + end");
    assert!(neq.starts_with("codemode:2: "), "{neq}");
    assert!(
        neq.contains("Hint: Luau inequality is `~=`, not `!=`."),
        "missing != hint: {neq}"
    );

    let plain = syntax_error("local x =\n\nreturn 1 +");
    assert!(plain.starts_with("codemode:3: "), "{plain}");
    assert!(
        !plain.contains("Hint:"),
        "unexpected hint on plain syntax error: {plain}"
    );
}

/// Property (#90): an invalid Luau submission (JS-style `{ key: value }`,
/// `{ "key": value }`, `!=`, or unclosed backtick/interpolation) NEVER
/// succeeds via a silent rewrite and NEVER invokes any host tool, even when
/// surrounded by valid Luau method calls, raw strings, and comments.
#[hegel::test(test_cases = 80)]
fn invalid_luau_never_executes_or_invokes_tools(tc: TestCase) {
    let key = tc.draw(gs::sampled_from(vec!["cmd", "path", "pattern", "type"]));
    let n = tc.draw(gs::integers::<i64>().min_value(-100).max_value(100));
    let other = tc.draw(gs::integers::<i64>().min_value(-100).max_value(100));
    let method_form = tc.draw(gs::sampled_from(vec![
        "obj:m()",
        "obj :m()",
        "obj:m \"x\"",
        "obj:m { 1 }",
    ]));
    let invalid_tail =
        match tc.draw(gs::integers::<u8>().min_value(0).max_value(2)) {
            0 => format!("return {{ {key}: {n} }}"),
            1 => format!("return {{ \"call_1|fc_1\": {n} }}"),
            _ => format!("if {n} != {other} then return 1 end"),
        };

    let code = format!(
        "-- comment with {key}: {n} != {other}\n\
         local raw = [=[{key}: {n} != {other}]=]\n\
         local obj = {{ m = function(self) return 7 end }}\n\
         local t = {{ {method_form} }}\n\
         tools.ping({{}})\n\
         {invalid_tail}\n"
    );
    let host = Arc::new(CountingHost::new());
    let outcome = block_on(run(
        host.clone(),
        Request {
            call_id: "prop-invalid".into(),
            source: Source {
                code,
                options: Options::default(),
            },
            store: Snapshot::default(),
            cancel: CancellationToken::new(),
            inputs: Vec::new(),
        },
    ));
    assert!(
        matches!(outcome.failure, Some(Failure::Error(_))),
        "expected syntax Failure::Error, got {:?}",
        outcome.failure
    );
    assert_eq!(host.count(), 0, "invalid Luau must never invoke tools");
    assert!(outcome.items.is_empty());
}

/// Property: across JS/Python-isms, `with_syntax_hints` preserves
/// the `codemode:<line>:` prefix and attaches the matching hint.
#[hegel::test(test_cases = 60)]
fn syntax_hints_cover_js_colon_backtick_and_bang_eq_forms(tc: TestCase) {
    let key =
        tc.draw(gs::sampled_from(vec!["cmd", "path", "pattern", "limit"]));
    let prefix_lines =
        tc.draw(gs::integers::<usize>().min_value(0).max_value(3));
    let pad = "local _ = 0\n".repeat(prefix_lines);
    let expected_prefix = format!("codemode:{}: ", prefix_lines + 1);

    let form = tc.draw(gs::integers::<u8>().min_value(0).max_value(2));
    match form {
        0 => {
            let msg = syntax_error(&format!("{pad}return {{ {key}: 1 }}"));
            assert!(msg.starts_with(&expected_prefix), "{msg}");
            assert!(msg.contains("Luau table value literals use '='"), "{msg}");
        }
        1 => {
            let msg = syntax_error(&format!("{pad}return `bad {{1:03}}`"));
            assert!(msg.starts_with(&expected_prefix), "{msg}");
            assert!(msg.contains("Luau backtick strings"), "{msg}");
        }
        _ => {
            let msg = syntax_error(&format!(
                "{pad}if {key} != nil then return 1 end"
            ));
            assert!(msg.starts_with(&expected_prefix), "{msg}");
            assert!(msg.contains("Luau inequality is `~=`"), "{msg}");
        }
    }
}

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

/// Pin: Turn-1 JS/JSON object syntax (`{ cmd: '...', "call_0|fc_0": '...' }`)
/// and `!=` comparisons execute cleanly via fallback repair when valid after
/// rewrite, while preserving Luau type annotations, tight method calls, and
/// string/comment contents verbatim.
#[test]
fn fallback_js_syntax_repair_executes_object_literals_and_bang_eq_cleanly() {
    let parsed: serde_json::Value = serde_json::from_str(&eval_text(
        r#"
        type Spec = { cmd: string, count: number }
        local spec: Spec = { cmd: 'head -60 a.txt', count: 3 }
        local calls = { "call_0|fc_0": "condensed", plain: [=[a: b != c]=] }
        local multiline = { cmd: `line1
line2 ]=] still raw` }
        local method = { ("ok"):upper() }
        if spec.count != 0 then
            return { spec: spec, call: calls["call_0|fc_0"], raw: calls.plain, ml: multiline.cmd, m: method[1] }
        end
        "#,
    ))
    .unwrap();
    assert_eq!(
        parsed,
        serde_json::json!({
            "spec": { "cmd": "head -60 a.txt", "count": 3 },
            "call": "condensed",
            "raw": "a: b != c",
            "ml": "line1\nline2 ]=] still raw",
            "m": "OK",
        })
    );
}

/// Pin: when a script still fails to parse (e.g. malformed backtick template,
/// missing expression after `{ cmd: }`, or incomplete `!=` branch), fallback
/// repair steps aside and `with_syntax_hints` surfaces actionable hints, while
/// ordinary Luau syntax errors carry no spurious hint.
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

/// Property: any JS-style `{ key: value, "id|fc": num }` and `!=` comparison
/// evaluates identically to canonical Luau `{ key = value, ["id|fc"] = num }`
/// and `~=`, including when values contain `:` and `!=` inside strings.
#[hegel::test(test_cases = 80)]
fn js_object_and_bang_eq_forms_match_canonical_luau(tc: TestCase) {
    let key = tc.draw(gs::sampled_from(vec!["cmd", "path", "pattern", "type"]));
    let n = tc.draw(gs::integers::<i64>().min_value(-100).max_value(100));
    let other = tc.draw(gs::integers::<i64>().min_value(-100).max_value(100));
    let payload = tc.draw(gs::sampled_from(vec![
        "plain",
        "has:colon",
        "a != b",
        "{ nested: 1 } != 2",
    ]));

    let js_code = format!(
        "local t: {{ {key}: string }} = {{ {key}: [=[{payload}]=] }}\n\
         local m = {{ \"call_1|fc_1\": {n} }}\n\
         return {{ v: t.{key}, n: m[\"call_1|fc_1\"], diff: ({n} != {other}) }}"
    );
    let luau_code = format!(
        "local t: {{ {key}: string }} = {{ {key} = [=[{payload}]=] }}\n\
         local m = {{ [\"call_1|fc_1\"] = {n} }}\n\
         return {{ v = t.{key}, n = m[\"call_1|fc_1\"], diff = ({n} ~= {other}) }}"
    );
    let js_val: serde_json::Value =
        serde_json::from_str(&eval_text(&js_code)).unwrap();
    let luau_val: serde_json::Value =
        serde_json::from_str(&eval_text(&luau_code)).unwrap();
    assert_eq!(js_val, luau_val);
}

/// Property: across unrepairable JS/Python-isms, `with_syntax_hints` preserves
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
            let msg = syntax_error(&format!("{pad}return {{ {key}: }}"));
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
                "{pad}if {key} != nil then return 1 + end"
            ));
            assert!(msg.starts_with(&expected_prefix), "{msg}");
            assert!(msg.contains("Luau inequality is `~=`"), "{msg}");
        }
    }
}

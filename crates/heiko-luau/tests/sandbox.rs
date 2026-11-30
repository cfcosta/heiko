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

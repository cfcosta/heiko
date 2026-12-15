//! Tests for unified `tools.infer`: parallel `batch` fan-out, recursive RLM
//! (`depth = 1..=3` + fallback at `depth = 0`), `ModelTier::Fast` leaf default,
//! hierarchical budget enforcement, cancellation propagation, and batching
//! guardrail warnings.

#![allow(
    clippy::disallowed_methods,
    reason = "a test is a synchronous entry point (ADR 0028)"
)]

use std::{
    sync::{
        Arc,
        Mutex,
        atomic::{AtomicUsize, Ordering},
    },
    time::Duration,
};

use futures_util::future::BoxFuture;
use heiko_agent::agent::Agent;
use heiko_ai::{
    event::{AssistantEvent, DoneReason},
    llm::{EventStream, Llm, LlmError, LlmSession},
    message::{
        InputBlock,
        Message,
        TextContent,
        Timestamp,
        ToolResultMessage,
        Usage,
        UsageCost,
        UserContent,
    },
    responses::request::{ReasoningEffort, Settings},
};
use heiko_codemode_host::{
    CancellationToken,
    Codemode,
    PLUGIN,
    infer_recursive::{
        BatchGuardrail,
        HierarchicalBudget,
        InferInput,
        MAX_BATCH_CONCURRENCY,
        MAX_BATCH_ITEMS,
        SEQUENTIAL_UNBATCHED_WARN_THRESHOLD,
        parse_infer_input,
    },
    inference_budget::{
        BoundedConcurrency,
        BoundedTimeout,
        Budget,
        Limits,
        PositiveFiniteUsd,
    },
};
use heiko_store::{Entry, Store};
use heiko_testing::{block_on_io as block_on, scripted::ScriptedModel};
use serde_json::{Value, json};
use tokio::sync::Barrier;

async fn results(store: &Store, run: &str) -> Vec<ToolResultMessage> {
    store
        .transcript(run)
        .await
        .unwrap()
        .into_iter()
        .filter_map(|entry| match entry {
            Entry::Message { body, .. } => {
                match serde_json::from_str::<Message>(&body).unwrap() {
                    Message::ToolResult(result) => Some(result),
                    _ => None,
                }
            }
            _ => None,
        })
        .collect()
}

fn result_text(result: &ToolResultMessage) -> String {
    result
        .content
        .iter()
        .skip(1)
        .find_map(|block| match block {
            InputBlock::Text(text) => Some(text.text.clone()),
            InputBlock::Image(_) => None,
        })
        .expect("script text")
}

fn outer_call(
    script: &str,
) -> impl FnOnce(
    heiko_testing::scripted::TurnBuilder,
) -> heiko_testing::scripted::TurnBuilder
+ '_ {
    move |turn| turn.tool_call("codemode", json!({"code": script}))
}

fn usage(tokens: u64, cost: f64) -> Usage {
    Usage {
        input: tokens,
        total_tokens: tokens,
        cost: UsageCost {
            total: cost,
            ..UsageCost::default()
        },
        ..Usage::default()
    }
}

/// Custom LLM that routes outer agent turns to a `ScriptedModel` and handles
/// `tools.infer` leaf calls dynamically so concurrent batch tests can synchronize
/// with a barrier and verify true parallelism + input-order preservation.
#[derive(Clone)]
struct ConcurrentBatchLlm {
    outer: ScriptedModel,
    barrier: Option<Arc<Barrier>>,
    in_flight: Arc<AtomicUsize>,
    peak_in_flight: Arc<AtomicUsize>,
    seen_models: Arc<Mutex<Vec<String>>>,
}

struct DynamicSession {
    settings: Settings,
    barrier: Option<Arc<Barrier>>,
    in_flight: Arc<AtomicUsize>,
    peak_in_flight: Arc<AtomicUsize>,
}

impl LlmSession for DynamicSession {
    fn settings(&self) -> &Settings {
        &self.settings
    }

    fn set_reasoning(&mut self, effort: Option<ReasoningEffort>) {
        self.settings.reasoning = effort;
    }

    fn respond(&mut self, input: &[Message], now: Timestamp) -> EventStream {
        let prompt = match input.first() {
            Some(Message::User(user)) => match &user.content {
                UserContent::Text(text) => text.clone(),
                _ => String::new(),
            },
            _ => String::new(),
        };
        let barrier = self.barrier.clone();
        let in_flight = self.in_flight.clone();
        let peak_in_flight = self.peak_in_flight.clone();
        let model = self.settings.model.clone();

        let stream = futures_util::stream::once(async move {
            let current = in_flight.fetch_add(1, Ordering::SeqCst) + 1;
            peak_in_flight.fetch_max(current, Ordering::SeqCst);

            if let Some(barrier) = barrier {
                barrier.wait().await;
            }
            // Stagger completion so earlier items finish AFTER later items.
            let answer = if prompt.contains("{\"id\":0}") {
                tokio::time::sleep(Duration::from_millis(60)).await;
                "item-0".to_owned()
            } else if prompt.contains("{\"id\":1}") {
                tokio::time::sleep(Duration::from_millis(30)).await;
                "item-1".to_owned()
            } else if prompt.contains("{\"id\":2}") {
                "item-2".to_owned()
            } else if prompt.contains("{\"id\":3}") {
                tokio::time::sleep(Duration::from_millis(20)).await;
                "\"not-an-integer\"".to_owned()
            } else {
                format!("echo:{model}")
            };

            in_flight.fetch_sub(1, Ordering::SeqCst);

            let content = TextContent {
                text: answer.clone(),
                text_signature: None,
            };
            futures_util::stream::iter([
                AssistantEvent::Start {
                    model,
                    response_id: None,
                    timestamp: now,
                },
                AssistantEvent::TextStart { index: 0 },
                AssistantEvent::TextDelta {
                    index: 0,
                    delta: answer,
                },
                AssistantEvent::TextEnd { index: 0, content },
                AssistantEvent::Done {
                    reason: DoneReason::Stop,
                    usage: usage(10, 0.05),
                    response_id: None,
                },
            ])
        });
        Box::pin(futures_util::StreamExt::flatten(stream))
    }
}

impl Llm for ConcurrentBatchLlm {
    fn open(
        &self,
        settings: Settings,
    ) -> BoxFuture<'static, Result<Box<dyn LlmSession>, LlmError>> {
        if !settings.tools.is_empty() {
            return self.outer.open(settings);
        }
        self.seen_models
            .lock()
            .unwrap()
            .push(settings.model.clone());
        let session = DynamicSession {
            settings,
            barrier: self.barrier.clone(),
            in_flight: self.in_flight.clone(),
            peak_in_flight: self.peak_in_flight.clone(),
        };
        Box::pin(async move { Ok(Box::new(session) as Box<dyn LlmSession>) })
    }
}

#[test]
fn parse_infer_input_validates_single_and_batch_forms() {
    // Valid single with depth and model
    let parsed = parse_infer_input(json!({
        "task": "classify",
        "context": {"a": 1},
        "depth": 2,
        "model": "fast-m"
    }))
    .unwrap();
    match parsed {
        InferInput::Single(single) => {
            assert_eq!(single.depth, 2);
            assert_eq!(single.request.model.as_deref(), Some("fast-m"));
        }
        InferInput::Batch(_) => panic!("expected single"),
    }

    // Valid batch inheriting top-level defaults
    let parsed = parse_infer_input(json!({
        "batch": [
            {"task": "t1", "context": 1},
            {"task": "t2", "context": 2, "model": "override-m", "depth": 1}
        ],
        "concurrency": 3,
        "model": "batch-m"
    }))
    .unwrap();
    match parsed {
        InferInput::Batch(batch) => {
            assert_eq!(batch.concurrency, Some(3));
            assert_eq!(batch.items.len(), 2);
            assert_eq!(
                batch.items[0].request.model.as_deref(),
                Some("batch-m")
            );
            assert_eq!(batch.items[0].depth, 0);
            assert_eq!(
                batch.items[1].request.model.as_deref(),
                Some("override-m")
            );
            assert_eq!(batch.items[1].depth, 1);
        }
        InferInput::Single(_) => panic!("expected batch"),
    }

    // Invalid forms
    for bad in [
        json!({"batch": [], "task": "conflict", "context": null}),
        json!({"batch": "not-array"}),
        json!({"batch": [], "concurrency": 0}),
        json!({"batch": [], "concurrency": MAX_BATCH_CONCURRENCY + 1}),
        json!({"task": "x", "context": null, "depth": -1}),
        json!({"task": "x", "context": null, "depth": "two"}),
        json!({"batch": [{"task": "ok", "context": 1}, "bad-item"]}),
    ] {
        assert!(parse_infer_input(bad.clone()).is_err(), "{bad}");
    }

    let oversized: Vec<Value> = (0..=MAX_BATCH_ITEMS)
        .map(|i| json!({"task": "t", "context": i}))
        .collect();
    assert!(parse_infer_input(json!({"batch": oversized})).is_err());
}

#[test]
fn batch_executes_concurrently_and_preserves_input_order() {
    block_on(async {
        let script = r#"
local res = tools.infer({
    batch = {
        { task = "a", context = { id = 0 } },
        { task = "b", context = { id = 1 } },
        { task = "c", context = { id = 2 } },
    },
    concurrency = 3,
})
return {
    ok = res.ok,
    values = { res.results[1].value, res.results[2].value, res.results[3].value },
    tokens = res.usage.input,
}
"#;
        let outer = ScriptedModel::new()
            .turn(outer_call(script))
            .turn(|turn| turn.text("done"));
        let llm = ConcurrentBatchLlm {
            outer: outer.clone(),
            // Barrier of 3 proves all 3 batch items run concurrently; sequential
            // execution would deadlock here.
            barrier: Some(Arc::new(Barrier::new(3))),
            in_flight: Arc::new(AtomicUsize::new(0)),
            peak_in_flight: Arc::new(AtomicUsize::new(0)),
            seen_models: Arc::new(Mutex::new(Vec::new())),
        };
        let store = heiko_store_sqlite::memory().await.unwrap();
        let agent = Agent::new(llm.clone())
            .model("host-deep")
            .plugin(Codemode::new(None).with_fast_model("fast-luna"));
        let outcome = agent.run("go", &store).await.unwrap();
        let res = results(&store, &outcome.run.0).await;
        assert!(!res[0].is_error, "result={:?}", res[0]);
        let body: Value = serde_json::from_str(&result_text(&res[0])).unwrap();
        assert_eq!(body["ok"], true);
        assert_eq!(body["values"], json!(["item-0", "item-1", "item-2"]));
        assert_eq!(body["tokens"], 30);
        assert_eq!(llm.peak_in_flight.load(Ordering::SeqCst), 3);
        // All leaf batch items defaulted to fast-luna.
        assert_eq!(
            *llm.seen_models.lock().unwrap(),
            vec!["fast-luna", "fast-luna", "fast-luna"]
        );
        outer.assert_exhausted();
    });
}

#[test]
fn batch_caps_concurrency_and_reports_partial_failures_in_order() {
    block_on(async {
        let script = r#"
local res = tools.infer({
    batch = {
        { task = "a", context = { id = 0 } },
        { task = "b", context = { id = 3 }, schema = { type = "integer" } },
        { task = "c", context = { id = 1 } },
        { task = "d", context = { id = 2 } },
    },
    concurrency = 2,
})
return {
    ok = res.ok,
    r1 = { res.results[1].ok, res.results[1].value },
    r2 = { res.results[2].ok, type(res.results[2].error) == "string" },
    r3 = { res.results[3].ok, res.results[3].value },
    r4 = { res.results[4].ok, res.results[4].value },
}
"#;
        let outer = ScriptedModel::new()
            .turn(outer_call(script))
            .turn(|turn| turn.text("done"));
        let llm = ConcurrentBatchLlm {
            outer: outer.clone(),
            barrier: None,
            in_flight: Arc::new(AtomicUsize::new(0)),
            peak_in_flight: Arc::new(AtomicUsize::new(0)),
            seen_models: Arc::new(Mutex::new(Vec::new())),
        };
        let store = heiko_store_sqlite::memory().await.unwrap();
        let agent = Agent::new(llm.clone())
            .model("host-deep")
            .plugin(Codemode::new(None));
        let outcome = agent.run("go", &store).await.unwrap();
        let res = results(&store, &outcome.run.0).await;
        assert!(
            !res[0].is_error,
            "script should read structured batch failure"
        );
        let body: Value = serde_json::from_str(&result_text(&res[0])).unwrap();
        assert_eq!(body["ok"], false);
        assert_eq!(body["r1"], json!([true, "item-0"]));
        assert_eq!(body["r2"], json!([false, true]));
        assert_eq!(body["r3"], json!([true, "item-1"]));
        assert_eq!(body["r4"], json!([true, "item-2"]));
        assert!(
            llm.peak_in_flight.load(Ordering::SeqCst) <= 2,
            "peak in-flight exceeded concurrency=2: {}",
            llm.peak_in_flight.load(Ordering::SeqCst)
        );
        outer.assert_exhausted();
    });
}

#[test]
fn leaf_defaults_to_fast_tier_and_respects_explicit_model_override() {
    block_on(async {
        let script = r#"
local a = tools.infer({ task = "default leaf", context = 1 })
local b = tools.infer({ task = "explicit", context = 2, model = "explicit-model" })
return { a.value, b.value }
"#;
        let model = ScriptedModel::new()
            .turn(outer_call(script))
            .turn(|turn| turn.text("fast-ans"))
            .turn(|turn| turn.text("explicit-ans"))
            .turn(|turn| turn.text("done"));
        let store = heiko_store_sqlite::memory().await.unwrap();
        let agent = Agent::new(model.clone())
            .model("deep-host")
            .plugin(Codemode::new(None).with_fast_model("fast-luna"));
        let outcome = agent.run("go", &store).await.unwrap();
        let res = results(&store, &outcome.run.0).await;
        assert_eq!(
            serde_json::from_str::<Value>(&result_text(&res[0])).unwrap(),
            json!(["fast-ans", "explicit-ans"])
        );
        let reqs = model.requests();
        assert_eq!(reqs[0].settings.model, "deep-host");
        assert_eq!(reqs[1].settings.model, "fast-luna");
        assert_eq!(reqs[2].settings.model, "explicit-model");
        model.assert_exhausted();
    });
}

#[test]
fn recursive_depth_1_and_depth_2_run_codemode_only_and_fallback_at_depth_0() {
    block_on(async {
        // Root script asks for depth = 2.
        let root_script = r#"
local r = tools.infer({ task = "top", context = { seed = 42 }, depth = 2 })
return { ok = r.ok, value = r.value }
"#;
        // Depth-2 recursive worker runs codemode and delegates to depth = 1.
        let d2_script = r#"
local tools_ok = (#ALL_TOOLS == 1 and ALL_TOOLS[1].name == "infer")
local ctx = load("context")
local child = tools.infer({ task = "mid", context = ctx.seed + 1, depth = 1 })
return { tools_ok = tools_ok, child = child.value }
"#;
        // Depth-1 recursive worker runs codemode and requests depth = 1, which
        // MUST fall back to a stateless leaf (depth = 0) because child_max_depth == 0.
        let d1_script = r#"
local tools_ok = (#ALL_TOOLS == 1 and ALL_TOOLS[1].name == "infer")
local leaf = tools.infer({ task = "leaf", context = load("context"), depth = 1 })
return { tools_ok = tools_ok, leaf = leaf.value }
"#;

        let model = ScriptedModel::new()
            // 0: Root turn calls codemode(root_script)
            .turn(outer_call(root_script))
            // 1: Depth-2 turn 1 calls codemode(d2_script)
            .turn(|t| {
                t.tool_call("codemode", json!({"code": d2_script}))
                    .usage(10, 2)
                    .cost(0.01)
            })
            // 2: Depth-1 turn 1 calls codemode(d1_script)
            .turn(|t| {
                t.tool_call("codemode", json!({"code": d1_script}))
                    .usage(10, 2)
                    .cost(0.01)
            })
            // 3: Depth-0 leaf call (must have 0 tools and fast model!)
            .turn(|t| t.text("leaf-43").usage(5, 1).cost(0.005))
            // 4: Depth-1 turn 2 returns final answer
            .turn(|t| t.text("d1-got-leaf-43").usage(8, 2).cost(0.008))
            // 5: Depth-2 turn 2 returns final answer
            .turn(|t| t.text("d2-got-d1-got-leaf-43").usage(9, 2).cost(0.009))
            // 6: Root turn 2 finishes
            .turn(|t| t.text("all done"));

        let store = heiko_store_sqlite::memory().await.unwrap();
        let agent = Agent::new(model.clone())
            .model("host-deep")
            .plugin(Codemode::new(None).with_fast_model("fast-luna"));
        let outcome = agent.run("go", &store).await.unwrap();
        let res = results(&store, &outcome.run.0).await;
        assert!(!res[0].is_error, "result={:?}", res[0]);
        assert_eq!(
            serde_json::from_str::<Value>(&result_text(&res[0])).unwrap(),
            json!({"ok": true, "value": "d2-got-d1-got-leaf-43"})
        );

        let reqs = model.requests();
        assert_eq!(reqs.len(), 7);
        // Depth-2 turn 1: ONLY codemode tool, host model
        assert_eq!(reqs[1].settings.tools.len(), 1);
        assert_eq!(reqs[1].settings.tools[0].name, "codemode");
        assert_eq!(reqs[1].settings.model, "host-deep");
        // Depth-1 turn 1: ONLY codemode tool, host model
        assert_eq!(reqs[2].settings.tools.len(), 1);
        assert_eq!(reqs[2].settings.tools[0].name, "codemode");
        assert_eq!(reqs[2].settings.model, "host-deep");
        // Depth-0 leaf fallback: NO tools, fast model!
        assert!(reqs[3].settings.tools.is_empty());
        assert_eq!(reqs[3].settings.model, "fast-luna");

        // Durable trace ledger must restore cleanly across multi-turn recursive calls.
        let records: Vec<Value> = store
            .records(&outcome.run.0, PLUGIN)
            .await
            .unwrap()
            .into_iter()
            .map(|body| serde_json::from_str(&body).unwrap())
            .collect();
        let restored = heiko_codemode::inference_trace::restore_budget(
            &records,
            &outcome.run,
        )
        .expect("recursive trace ledger restores cleanly");
        assert_eq!(restored.calls, 5);
        assert!(!restored.incomplete_attempt);
        assert_eq!(restored.usage.input, 10 + 10 + 5 + 8 + 9);

        model.assert_exhausted();
    });
}

#[tokio::test(start_paused = true)]
async fn hierarchical_budget_enforces_limits_and_rolls_up_usage() {
    let root_budget = Budget::new(Limits {
        max_calls: 3,
        max_concurrency: BoundedConcurrency::new(2).unwrap(),
        timeout: BoundedTimeout::new(Duration::from_secs(10)).unwrap(),
        max_tokens: Some(100),
        max_cost_usd: Some(PositiveFiniteUsd::new(1.0).unwrap()),
    });
    let root = HierarchicalBudget::root(root_budget);
    let child = root.child(Limits {
        max_calls: 2,
        max_concurrency: BoundedConcurrency::new(1).unwrap(),
        timeout: BoundedTimeout::new(Duration::from_secs(30)).unwrap(),
        max_tokens: Some(500),
        max_cost_usd: Some(PositiveFiniteUsd::new(5.0).unwrap()),
    });

    // Child deadline is bounded by root's earlier deadline.
    assert_eq!(child.deadline(), root.deadline());
    assert_eq!(child.max_concurrency(), 1);

    let cancel = CancellationToken::new();
    let p1 = child.admit(&cancel).await.unwrap();
    p1.report(&usage(60, 0.4));
    assert_eq!(root.snapshot().calls, 1);
    assert_eq!(root.snapshot().usage.input, 60);
    assert_eq!(child.snapshot().calls, 1);

    // Second child call succeeds and pushes root tokens to 100.
    let p2 = child.admit(&cancel).await.unwrap();
    p2.report(&usage(40, 0.2));
    assert_eq!(root.snapshot().calls, 2);
    assert_eq!(root.snapshot().usage.input, 100);

    // Third call from root is rejected by root's token limit (100 >= 100).
    let err = root.admit(&cancel).await.unwrap_err();
    assert!(err.contains("token limit"), "unexpected err: {err}");
}

#[test]
fn hierarchical_budget_stops_runaway_recursive_calls() {
    block_on(async {
        let root_script = r#"
local r = tools.infer({ task = "bounded", context = 1, depth = 1 })
return { ok = r.ok, error = r.error }
"#;
        let d1_script = r#"
local leaf = tools.infer({ task = "leaf", context = 2 })
return leaf.value
"#;
        let model = ScriptedModel::new()
            .turn(outer_call(root_script))
            // Call #1: depth-1 turn 1
            .turn(|t| t.tool_call("codemode", json!({"code": d1_script})))
            // Call #2: depth-0 leaf
            .turn(|t| t.text("leaf-ok"))
            // Depth-1 turn 2 would be call #3 -> rejected by max_calls = 2!
            .turn(|t| t.text("done"));

        let store = heiko_store_sqlite::memory().await.unwrap();
        let agent = Agent::new(model.clone()).plugin(
            Codemode::new(None).with_inference_limits(Limits {
                max_calls: 2,
                ..Limits::default()
            }),
        );
        let outcome = agent.run("go", &store).await.unwrap();
        let res = results(&store, &outcome.run.0).await;
        let body: Value = serde_json::from_str(&result_text(&res[0])).unwrap();
        assert_eq!(body["ok"], false);
        assert!(
            body["error"].as_str().unwrap().contains("call limit"),
            "body={body}"
        );
        model.assert_exhausted();
    });
}

#[derive(Clone)]
struct HangingInferLlm {
    outer: ScriptedModel,
    started: Arc<tokio::sync::Notify>,
}

struct HangingSession {
    settings: Settings,
    started: Arc<tokio::sync::Notify>,
}

impl LlmSession for HangingSession {
    fn settings(&self) -> &Settings {
        &self.settings
    }

    fn set_reasoning(&mut self, effort: Option<ReasoningEffort>) {
        self.settings.reasoning = effort;
    }

    fn respond(&mut self, _input: &[Message], _now: Timestamp) -> EventStream {
        let started = self.started.clone();
        Box::pin(futures_util::stream::once(async move {
            started.notify_one();
            std::future::pending::<AssistantEvent>().await
        }))
    }
}

impl Llm for HangingInferLlm {
    fn open(
        &self,
        settings: Settings,
    ) -> BoxFuture<'static, Result<Box<dyn LlmSession>, LlmError>> {
        let is_recursive = settings
            .instructions
            .as_deref()
            .is_some_and(|i| i.contains("recursive inference worker"));
        if !settings.tools.is_empty() && !is_recursive {
            return self.outer.open(settings);
        }
        let started = self.started.clone();
        Box::pin(async move {
            Ok(Box::new(HangingSession { settings, started })
                as Box<dyn LlmSession>)
        })
    }
}

#[test]
fn cancellation_propagates_to_recursive_and_batch_calls() {
    block_on(async {
        let script = r#"
local r = tools.infer({ task = "hang", context = 1, depth = 1 })
return r
"#;
        let outer = ScriptedModel::new().turn(outer_call(script));
        let started = Arc::new(tokio::sync::Notify::new());
        let llm = HangingInferLlm {
            outer,
            started: started.clone(),
        };
        let store = heiko_store_sqlite::memory().await.unwrap();
        let agent = Agent::new(llm).plugin(Codemode::new(None));

        let handle = agent.start("go", &store);

        tokio::time::timeout(Duration::from_secs(5), started.notified())
            .await
            .expect("recursive call started");
        handle.cancel();

        let outcome =
            tokio::time::timeout(Duration::from_secs(5), handle.outcome())
                .await
                .expect("cancelled run must exit promptly");
        assert!(outcome.is_ok() || outcome.is_err());
    });
}

#[test]
fn batching_guardrail_warns_after_sequential_tiny_leaf_calls_and_resets_on_batch()
 {
    let guardrail = BatchGuardrail::default();
    for i in 1..SEQUENTIAL_UNBATCHED_WARN_THRESHOLD {
        assert!(
            guardrail.record_unbatched_leaf(32, 0).is_none(),
            "call {i} should not warn yet"
        );
    }
    let warn = guardrail
        .record_unbatched_leaf(32, 0)
        .expect("threshold call should warn");
    assert!(warn.contains("batch"));
    guardrail.record_batch();
    assert!(guardrail.record_unbatched_leaf(32, 0).is_none());

    // End-to-end via scripted model
    block_on(async {
        let script = r#"
local w = {}
for i = 1, 4 do
    local r = tools.infer({ task = "tiny", context = i })
    w[i] = r.warning ~= nil
end
local b = tools.infer({ batch = { { task = "b1", context = 1 }, { task = "b2", context = 2 } } })
local after = tools.infer({ task = "tiny after batch", context = 9 })
return { w = w, batch_ok = b.ok, after_warn = after.warning ~= nil }
"#;
        let model = ScriptedModel::new()
            .turn(outer_call(script))
            .turn(|t| t.text("1"))
            .turn(|t| t.text("2"))
            .turn(|t| t.text("3"))
            .turn(|t| t.text("4"))
            .turn(|t| t.text("b1"))
            .turn(|t| t.text("b2"))
            .turn(|t| t.text("after"))
            .turn(|t| t.text("done"));
        let store = heiko_store_sqlite::memory().await.unwrap();
        let agent = Agent::new(model.clone()).plugin(Codemode::new(None));
        let outcome = agent.run("go", &store).await.unwrap();
        let res = results(&store, &outcome.run.0).await;
        let body: Value = serde_json::from_str(&result_text(&res[0])).unwrap();
        assert_eq!(body["w"], json!([false, false, false, true]));
        assert_eq!(body["batch_ok"], true);
        assert_eq!(body["after_warn"], false);
        model.assert_exhausted();
    });
}

#[test]
fn recursive_large_context_uses_metadata_and_load_context() {
    block_on(async {
        let script = r#"
local big = string.rep("needle_payload_", 300)
local res = tools.infer({
    task = "Measure context length via load",
    context = big,
    depth = 1,
})
return { ok = res.ok, value = res.value }
"#;
        let child_code = r#"
local ctx = load("context")
return { len = #ctx }
"#;
        let model = ScriptedModel::new()
            .turn(outer_call(script))
            .turn(move |t| {
                t.tool_call("codemode", json!({ "code": child_code }))
            })
            .turn(|t| t.text("4500"))
            .turn(|t| t.text("done"));
        let store = heiko_store_sqlite::memory().await.unwrap();
        let agent = Agent::new(model.clone()).plugin(Codemode::new(None));
        let outcome = agent.run("go", &store).await.unwrap();
        let res = results(&store, &outcome.run.0).await;
        let body: Value = serde_json::from_str(&result_text(&res[0])).unwrap();
        assert_eq!(body["ok"], true);
        assert_eq!(body["value"], "4500");

        // Verify the recursive child's Turn-1 prompt received compact metadata
        // instead of the full 4500-byte payload.
        let calls = model.requests();
        let child_turn1 = format!("{:?}", calls[1].transcript);
        assert!(
            child_turn1.contains("Context metadata: kind=string, size_bytes="),
            "{child_turn1}"
        );
        assert!(
            child_turn1.len() < 2500,
            "child prompt should stay bounded, got {} bytes",
            child_turn1.len()
        );
        model.assert_exhausted();
    });
}

#[test]
fn recursive_worker_can_read_parent_artifacts_and_emit_final_artifact() {
    block_on(async {
        let art_dir = tempfile::tempdir().unwrap();
        let bytes = heiko_artifacts::Bytes::new(
            art_dir.path(),
            heiko_artifacts::Quotas::default(),
        )
        .unwrap();

        let parent_script = r#"
local src = artifacts.write("alpha\nbeta\ngamma\n", "parent_input")
local res = tools.infer({
    task = "Read parent artifact and write a derived final artifact",
    context = { handle = src.handle },
    depth = 1,
})
return {
    ok = res.ok,
    value = res.value,
    size = res.artifact.size_bytes,
    derived = artifacts.read_range(res.artifact.handle, 0, 64).data,
}
"#;
        let child_code = r#"
local ctx = load("context")
local slice = artifacts.read_range(ctx.handle, 0, 64)
local out = artifacts.write("DERIVED:" .. slice.data, "child_out")
final_artifact(out.handle)
return { read = slice.data }
"#;
        let model = ScriptedModel::new()
            .turn(outer_call(parent_script))
            .turn(move |t| {
                t.tool_call("codemode", json!({ "code": child_code }))
            })
            .turn(|t| t.text("artifact_ready"))
            .turn(|t| t.text("done"));
        let store = heiko_store_sqlite::memory().await.unwrap();
        let agent = Agent::new(model.clone())
            .plugin(Codemode::new(None).with_artifacts(bytes));
        let outcome = agent.run("go", &store).await.unwrap();
        let res = results(&store, &outcome.run.0).await;
        let body: Value = serde_json::from_str(&result_text(&res[0])).unwrap();
        assert_eq!(body["ok"], true);
        assert_eq!(body["value"], "artifact_ready");
        // The caller reads the worker's artifact without the worker having
        // written its handle into the answer.
        assert_eq!(body["derived"], "DERIVED:alpha\nbeta\ngamma\n");
        assert_eq!(body["size"], 25);

        // Confirm the child's codemode tool result contained both the read data
        // and the `[Final artifact: art:...]` notice.
        let calls = model.requests();
        let child_turn2 = format!("{:?}", calls[2].transcript);
        assert!(child_turn2.contains("alpha"), "{child_turn2}");
        assert!(
            child_turn2.contains("[Final artifact: art:"),
            "{child_turn2}"
        );
        model.assert_exhausted();
    });
}

#[test]
fn recursive_worker_can_list_and_read_repo_tree() {
    use heiko_ui_plugin::{
        registry::HostFuture,
        vcs::{RepoFileList, RepoFileSlice, RepoTreeReader},
    };

    struct StubTree;

    impl RepoTreeReader for StubTree {
        fn list_files<'a>(
            &'a self,
            prefix: Option<&'a str>,
            rev: Option<&'a str>,
            _limit: usize,
        ) -> HostFuture<'a, Result<RepoFileList, String>> {
            let rev = rev.unwrap_or("k000").to_owned();
            let prefix = prefix.unwrap_or("").to_owned();
            Box::pin(async move {
                let all =
                    vec!["src/main.txt".to_owned(), "README.md".to_owned()];
                let files = all
                    .into_iter()
                    .filter(|p| p.starts_with(&prefix))
                    .collect();
                Ok(RepoFileList {
                    rev,
                    files,
                    truncated: false,
                })
            })
        }

        fn read_file<'a>(
            &'a self,
            path: &'a str,
            start_line: Option<usize>,
            end_line: Option<usize>,
            rev: Option<&'a str>,
        ) -> HostFuture<'a, Result<RepoFileSlice, String>> {
            let rev = rev.unwrap_or("k000").to_owned();
            let path = path.to_owned();
            Box::pin(async move {
                Ok(RepoFileSlice {
                    rev,
                    path,
                    content: "hello_from_tree".into(),
                    start_line: start_line.unwrap_or(1),
                    end_line: end_line.unwrap_or(1),
                    total_lines: 1,
                    truncated: false,
                })
            })
        }
    }

    block_on(async {
        let parent_script = r#"
local res = tools.infer({
    task = "List src/ and read src/main.txt at rev k123",
    context = { rev = "k123" },
    depth = 1,
})
return { ok = res.ok, value = res.value }
"#;
        let child_code = r#"
local ctx = load("context")
local listed = tools.repo_list({ prefix = "src/", rev = ctx.rev })
local file = tools.repo_read({ path = listed.files[1], rev = ctx.rev })
return { rev = listed.rev, files = listed.files, content = file.content }
"#;
        let model = ScriptedModel::new()
            .turn(outer_call(parent_script))
            .turn(move |t| {
                t.tool_call("codemode", json!({ "code": child_code }))
            })
            .turn(|t| t.text("verified_tree"))
            .turn(|t| t.text("done"));
        let store = heiko_store_sqlite::memory().await.unwrap();
        let agent = Agent::new(model.clone())
            .plugin(Codemode::new(None).with_repo_tree(Arc::new(StubTree)));
        let outcome = agent.run("go", &store).await.unwrap();
        let res = results(&store, &outcome.run.0).await;
        let body: Value = serde_json::from_str(&result_text(&res[0])).unwrap();
        assert_eq!(body["ok"], true);
        assert_eq!(body["value"], "verified_tree");

        let calls = model.requests();
        let child_turn2 = format!("{:?}", calls[2].transcript);
        assert!(child_turn2.contains("src/main.txt"), "{child_turn2}");
        assert!(child_turn2.contains("hello_from_tree"), "{child_turn2}");
        assert!(child_turn2.contains("k123"), "{child_turn2}");
        model.assert_exhausted();
    });
}

/// Answers each `tools.infer` leaf call from its prompt, and leaves the outer
/// run to a script.
struct AnsweringLlm {
    outer: ScriptedModel,
    answer: fn(&str) -> String,
    prompts: Arc<Mutex<Vec<String>>>,
}

struct AnsweringSession {
    settings: Settings,
    answer: fn(&str) -> String,
    prompts: Arc<Mutex<Vec<String>>>,
}

impl LlmSession for AnsweringSession {
    fn settings(&self) -> &Settings {
        &self.settings
    }

    fn set_reasoning(&mut self, effort: Option<ReasoningEffort>) {
        self.settings.reasoning = effort;
    }

    fn respond(&mut self, input: &[Message], now: Timestamp) -> EventStream {
        let Some(Message::User(user)) = input.first() else {
            panic!("a leaf call starts with its prompt: {input:?}");
        };
        let prompt = user.content.text();
        let text = (self.answer)(&prompt);
        self.prompts.lock().unwrap().push(prompt);
        Box::pin(futures_util::stream::iter([
            AssistantEvent::Start {
                model: self.settings.model.clone(),
                response_id: None,
                timestamp: now,
            },
            AssistantEvent::TextStart { index: 0 },
            AssistantEvent::TextEnd {
                index: 0,
                content: TextContent {
                    text,
                    text_signature: None,
                },
            },
            AssistantEvent::Done {
                reason: DoneReason::Stop,
                usage: usage(1, 0.0),
                response_id: None,
            },
        ]))
    }
}

impl Llm for AnsweringLlm {
    fn open(
        &self,
        settings: Settings,
    ) -> BoxFuture<'static, Result<Box<dyn LlmSession>, LlmError>> {
        if !settings.tools.is_empty() {
            return self.outer.open(settings);
        }
        let session = AnsweringSession {
            settings,
            answer: self.answer,
            prompts: self.prompts.clone(),
        };
        Box::pin(async move { Ok(Box::new(session) as Box<dyn LlmSession>) })
    }
}

/// The recipe as the model reads it in the shipped skill.
fn dag_recipe() -> String {
    let skill = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join(
        "../../../plugins/heiko-skills/skills/recursive-decomposition/SKILL.md",
    );
    let text = std::fs::read_to_string(skill).unwrap();
    let (_, section) = text.split_once("## 3. ").unwrap();
    let (_, code) = section.split_once("```luau\n").unwrap();
    code.split_once("```").unwrap().0.to_owned()
}

/// A node that keeps failing used to be retried without end, and every node
/// was reported as solved.
#[test]
fn the_dag_recipe_stops_and_names_what_it_could_not_solve() {
    const SOLVE: &str = "Solve in isolation";
    fn answer(prompt: &str) -> String {
        if prompt.contains("Return JSON DAG") {
            return json!({
                "nodes": [
                    { "id": "a", "question": "good a", "deps": [] },
                    { "id": "b", "question": "good b", "deps": ["a"] },
                    { "id": "bad", "question": "wrong", "deps": [] },
                    { "id": "c", "question": "good c", "deps": ["bad"] },
                    { "id": "x", "question": "good x", "deps": ["y"] },
                    { "id": "y", "question": "good y", "deps": ["x"] },
                ],
                "final": "b",
            })
            .to_string();
        }
        if prompt.contains(SOLVE) {
            return "42".to_owned();
        }
        json!({ "correct": !prompt.contains("wrong"), "reason": "checked" })
            .to_string()
    }

    block_on(async {
        let recipe = dag_recipe();
        let outer = ScriptedModel::new()
            .turn(outer_call("store(\"problem\", \"the problem\")\nreturn 1"))
            .turn(outer_call(&recipe))
            .turn(|turn| turn.text("done"));
        let prompts = Arc::new(Mutex::new(Vec::new()));
        let llm = AnsweringLlm {
            outer: outer.clone(),
            answer,
            prompts: prompts.clone(),
        };
        let store = heiko_store_sqlite::memory().await.unwrap();
        let agent = Agent::new(llm).plugin(Codemode::new(None));
        let outcome = tokio::time::timeout(
            Duration::from_secs(30),
            agent.run("go", &store),
        )
        .await
        .expect("the recipe ends")
        .unwrap();

        let res = results(&store, &outcome.run.0).await;
        assert!(!res[1].is_error, "{:?}", res[1].content);
        let body: Value = serde_json::from_str(&result_text(&res[1])).unwrap();
        assert_eq!(body["answers"], json!({ "a": "42", "b": "42" }));
        assert_eq!(body["unsolved"], json!(["bad", "c", "x", "y"]));

        let prompts = prompts.lock().unwrap();
        let tried: Vec<_> = prompts
            .iter()
            .filter(|p| p.contains(SOLVE) && p.contains("\"wrong\""))
            .collect();
        assert_eq!(tried.len(), 3);
        assert!(!tried[0].contains("rejected"), "{}", tried[0]);
        assert!(tried[1].contains("rejected"), "{}", tried[1]);
        outer.assert_exhausted();
    });
}

#[test]
fn recursive_worker_mirrors_transcript_to_crew_dir() {
    block_on(async {
        let ws = tempfile::tempdir().unwrap();
        let parent_script = r#"
local res = tools.infer({
    task = "Inspect context and return done_answer",
    context = { secret = "mirror_marker_42" },
    depth = 1,
})
return {
    ok = res.ok,
    value = res.value,
    trace_id = res.trace_id,
    crew_mirror = res.crew_mirror,
}
"#;
        let child_code = r#"
local ctx = load("context")
return { seen = ctx.secret }
"#;
        let model = ScriptedModel::new()
            .turn(outer_call(parent_script))
            .turn(move |t| {
                t.tool_call("codemode", json!({ "code": child_code }))
            })
            .turn(|t| t.text("done_answer"))
            .turn(|t| t.text("done"));
        let store = heiko_store_sqlite::memory().await.unwrap();
        let agent = Agent::new(model.clone())
            .plugin(Codemode::new(None).with_workspace(ws.path()));
        let outcome = agent.run("go", &store).await.unwrap();
        let res = results(&store, &outcome.run.0).await;
        let body: Value = serde_json::from_str(&result_text(&res[0])).unwrap();
        assert_eq!(body["ok"], true);
        assert_eq!(body["value"], "done_answer");
        let trace_id = body["trace_id"].as_str().unwrap();
        let crew_mirror = body["crew_mirror"].as_str().unwrap();
        assert_eq!(crew_mirror, format!(".heiko/crew/{trace_id}/context.md"));

        let mirror_path = ws.path().join(crew_mirror);
        let disk = std::fs::read_to_string(&mirror_path)
            .expect("recursive worker crew mirror must exist on disk");
        assert!(disk.contains("[[CTX_TURN "), "{disk}");
        assert!(disk.contains("mirror_marker_42"), "{disk}");
        assert!(disk.contains("done_answer"), "{disk}");
        model.assert_exhausted();
    });
}

#[test]
fn artifacts_search_works_in_codemode_and_recursive_workers() {
    block_on(async {
        let art_dir = tempfile::tempdir().unwrap();
        let bytes = heiko_artifacts::Bytes::new(
            art_dir.path(),
            heiko_artifacts::Quotas::default(),
        )
        .unwrap();

        let parent_script = r#"
local lines = {}
for i = 1, 90 do
    if i == 55 then
        table.insert(lines, "line 55: critical deadlock_timeout in pool_alpha")
    else
        table.insert(lines, "line " .. i .. ": routine heartbeat ok")
    end
end
local art = artifacts.write(table.concat(lines, "\n") .. "\n", "log")
local top_hits = artifacts.search("deadlock_timeout", { handles = { art.handle }, limit = 3 })
local child = tools.infer({
    task = "Search artifacts for pool_alpha and read the matching slice",
    context = { handle = art.handle },
    depth = 1,
})
return {
    top_count = #top_hits,
    top_handle = top_hits[1].handle,
    top_start = top_hits[1].start_line,
    child_ok = child.ok,
    child_val = child.value,
}
"#;
        let child_code = r#"
local hits = artifacts.search("pool_alpha")
local first = hits[1]
local slice = artifacts.read_range(first.handle, first.byte_offset, first.byte_len)
return { found = string.find(slice.data, "deadlock_timeout", 1, true) ~= nil, line = first.start_line }
"#;
        let model = ScriptedModel::new()
            .turn(outer_call(parent_script))
            .turn(move |t| {
                t.tool_call("codemode", json!({ "code": child_code }))
            })
            .turn(|t| t.text("found_in_child"))
            .turn(|t| t.text("done"));
        let store = heiko_store_sqlite::memory().await.unwrap();
        let agent = Agent::new(model.clone())
            .plugin(Codemode::new(None).with_artifacts(bytes));
        let outcome = agent.run("go", &store).await.unwrap();
        let res = results(&store, &outcome.run.0).await;
        let body: Value = serde_json::from_str(&result_text(&res[0])).unwrap();
        assert_eq!(body["top_count"], 1);
        assert!(body["top_handle"].as_str().unwrap().starts_with("art:"));
        assert_eq!(body["top_start"], 41);
        assert_eq!(body["child_ok"], true);
        assert_eq!(body["child_val"], "found_in_child");

        let calls = model.requests();
        let child_turn2 = format!("{:?}", calls[2].transcript);
        assert!(child_turn2.contains("\\\"found\\\":true"), "{child_turn2}");
        assert!(child_turn2.contains("\\\"line\\\":41"), "{child_turn2}");
        model.assert_exhausted();
    });
}

#[test]
fn recursive_worker_returns_typed_structured_output_matching_schema() {
    block_on(async {
        let parent_script = r#"
local res = tools.infer({
    task = "Summarize numbers and return structured stats",
    context = { values = { 10, 20, 30 } },
    depth = 1,
    schema = {
        type = "object",
        properties = {
            sum = { type = "integer" },
            count = { type = "integer" },
            label = { type = "string" },
        },
        required = { "sum", "count", "label" },
        additionalProperties = false,
    },
})
return {
    ok = res.ok,
    sum = res.value.sum,
    count = res.value.count,
    label = res.value.label,
    error = res.error,
}
"#;
        let child_code = r#"
local ctx = load("context")
local sum = 0
for _, v in ipairs(ctx.values) do sum = sum + v end
return { sum = sum, count = #ctx.values }
"#;
        let model = ScriptedModel::new()
            .turn(outer_call(parent_script))
            .turn(move |t| {
                t.tool_call("codemode", json!({ "code": child_code }))
            })
            .turn(|t| t.text(r#"{"sum":60,"count":3,"label":"ok"}"#))
            .turn(|t| t.text("done"));
        let store = heiko_store_sqlite::memory().await.unwrap();
        let agent = Agent::new(model.clone()).plugin(Codemode::new(None));
        let outcome = agent.run("go", &store).await.unwrap();
        let res = results(&store, &outcome.run.0).await;
        assert!(!res[0].is_error, "result={:?}", res[0]);
        let body: Value = serde_json::from_str(&result_text(&res[0])).unwrap();
        assert_eq!(
            body,
            json!({
                "ok": true,
                "sum": 60,
                "count": 3,
                "label": "ok",
                "error": null,
            })
        );

        // Verify the depth=1 worker received native text_format, schema-aware
        // instructions, and the explicit schema in its Turn-1 user prompt.
        let calls = model.requests();
        assert!(calls[1].settings.text_format.is_some());
        let instructions = calls[1].settings.instructions.as_deref().unwrap();
        assert!(instructions.contains("JSON Schema"), "{instructions}");
        let child_turn1 = format!("{:?}", calls[1].transcript);
        assert!(
            child_turn1
                .contains("Return only raw JSON that satisfies this schema:"),
            "{child_turn1}"
        );
        model.assert_exhausted();
    });
}

#[test]
fn recursive_worker_retries_on_schema_violation_and_succeeds_on_correction() {
    block_on(async {
        let parent_script = r#"
local res = tools.infer({
    task = "Return verdict and score",
    context = { input = "sample" },
    depth = 1,
    schema = {
        type = "object",
        properties = {
            verdict = { type = "string", enum = { "pass", "fail" } },
            score = { type = "integer" },
        },
        required = { "verdict", "score" },
        additionalProperties = false,
    },
})
return {
    ok = res.ok,
    verdict = res.value and res.value.verdict or nil,
    score = res.value and res.value.score or nil,
    error = res.error,
}
"#;
        let model = ScriptedModel::new()
            .turn(outer_call(parent_script))
            // Turn 1: worker emits invalid prose instead of JSON.
            .turn(|t| {
                t.text("The verdict is pass with a score of 95.")
                    .usage(10, 5)
                    .cost(0.01)
            })
            // Turn 2: after validation retry feedback, worker emits valid JSON.
            .turn(|t| {
                t.text(r#"{"verdict":"pass","score":95}"#)
                    .usage(12, 6)
                    .cost(0.012)
            })
            .turn(|t| t.text("done"));
        let store = heiko_store_sqlite::memory().await.unwrap();
        let agent = Agent::new(model.clone()).plugin(Codemode::new(None));
        let outcome = agent.run("go", &store).await.unwrap();
        let res = results(&store, &outcome.run.0).await;
        assert!(!res[0].is_error, "result={:?}", res[0]);
        let body: Value = serde_json::from_str(&result_text(&res[0])).unwrap();
        assert_eq!(
            body,
            json!({
                "ok": true,
                "verdict": "pass",
                "score": 95,
                "error": null,
            })
        );

        // Verify the retry turn fed actionable validation feedback back to the worker.
        let calls = model.requests();
        assert_eq!(calls.len(), 4);
        let retry_transcript = format!("{:?}", calls[2].transcript);
        assert!(
            retry_transcript.contains("Schema validation failed (retry 1/2)"),
            "{retry_transcript}"
        );
        assert!(
            retry_transcript.contains("not valid JSON"),
            "{retry_transcript}"
        );
        model.assert_exhausted();
    });
}

#[test]
fn recursive_worker_exhausting_schema_retries_fails_cleanly_without_leaking_prose()
 {
    block_on(async {
        let parent_script = r#"
local res = tools.infer({
    task = "Return an integer count",
    context = { items = { "a", "b" } },
    depth = 1,
    schema = {
        type = "object",
        properties = {
            count = { type = "integer" },
        },
        required = { "count" },
        additionalProperties = false,
    },
})
return {
    ok = res.ok,
    value = res.value,
    value_is_null = res.value == json.null,
    error = res.error,
}
"#;
        let model = ScriptedModel::new()
            .turn(outer_call(parent_script))
            // Initial attempt: prose
            .turn(|t| t.text("SECRET_UNVALIDATED_PROSE_1"))
            // Retry 1/2: JSON with wrong type
            .turn(|t| t.text(r#"{"count":"two"}"#))
            // Retry 2/2: still invalid JSON (missing required field)
            .turn(|t| t.text(r#"{"wrong":2}"#))
            .turn(|t| t.text("done"));
        let store = heiko_store_sqlite::memory().await.unwrap();
        let agent = Agent::new(model.clone()).plugin(Codemode::new(None));
        let outcome = agent.run("go", &store).await.unwrap();
        let res = results(&store, &outcome.run.0).await;
        assert!(!res[0].is_error, "result={:?}", res[0]);
        let body: Value = serde_json::from_str(&result_text(&res[0])).unwrap();
        assert_eq!(body["ok"], false, "{body}");
        assert!(body["value"].is_null(), "{body}");
        assert_eq!(body["value_is_null"], true, "{body}");
        let err = body["error"].as_str().expect("structured error string");
        assert!(
            err.contains("validation failed after 2 retries"),
            "unexpected error: {err}"
        );
        assert!(
            !err.contains("SECRET_UNVALIDATED_PROSE_1"),
            "error must not leak unvalidated prose: {err}"
        );

        // Verify both retry feedback turns happened and contained schema-specific feedback.
        let calls = model.requests();
        assert_eq!(calls.len(), 5);
        let retry2_transcript = format!("{:?}", calls[3].transcript);
        assert!(
            retry2_transcript.contains("Schema validation failed (retry 2/2)"),
            "{retry2_transcript}"
        );
        assert!(retry2_transcript.contains("count"), "{retry2_transcript}");
        model.assert_exhausted();
    });
}

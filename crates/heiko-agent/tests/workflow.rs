//! Workflow primitives (`docs/reference/api.md`): workflow grouping,
//! typed results and resumes, driven through `Agent` with
//! `ScriptedModel`, `heiko_store_sqlite::memory()` and paused time.

use std::time::Duration;

use async_trait::async_trait;
use common::{memory_store, reference, stored};
use futures_util::StreamExt;
use hegel::{
    TestCase,
    generators::{self as gs, PrintableGenerator},
};
use heiko_agent::{
    agent::{Agent, AgentError, Input},
    error::ToolError,
    event::{RunEvent, StopReason},
    limits::Limits,
    schema::to_strict,
    tool::{ToolCtx, ToolOutput, TypedTool, typed},
};
use heiko_ai::message::{Message, UserContent};
use heiko_store::{RunKind, Status};
use heiko_testing::{block_on, scripted::ScriptedModel};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use crate::common;

/// Runs started with a workflow id are grouped under it: the store
/// records the id, and the workflow's cost adds up the runs of each
/// agent. A run started without one belongs to no workflow.
#[test]
fn runs_are_grouped_by_workflow() {
    let llm = ScriptedModel::new()
        .turn(|t| t.text("a").cost(0.5))
        .turn(|t| t.text("b").cost(0.25))
        .turn(|t| t.text("c").cost(0.125));
    block_on(async {
        let store = memory_store().await;
        let scanner = Agent::new(llm.clone()).name("scanner");
        let writer = Agent::new(llm).name("writer");

        let first = scanner
            .run(Input::new("scan").workflow("release"), &store)
            .await
            .unwrap();
        let second = writer
            .run(Input::new("write").workflow("release"), &store)
            .await
            .unwrap();
        let loose = writer.run("write", &store).await.unwrap();

        for outcome in [&first, &second] {
            let record = store.run(&outcome.run.0).await.unwrap().unwrap();
            assert_eq!(record.workflow_id.as_deref(), Some("release"));
        }
        let record = store.run(&loose.run.0).await.unwrap().unwrap();
        assert_eq!(record.workflow_id, None);

        let cost = store.workflow_cost("release").await.unwrap();
        let agents: Vec<(&str, i64, f64)> = cost
            .iter()
            .map(|c| (c.agent.as_str(), c.runs, c.usd))
            .collect();
        assert_eq!(agents, vec![("scanner", 1, 0.5), ("writer", 1, 0.25),]);
    });
}

#[derive(
    Debug,
    Clone,
    PartialEq,
    Serialize,
    Deserialize,
    JsonSchema,
    hegel::PrettyPrintable,
    hegel::DefaultGenerator,
)]
struct Changes {
    features: Vec<String>,
    fixes: Vec<String>,
    breaking: Option<Breaking>,
    approved: bool,
}

#[derive(
    Debug,
    Clone,
    PartialEq,
    Serialize,
    Deserialize,
    JsonSchema,
    hegel::PrettyPrintable,
    hegel::DefaultGenerator,
)]
struct Breaking {
    summary: String,
    severity: Option<u8>,
}

/// A [`Changes`] with short strings and lists, so a shrunk failure
/// stays readable.
fn changes() -> impl PrintableGenerator<Changes> {
    let text = || gs::text().max_size(20);
    gs::default::<Changes>()
        .features(gs::vecs(text()).max_size(4))
        .fixes(gs::vecs(text()).max_size(4))
        .breaking(gs::optional(gs::default::<Breaking>().summary(text())))
}

/// Round trip through a typed run: whatever value the model's final
/// message serializes, `run_typed` gives back, and `Typed::json` gives
/// back that message. Every request carries the strict schema of the
/// type as `text.format`, and the message is valid under it, so a model
/// constrained to that schema can say every value of the type (optional
/// fields as `null` included).
#[hegel::test(test_cases = 60)]
fn typed_run_round_trips_the_final_message(tc: TestCase) {
    let driver = crate::testing::filler(&tc);
    let value = tc.draw(changes());
    let message = serde_json::to_string(&value).unwrap();
    let llm = ScriptedModel::new().turn(|t| t.text(message.clone()));
    block_on(async {
        let store = memory_store().await;
        let typed = Agent::new(llm.clone())
            .with_loop(driver.clone())
            .run_typed::<Changes>("scan", &store)
            .await
            .unwrap();
        assert_eq!(typed.value, value);
        assert_eq!(typed.json(), message);
        assert_eq!(typed.outcome.stop, StopReason::Stop);
        assert_eq!(typed.outcome.text, message);

        let schema =
            serde_json::to_value(schemars::schema_for!(Changes)).unwrap();
        let strict = to_strict(&schema).unwrap();
        let format = llm.requests()[0].settings.text_format.clone();
        assert_eq!(
            format,
            Some(json!({
                "type": "json_schema",
                "name": "Changes",
                "schema": strict,
                "strict": true,
            }))
        );
        let validator = jsonschema::validator_for(&strict).unwrap();
        let sent: Value = serde_json::from_str(&message).unwrap();
        assert!(validator.is_valid(&sent), "{message} under {strict}");
    });
}

#[derive(Deserialize, JsonSchema)]
struct LookupArgs {
    topic: String,
}

struct Lookup;

#[async_trait]
impl TypedTool for Lookup {
    type Args = LookupArgs;
    const NAME: &'static str = "lookup";
    const DESCRIPTION: &'static str = "Looks a topic up.";
    async fn call(
        &self,
        args: LookupArgs,
        _ctx: ToolCtx,
    ) -> Result<ToolOutput, ToolError> {
        Ok(ToolOutput::text(format!("notes on {}", args.topic)))
    }
}

/// Tools stay available in a typed run: the model may call them before
/// its final message, and every request carries both the tools and the
/// output format.
#[test]
fn tools_stay_available_in_a_typed_run() {
    let llm = ScriptedModel::new()
        .turn(|t| t.tool_call("lookup", json!({"topic": "ws"})))
        .turn(|t| {
            t.text(r#"{"features":["ws"],"fixes":[],"breaking":null,"approved":true}"#)
        });
    block_on(async {
        let store = memory_store().await;
        let typed = Agent::new(llm.clone())
            .tool(typed(Lookup))
            .run_typed::<Changes>("scan", &store)
            .await
            .unwrap();
        assert_eq!(typed.value.features, vec!["ws".to_owned()]);
        let requests = llm.requests();
        assert_eq!(requests.len(), 2);
        for request in requests {
            assert_eq!(request.settings.tools[0].name, "lookup");
            assert_eq!(
                request.settings.tools[0].description,
                "Looks a topic up."
            );
            assert!(request.settings.text_format.is_some());
        }
    });
}

/// A final message that is not a value of the type fails the typed run,
/// and the error keeps the outcome. The run itself finished normally and
/// is stored as done, with the message as its result.
#[test]
fn an_invalid_final_message_keeps_the_outcome() {
    let llm = ScriptedModel::new().turn(|t| t.text("not json"));
    block_on(async {
        let store = memory_store().await;
        let error = Agent::new(llm)
            .run_typed::<Changes>("scan", &store)
            .await
            .unwrap_err();
        let AgentError::Output { outcome, .. } = &error else {
            panic!("expected an output error, got {error:?}");
        };
        assert_eq!(outcome.text, "not json");
        assert_eq!(outcome.stop, StopReason::Stop);
        assert!(error.to_string().contains("not a valid output"), "{error}");
        let record = store.run(&outcome.run.0).await.unwrap().unwrap();
        assert_eq!(record.status, Status::Done);
        assert_eq!(record.result.as_deref(), Some("not json"));
    });
}

/// An output type whose schema is not an object has no strict form; the
/// typed run fails before it asks the model anything.
#[test]
fn a_non_object_output_type_is_rejected_up_front() {
    let llm = ScriptedModel::new().turn(|t| t.text("[]"));
    block_on(async {
        let store = memory_store().await;
        let error = Agent::new(llm.clone())
            .run_typed::<Vec<String>>("scan", &store)
            .await
            .unwrap_err();
        assert!(matches!(error, AgentError::OutputSchema(_)), "{error:?}");
        assert!(error.to_string().contains("no strict schema"), "{error}");
        assert!(llm.requests().is_empty());
    });
}

/// Echoes its `text` argument back.
struct Echo;

#[derive(Deserialize, JsonSchema)]
struct EchoArgs {
    text: String,
}

#[async_trait]
impl TypedTool for Echo {
    type Args = EchoArgs;
    const NAME: &'static str = "echo";
    const DESCRIPTION: &'static str = "Echoes text.";
    async fn call(
        &self,
        args: EchoArgs,
        _ctx: ToolCtx,
    ) -> Result<ToolOutput, ToolError> {
        Ok(ToolOutput::text(args.text))
    }
}

#[hegel::test(test_cases = 60)]
fn limits_end_the_run_at_the_first_turn_that_reaches_one(tc: TestCase) {
    let driver = crate::testing::filler(&tc);
    let costs = || gs::sampled_from(vec![0.0, 0.25, 0.5]);
    let turns: Vec<(usize, f64, u64)> = tc.draw(
        gs::vecs(hegel::tuples!(
            gs::integers::<usize>().max_value(2),
            costs(),
            gs::integers::<u64>().max_value(1_000),
        ))
        .min_size(1)
        .max_size(4),
    );
    let limits = Limits {
        max_turns: tc.draw(gs::optional(
            gs::integers::<u32>().min_value(1).max_value(5),
        )),
        // A turn reports up to ~1,000 input tokens plus what the
        // cache simulation adds, so a few thousand is often reached.
        max_tokens: tc
            .draw(gs::optional(gs::integers::<u64>().max_value(4_000))),
        timeout: None,
        ..Limits::default()
    };

    let mut lead_llm = ScriptedModel::new();
    for (i, &(calls, cost, tokens)) in turns.iter().enumerate() {
        let last = i + 1 == turns.len();
        lead_llm = lead_llm.turn(|mut t| {
            if last {
                t = t.text("done");
            } else {
                t = t.text("working");
                for c in 0..calls {
                    t = t
                        .tool_call("echo", json!({"text": format!("{i}.{c}")}));
                }
                if calls == 0 {
                    t = t.tool_call("echo", json!({"text": "x"}));
                }
            }
            t.cost(cost).usage(tokens, 10)
        });
    }
    block_on(async {
        let store = memory_store().await;
        let lead = Agent::new(lead_llm)
            .with_loop(driver.clone())
            .tool(typed(Echo))
            .limits(limits);
        let mut run = lead.start("go", &store);
        let id = run.id();
        run.events().for_each(|_| async {}).await;
        let outcome = run.outcome().await.unwrap();

        let lead_turns: Vec<heiko_ai::message::AssistantMessage> =
            stored(&store, &id.0)
                .await
                .into_iter()
                .filter_map(|m| match m {
                    Message::Assistant(a) => Some(a),
                    _ => None,
                })
                .collect();
        let tokens = |usage: &heiko_ai::message::Usage| {
            usage.input + usage.output + usage.cache_read + usage.cache_write
        };
        // The reference only adds token kinds up, so every token counts
        // as `input` here.
        let mut total = heiko_ai::message::Usage::default();
        let mut expected = None;
        for (i, &(_, cost, _)) in turns.iter().enumerate() {
            let Some(message) = lead_turns.get(i) else {
                break;
            };
            total.cost.total += cost;
            total.input += tokens(&message.usage);
            let turn = i as u32 + 1;
            if let Some(kind) = reference(&limits, turn, &total, Duration::ZERO)
            {
                expected = Some((StopReason::Limit(kind), turn));
                break;
            }
        }
        tc.event(format!("{:?}", outcome.stop));
        // The store records how the run ended.
        let status = if expected.is_some() {
            heiko_store::Status::Limit
        } else {
            heiko_store::Status::Done
        };
        match expected {
            Some((stop, turn)) => {
                assert_eq!(outcome.stop, stop, "{limits:?}");
                assert_eq!(
                    lead_turns.len() as u32,
                    turn,
                    "no turn after the limit"
                );
            }
            None => {
                assert_eq!(outcome.stop, StopReason::Stop, "{limits:?}");
                assert_eq!(lead_turns.len(), turns.len());
            }
        }
        assert_eq!(outcome.usage.cost.total, total.cost.total);
        let record = store.run(&id.0).await.unwrap().unwrap();
        assert_eq!(record.status, status);
    });
}

/// A finished chat can go on on another model: the same run and
/// conversation, the next requests on the new model, and the store
/// records it.
#[test]
fn a_run_resumes_on_another_model() {
    let llm = ScriptedModel::new()
        .turn(|t| t.text("hi"))
        .turn(|t| t.text("still here"));
    block_on(async {
        let store = memory_store().await;
        let first = Agent::new(llm.clone())
            .model("gpt-5.5")
            .run("hello", &store)
            .await
            .unwrap();
        let mut run = Agent::new(llm.clone())
            .model("gpt-6-sol")
            .resume(&first.run)
            .start("go on", &store);
        assert_eq!(run.id(), first.run, "the same run");
        run.events().for_each(|_| async {}).await;
        run.outcome().await.unwrap();
        let asked = llm.requests();
        assert_eq!(asked[0].settings.model, "gpt-5.5");
        assert_eq!(asked[1].settings.model, "gpt-6-sol");
        assert_eq!(
            asked[1].transcript.len(),
            3,
            "the conversation so far, then the message"
        );
        let record = store.run(&first.run.0).await.unwrap().unwrap();
        assert_eq!(record.model, "gpt-6-sol");
    });
}

/// A finished run goes on like a chat: the same run, the whole
/// conversation sent again, turns that keep counting, usage that keeps
/// adding up, and a fresh turn budget for each message.
#[test]
fn a_finished_run_resumes_like_a_chat() {
    let llm = ScriptedModel::new()
        .turn(|t| t.text("hi, what next?"))
        .turn(|t| t.tool_call("echo", json!({"text": "x"})))
        .turn(|t| t.text("done"));
    block_on(async {
        let store = memory_store().await;
        let agent = Agent::new(llm.clone())
            .tool(typed(Echo))
            .limits(Limits::default().max_turns(3));
        let first = agent.run("hello", &store).await.unwrap();

        let mut run = agent.resume(&first.run).start("now echo x", &store);
        assert_eq!(run.id(), first.run, "the same run");
        let turns: Vec<u32> = run
            .events()
            .filter_map(|event| async move {
                match event {
                    RunEvent::TurnStart { turn, .. } => Some(turn),
                    _ => None,
                }
            })
            .collect()
            .await;
        let second = run.outcome().await.unwrap();
        // Two more turns, numbered after the first. max_turns(3) counts
        // this message's turns alone; counted from the start, turn 3
        // would have hit it.
        assert_eq!(turns, [2, 3]);
        assert_eq!(second.stop, StopReason::Stop);
        assert_eq!(second.text, "done");

        // The model saw the conversation so far, then the new message.
        let asked = llm.requests();
        let users = |request: &heiko_testing::scripted::Request| {
            request
                .transcript
                .iter()
                .filter_map(|message| match message {
                    Message::User(user) => match &user.content {
                        UserContent::Text(text) => Some(text.clone()),
                        UserContent::Blocks(_) => None,
                    },
                    _ => None,
                })
                .collect::<Vec<_>>()
        };
        assert_eq!(users(&asked[1]), ["hello", "now echo x"]);

        let record = store.run(&first.run.0).await.unwrap().unwrap();
        assert_eq!(record.status, Status::Done);
        assert_eq!(record.turns, 3);
        assert_eq!(record.kind, RunKind::Root);
        assert_eq!(stored(&store, &first.run.0).await.len(), 6);
    });
}

/// Only a finished run can go on; one still going refuses.
#[test]
fn a_running_run_does_not_resume() {
    let llm = ScriptedModel::new()
        .turn(|t| t.delay(Duration::from_secs(30)).text("late"));
    block_on(async {
        let store = memory_store().await;
        let agent = Agent::new(llm);
        let mut running = agent.start("wait", &store);
        // Its first event means it is stored and running.
        running.events().next().await;
        let error = agent
            .resume(&running.id())
            .run("more", &store)
            .await
            .unwrap_err();
        assert!(
            matches!(
                error,
                AgentError::Store(heiko_store::StoreError::StillRunning(_))
            ),
            "{error:?}"
        );
        running.cancel();
    });
}

#[test]
fn turn_numbers_continue_across_resumes() {
    let llm = ScriptedModel::new()
        .turn(|t| t.text("one"))
        .turn(|t| t.text("two"))
        .turn(|t| t.text("three"));
    block_on(async {
        let store = memory_store().await;
        let agent = Agent::new(llm);
        let id = agent.run("start", &store).await.unwrap().run;
        for expected in [2_u32, 3] {
            let mut run = agent.resume(&id).start("more", &store);
            let mut turns = Vec::new();
            while let Some(event) = run.events().next().await {
                if let RunEvent::TurnStart { turn, .. } = event {
                    turns.push(turn);
                }
            }
            assert_eq!(run.outcome().await.unwrap().run, id);
            assert_eq!(turns, [expected]);
            assert_eq!(
                store.run(&id.0).await.unwrap().unwrap().turns,
                i64::from(expected)
            );
        }
    });
}

/// Every run's requests carry its own id as their path.
#[test]
fn requests_stay_on_their_own_session_path() {
    let llm = ScriptedModel::new()
        .turn(|t| t.text("first"))
        .turn(|t| t.text("elsewhere"))
        .turn(|t| t.text("first again"));
    block_on(async {
        let store = memory_store().await;
        let agent = Agent::new(llm.clone());
        let first = agent.run("start", &store).await.unwrap().run;
        let other = agent
            .clone()
            .model("gpt-other")
            .run("elsewhere", &store)
            .await
            .unwrap()
            .run;
        agent.resume(&first).run("again", &store).await.unwrap();
        let requests = llm.requests();
        assert_eq!(requests.len(), 3);
        for (req, id) in requests.iter().zip([&first, &other, &first]) {
            let lineage = req.settings.lineage.as_ref().expect("a lineage");
            assert_eq!(lineage.path, id.0.as_ref());
            assert!(lineage.parent.is_none());
        }
    });
}

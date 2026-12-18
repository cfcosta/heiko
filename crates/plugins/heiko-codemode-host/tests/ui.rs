//! heiko-codemode's UI (`CodemodeCardSurface` + `State` fold): a card's calls
//! project consistently live and from stored details, verdicts mark their
//! rows, inference trace folds survive history replay, and script call values
//! are not printed twice.

#![allow(
    clippy::disallowed_methods,
    reason = "a test is a synchronous entry point (ADR 0028)"
)]

use std::{
    collections::BTreeMap,
    sync::{Arc, Mutex},
};

use async_trait::async_trait;
use hegel::generators as gs;
use heiko_agent::tool::{RunId, ToolOutput};
use heiko_ai::message::{Usage, UsageCost};
use heiko_codemode::{
    inference_trace::{
        Attempt,
        AttemptOutcome,
        Record as TraceRecord,
        UsageProvenance,
    },
    printed::printed,
    result::Returned,
    store,
    ui::{self, CodemodeCardSurface, CodemodeUi, State},
};
use heiko_codemode_host::{
    CancellationToken,
    Host,
    Item,
    Outcome,
    PLUGIN,
    Request,
    ToolCall,
    ToolEntry,
    ToolReply,
    options,
    run,
};
use heiko_decide::{Decider, fake::FakeDecider};
use heiko_testing::block_on_io;
use heiko_ui_plugin::{
    CallData,
    CallResult,
    CardMark,
    NestedMark,
    Project,
    ToolCard,
    ToolState,
    client_surface::{
        ClientSurface,
        ClientSurfaceHost,
        FetchedTreeState,
        SurfaceConnection,
        SurfaceRoute,
        SurfaceRun,
        SurfaceRunSummary,
    },
};
use serde_json::{Value, json};

const CALL: &str = "call-1";

struct CardSurfaceHost {
    run: SurfaceRun,
}

impl ClientSurfaceHost for CardSurfaceHost {
    fn route(&self) -> SurfaceRoute {
        SurfaceRoute::Run(self.run.id.clone())
    }
    fn run(&self, run_id: &RunId) -> Option<SurfaceRun> {
        (run_id == &self.run.id).then(|| self.run.clone())
    }
    fn transcript_follow_tail(&self) -> bool {
        false
    }
    fn is_card_expanded(&self, _run_id: &RunId, _call_id: &str) -> bool {
        false
    }
    fn local_ui_raw(&self, _namespace: &str, _key: &str) -> Option<Value> {
        None
    }
    fn merged_plugin_ui(&self, _plugin: &str) -> BTreeMap<String, Value> {
        BTreeMap::new()
    }
    fn fetched_tree(
        &self,
        _plugin: &str,
        _key: &str,
    ) -> Option<FetchedTreeState> {
        None
    }
    fn step_contribution(
        &self,
        _run_id: &RunId,
        _call_id: &str,
    ) -> Option<heiko_ui_plugin::step::Step> {
        None
    }
    fn resolve_repo_name(&self, repo_id: &str) -> String {
        repo_id.to_owned()
    }
    fn active_project_id(&self) -> Option<String> {
        None
    }
    fn project_row(&self, _project_id: &str) -> Option<Project> {
        None
    }
    fn synced_runs(&self) -> Vec<SurfaceRunSummary> {
        Vec::new()
    }
    fn connection(&self) -> SurfaceConnection {
        SurfaceConnection::default()
    }
}

fn capture_card(data: CallData, state: ToolState) -> Value {
    let host = CardSurfaceHost {
        run: SurfaceRun {
            id: RunId("run-1".into()),
            project: "proj".into(),
            is_live: true,
            title: "t".into(),
            repo_ids: Vec::new(),
            repo_names: BTreeMap::new(),
            heads: BTreeMap::new(),
            tool_cards: vec![ToolCard {
                call_id: CALL.into(),
                tool: "codemode".into(),
                summary: String::new(),
                state,
                data: Arc::new(data),
                dropped: None,
                cut: None,
                size: 0,
                anchors: Vec::new(),
            }],
            landed_cards: Vec::new(),
            repo_landings: Vec::new(),
            plugin_states: BTreeMap::new(),
        },
    };
    let output = CodemodeCardSurface
        .capture(&host)
        .expect("codemode surface view");
    output.view["cards"][0].clone()
}

#[derive(Debug, Clone)]
enum Folded {
    Start(ToolCall),
    End(String, ToolOutput, bool),
    Update(Value),
}

impl Folded {
    fn apply(&self, data: &mut CallData) {
        match self {
            Self::Start(call) => {
                data.nested_start(&call.id, CALL, &call.name, &call.args)
            }
            Self::End(id, output, error) => data.nested_end(id, output, *error),
            Self::Update(details) => data.updates.push(details.clone()),
        }
    }
}

struct CardHost {
    folded: Mutex<Vec<Folded>>,
    decide: Arc<dyn Decider>,
}

impl Default for CardHost {
    fn default() -> Self {
        Self {
            folded: Mutex::default(),
            decide: Arc::new(FakeDecider::new(|request| {
                let answers = request
                    .questions
                    .iter()
                    .map(|(id, question)| {
                        let bad = matches!(
                            question,
                            heiko_decide::Question::Predicate { instructions, .. }
                                if instructions == &json!("bad")
                        );
                        (
                            id.clone(),
                            heiko_decide::Answer::Predicate {
                                predicate: if bad { 1.5 } else { 0.5 },
                            },
                        )
                    })
                    .collect();
                Ok(heiko_decide::fake::response(answers, request))
            })),
        }
    }
}

impl CardHost {
    fn data(&self, code: &str) -> CallData {
        let mut data = CallData {
            args: json!({ "code": code }),
            ..CallData::default()
        };
        for folded in self.folded.lock().unwrap().iter() {
            folded.apply(&mut data);
        }
        data
    }
}

fn tool(name: &str) -> ToolEntry {
    ToolEntry {
        name: name.into(),
        description: String::new(),
        input_schema: json!({ "type": "object", "properties": {} }),
        output_schema: None,
        namespace: None,
        sequential: false,
    }
}

#[async_trait]
impl Host for CardHost {
    fn tools(&self) -> Vec<ToolEntry> {
        vec![tool("echo"), tool("fail")]
    }

    async fn call_tool(&self, call: ToolCall) -> Result<ToolReply, String> {
        self.folded
            .lock()
            .unwrap()
            .push(Folded::Start(call.clone()));
        let (output, result) = match call.name.as_str() {
            "fail" => {
                let msg = call.args["msg"].as_str().unwrap_or("").to_owned();
                (ToolOutput::text(msg.clone()), Err(msg))
            }
            _ => (
                ToolOutput::text(call.args.to_string()),
                Ok(ToolReply::success(call.args.clone())),
            ),
        };
        let result = result.map(|mut reply| {
            if reply.error.is_none() {
                reply.returned = Some(Returned::new(
                    &heiko_ui_plugin::nested_text(&output),
                    output.details.as_ref(),
                    &reply.value,
                ));
            }
            reply
        });
        let failed = match &result {
            Ok(reply) => reply.error.is_some(),
            Err(_) => true,
        };
        self.folded.lock().unwrap().push(Folded::End(
            call.id.clone(),
            output,
            failed,
        ));
        result
    }

    fn decide(&self) -> Option<Arc<dyn Decider>> {
        Some(self.decide.clone())
    }

    fn update(&self, details: Value) {
        self.folded.lock().unwrap().push(Folded::Update(details));
    }
}

async fn run_script(host: &Arc<CardHost>, code: &str) -> Outcome {
    run(
        host.clone(),
        Request {
            call_id: CALL.into(),
            source: options::parse(code).expect("the source parses"),
            store: store::Snapshot::new(),
            cancel: CancellationToken::new(),
            inputs: Vec::new(),
        },
    )
    .await
}

fn result_text(outcome: &Outcome) -> (String, Value) {
    let rendered = outcome.render(10_000);
    let text = rendered
        .content
        .iter()
        .filter_map(Item::text)
        .collect::<Vec<_>>()
        .join("\n");
    (text, rendered.details)
}

#[test]
fn live_and_stored_codemode_cards_project_same_nested_rows() {
    let host = Arc::new(CardHost::default());
    let code = r#"
        local a = tools.echo({ x = "one" })
        local _ = pcall(function() tools.fail({ msg = "boom" }) end)
        print("done")
        return a
    "#;
    let outcome = block_on_io(run_script(&host, code));
    let (text, details) = result_text(&outcome);

    let live_card = capture_card(host.data(code), ToolState::Running);
    let stored_card = capture_card(
        CallData {
            args: json!({ "code": code }),
            result: Some(CallResult {
                text,
                details: Some(details),
                error: outcome.is_error(),
            }),
            ..CallData::default()
        },
        ToolState::Done { summary: None },
    );

    let names = |card: &Value| -> Vec<String> {
        card["rows"]
            .as_array()
            .unwrap()
            .iter()
            .map(|r| r["name"].as_str().unwrap().to_owned())
            .collect()
    };
    assert_eq!(names(&live_card), vec!["echo", "fail"]);
    assert_eq!(names(&stored_card), vec!["echo", "fail"]);
    assert_eq!(stored_card["source_kind"], "stored");
    assert_eq!(live_card["source_kind"], "live");
    assert_eq!(stored_card["subject"], "echo, fail");
}

#[test]
fn a_decide_request_shows_while_it_runs() {
    let mut data = CallData {
        args: json!({ "code": "decide.score(...)" }),
        ..CallData::default()
    };
    data.updates.push(json!({
        "decide": {
            "id": "d-1",
            "name": "decide.score",
            "args": "{\"question\":\"ok?\"}",
            "status": "running",
        },
        "after": 0,
    }));
    let card = capture_card(data, ToolState::Running);
    let rows = card["rows"].as_array().unwrap();
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0]["name"], "decide.score");
    assert_eq!(rows[0]["status"], "running");
}

#[test]
fn verdicts_mark_their_rows() {
    let mut data = CallData {
        args: json!({ "code": "echo({ x = 'a' })" }),
        result: Some(CallResult {
            text: String::new(),
            details: Some(json!({
                "calls": [{
                    "id": "c-1",
                    "name": "echo",
                    "args": "{\"x\":\"a\"}",
                    "status": "ok",
                    "ms": 5,
                }],
                "complete": true,
            })),
            error: false,
        }),
        ..CallData::default()
    };
    data.nested_marks.push(NestedMark {
        id: "c-1".into(),
        plugin: "policy".into(),
        mark: CardMark::Blocked {
            by: Some("policy".into()),
            reason: "denied".into(),
        },
    });
    let card = capture_card(data, ToolState::Done { summary: None });
    let rows = card["rows"].as_array().unwrap();
    assert_eq!(rows.len(), 1);
    let marks = rows[0]["marks"].as_array().unwrap();
    assert!(
        marks
            .iter()
            .any(|m| m.as_str().is_some_and(|s| s.contains("denied"))),
        "expected blocked mark in {marks:?}"
    );
}

/// Source and restored folds expose the same inference statuses across replay.
#[test]
fn inference_trace_disclosure_survives_history_fold() {
    let owner = RunId("r".into());
    let start = TraceRecord::Started {
        trace_id: "complete".into(),
        owner: owner.clone(),
        task: "exact task\nwith second line".into(),
        context: json!({"private": [1, 2]}),
        schema: Some(json!({"type": "string"})),
        model: "model-a".into(),
        effort: Some("high".into()),
    };
    let reserve = TraceRecord::Attempt {
        trace_id: "complete".into(),
        owner: owner.clone(),
        number: 1,
    };
    let reported = Usage {
        input: 3,
        total_tokens: 3,
        cost: UsageCost {
            total: 0.3,
            ..UsageCost::default()
        },
        ..Usage::default()
    };
    let finish = TraceRecord::Finished {
        trace_id: "complete".into(),
        owner: owner.clone(),
        complete: true,
        selected: Some(json!("selected")),
        raw_output: Some("raw answer\nverbatim".into()),
        raw_output_truncated: false,
        error: None,
        attempts: vec![Attempt {
            number: 1,
            outcome: AttemptOutcome::Finished,
            reported_usage: reported.clone(),
            usage_provenance: UsageProvenance::SdkReported,
        }],
        total_usage: reported,
    };
    let pending = TraceRecord::Started {
        trace_id: "pending".into(),
        owner: owner.clone(),
        task: "unfinished".into(),
        context: Value::Null,
        schema: None,
        model: "model-a".into(),
        effort: None,
    };
    let records = vec![
        start,
        reserve,
        finish,
        pending,
        TraceRecord::Attempt {
            trace_id: "pending".into(),
            owner,
            number: 1,
        },
    ];
    let live = State {
        inference: records.clone(),
        ..State::default()
    };
    let registry = heiko_ui_plugin::Registry::new().with(CodemodeUi);
    let plugin = registry.get(PLUGIN).unwrap();
    let mut restored = heiko_ui_plugin::PluginValue::default();
    for record in records {
        plugin.apply(
            &mut restored,
            &serde_json::to_value(store::Record::Inference(record)).unwrap(),
            &mut heiko_ui_plugin::testing::FakeRun::default(),
        );
    }
    let history = restored.get::<State>();
    assert_eq!(history.inference_statuses(), live.inference_statuses());
    let history_traces = ui::inference_traces(history);
    assert_eq!(history_traces["complete"].status(), "finished");
    assert_eq!(
        history_traces["pending"].status(),
        "interrupted / incomplete"
    );
}

#[hegel::test(test_cases = 60)]
fn a_scripts_calls_values_are_not_printed_again(tc: hegel::TestCase) {
    let lines: Vec<String> =
        tc.draw(gs::vecs(gs::text().max_size(24)).min_size(1).max_size(6));
    let script_body: String =
        lines.iter().map(|l| format!("print({:?})\n", l)).collect();
    let host = Arc::new(CardHost::default());
    let code =
        format!("local _ = echo({{ x = 'sentinel_echo_val' }})\n{script_body}");
    let outcome = block_on_io(run_script(&host, &code));
    let (_text, details) = result_text(&outcome);
    let out = printed(&details, &[]);
    assert!(out.lines.iter().all(|l| !l.contains("sentinel_echo_val")));
}

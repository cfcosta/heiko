//! heiko-codemode's UI: a card's calls read the same live and from
//! history, its output and failure read back from the result, the store
//! folds as the plugin folds it, and it keeps to the design language.

#![allow(
    clippy::disallowed_methods,
    reason = "a test is a synchronous entry point (ADR 0028)"
)]

use std::sync::{Arc, Mutex};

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
    printed::{Printed, printed},
    result::Returned,
    store,
    ui::{self, CodemodeUi, Row, State},
};
use heiko_codemode_host::{
    CallStatus,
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
use heiko_ui_plugin::{CallData, CallResult, CardMark, step::Went};
use serde_json::{Value, json};

/// A fixture's JSON is cut before it is drawn: within its limit it is the
/// compact JSON itself; past it, the JSON's first `limit` bytes (a cut
/// character shown as U+FFFD) and `…`. Limits are drawn at the JSON's own
/// length, either side of it, and anywhere below.
#[hegel::test(test_cases = 300)]
fn a_fixture_preview_is_its_json_up_to_the_limit(tc: hegel::TestCase) {
    let value: Value = tc.draw(hegel::extras::serde_json::values());
    let full = serde_json::to_string(&value).unwrap();
    let limit: usize = tc.draw(hegel::one_of!(
        gs::sampled_from(vec![
            0,
            full.len().saturating_sub(1),
            full.len(),
            full.len() + 1
        ]),
        gs::integers::<usize>().max_value(full.len() + 8),
    ));
    let expected = if full.len() <= limit {
        full.clone()
    } else {
        format!("{}…", String::from_utf8_lossy(&full.as_bytes()[..limit]))
    };
    assert_eq!(ui::compact_json_preview(&value, limit), expected, "{full}");
}

const CALL: &str = "call_1";

/// What heiko-ui folds into a card while its script runs, in the order
/// the script made it: a nested call's start or end, from run events,
/// or one of the call's own updates.
#[derive(Debug, Clone)]
enum Folded {
    Start(ToolCall),
    End(String, ToolOutput, bool),
    Update(Value),
}

impl Folded {
    /// Folds it into `data` as heiko-ui's run view does.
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

/// A host that keeps what heiko-ui would fold for its calls: each call's
/// start, then its end with the output the loop reports; and the
/// script's updates, its decider rows.
///
/// - `echo` returns its arguments;
/// - `fail` fails with its `msg`;
/// - `decide.predicate` answers 0.5, and a question `bad` gets 1.5, which is out
///   of range.
struct CardHost {
    folded: Mutex<Vec<Folded>>,
    decide: Arc<dyn Decider>,
}

impl Default for CardHost {
    fn default() -> Self {
        Self {
            folded: Mutex::default(),
            decide: Arc::new(FakeDecider::new(|request| {
                // predicates() receives question IDs, not instruction text.
                let answers = request.questions.iter().map(|(id, question)| {
                    let bad = matches!(question, heiko_decide::Question::Predicate { instructions, .. } if instructions == &json!("bad"));
                    (id.clone(), heiko_decide::Answer::Predicate { predicate: if bad { 1.5 } else { 0.5 } })
                }).collect();
                Ok(heiko_decide::fake::response(answers, request))
            })),
        }
    }
}

impl CardHost {
    /// The card's data with everything folded in the order it came.
    fn data(&self) -> CallData {
        let mut data = CallData::default();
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
        let mut typed = tool("typed");
        typed.output_schema = Some(json!({"type": "object"}));
        let mut infer = tool("infer");
        infer.output_schema = Some(json!({"type": "object"}));
        vec![tool("echo"), tool("fail"), typed, infer]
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
            "typed" => {
                let msg = call.args["msg"].as_str().unwrap_or("").to_owned();
                let value = json!({"echo": msg});
                let output = ToolOutput {
                    structured: Some(value.clone()),
                    ..ToolOutput::text(msg.clone())
                };
                (
                    output,
                    Ok(ToolReply {
                        value,
                        error: Some(msg),
                        usage: None,
                        usage_complete: None,
                        returned: None,
                    }),
                )
            }
            "infer" => {
                let fails = call.args["fails"].as_bool().unwrap_or(false);
                let cost = if fails { 0.4 } else { 0.25 };
                let value = json!({"ok": !fails});
                let output = ToolOutput {
                    structured: Some(value.clone()),
                    ..ToolOutput::text(value.to_string())
                };
                (
                    output,
                    Ok(ToolReply {
                        value,
                        error: fails.then(|| "inference failed".into()),
                        usage: Some(Usage {
                            input: 2,
                            total_tokens: 2,
                            cost: UsageCost {
                                total: cost,
                                ..UsageCost::default()
                            },
                            ..Usage::default()
                        }),
                        usage_complete: Some(true),
                        returned: None,
                    }),
                )
            }
            _ => (
                ToolOutput::text(call.args.to_string()),
                Ok(ToolReply::success(call.args.clone())),
            ),
        };
        // As the plugin's host keeps what an ok call returned.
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

async fn script(host: &Arc<CardHost>, code: &str) -> Outcome {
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

/// A row as both sources know it: how long it took, and the digest of
/// the value the script got, are known only once the script ended.
fn timeless(rows: &[Row]) -> Vec<Row> {
    rows.iter()
        .map(|row| Row {
            ms: None,
            value: None,
            ..row.clone()
        })
        .collect()
}

/// The result as heiko-ui keeps it: its text blocks joined by newlines.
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

/// One call a generated script makes.
#[derive(Debug, Clone, hegel::DefaultGenerator)]
enum Call {
    /// `echo`, with its argument.
    Echo(String),
    /// `fail`, with its message.
    Fail(String),
    /// A readable structured error, still failed in the call row.
    Typed(String),
    /// `decide.predicate`; a bad one gets an answer out of range and raises.
    Decider(bool),
    /// An inference with two reported attempts in the real integration.
    Infer(bool),
}

impl Call {
    fn luau(&self) -> String {
        match self {
            Self::Echo(text) => {
                format!(
                    "function() return tools.echo({{ s = \"{text}\" }}) end"
                )
            }
            Self::Fail(text) => {
                format!(
                    "function() return tools.fail({{ msg = \"{text}\" }}) end"
                )
            }
            Self::Typed(text) => format!(
                "function() return tools.typed({{ msg = \"{text}\" }}) end"
            ),
            Self::Decider(bad) => format!(
                "function() return decide.predicate({{ state = 1, question = \"{}\" }}) end",
                if *bad { "bad" } else { "ok" }
            ),
            Self::Infer(fails) => format!(
                "function() return tools.infer({{ fails = {} }}) end",
                fails
            ),
        }
    }
}

/// Property inventory: mixed tools, Decider, and infer retain independently
/// expected statuses and infer costs through live and stored row folds.
/// Generator plan: the Call enum constructs valid scripts; short vectors
/// shrink by removing whole calls, while short strings shrink arguments.
/// CI uses the workspace hegel.toml profile.
/// Whatever calls a script makes, tools and the decider, in turn or at once,
/// failing or not, the rows its card draws while it runs are the rows
/// its result's details list once it ends, which is all a stored run
/// has; and the card reads the script's output and failure back from
/// the result.
///
/// The nested calls' events and the call's own updates reach heiko-ui on
/// two channels, so they may interleave any way: each keeps its own
/// order, and the rows are the same for every interleaving.
#[hegel::test(test_cases = 80)]
fn live_rows_are_the_stored_rows(tc: hegel::TestCase) {
    let text = || gs::text().alphabet("abc xyz").max_size(700);
    let calls: Vec<Call> = tc.draw(
        gs::vecs(
            gs::default::<Call>()
                .echo(text())
                .fail(text())
                .typed(text())
                .infer(gs::booleans()),
        )
        .max_size(8),
    );
    let at_once: bool = tc.draw(gs::booleans());
    let output: String = tc.draw(gs::text().alphabet("abc").max_size(20));
    let raise: bool = tc.draw(gs::booleans());
    let mut code = String::new();
    if at_once && !calls.is_empty() {
        let fs: Vec<String> = calls.iter().map(Call::luau).collect();
        code.push_str(&format!("parallel_settled({})\n", fs.join(", ")));
    } else {
        for call in &calls {
            code.push_str(&format!("pcall({})\n", call.luau()));
        }
    }
    code.push_str(&format!("text(\"{output}\")\n"));
    if raise {
        code.push_str("error(\"boom\")\n");
    }
    let host = Arc::new(CardHost::default());
    let outcome = block_on_io(script(&host, &code));
    let (text, details) = result_text(&outcome);
    let stored = ui::stored_rows(&details).unwrap();
    assert_eq!(stored.rows.len(), calls.len());

    // The two channels, each in its order, merged as drawn.
    let folded = host.folded.lock().unwrap().clone();
    let (mut updates, mut events): (Vec<Folded>, Vec<Folded>) = folded
        .into_iter()
        .partition(|folded| matches!(folded, Folded::Update(_)));
    let picks: Vec<bool> = tc.draw(
        gs::vecs(gs::booleans())
            .min_size(updates.len() + events.len())
            .max_size(updates.len() + events.len()),
    );
    updates.reverse();
    events.reverse();
    let mut data = CallData {
        args: json!({ "code": code }),
        ..CallData::default()
    };
    for pick in picks {
        let next = match pick {
            true => updates.pop().or_else(|| events.pop()),
            false => events.pop().or_else(|| updates.pop()),
        };
        next.expect("one per pick").apply(&mut data);
    }
    let live = ui::calls(CALL, &data);
    assert!(
        live.rows
            .iter()
            .all(|row| row.status != CallStatus::Running)
    );
    assert_eq!(timeless(&live.rows), timeless(&stored.rows));
    let mut expected_statuses: Vec<(&str, &str)> = calls
        .iter()
        .map(|call| match call {
            Call::Echo(_) => ("echo", "ok"),
            Call::Fail(_) => ("fail", "error"),
            Call::Typed(_) => ("typed", "error"),
            Call::Decider(bad) => {
                ("decide.predicate", if *bad { "error" } else { "ok" })
            }
            Call::Infer(fails) => {
                ("infer", if *fails { "error" } else { "ok" })
            }
        })
        .collect();
    let mut actual_statuses: Vec<(&str, &str)> = live
        .rows
        .iter()
        .map(|row| (row.name.as_str(), row.status.as_str()))
        .collect();
    expected_statuses.sort_unstable();
    actual_statuses.sort_unstable();
    assert_eq!(actual_statuses, expected_statuses);
    let mut expected_infer: Vec<(CallStatus, f64)> = calls
        .iter()
        .filter_map(|call| match call {
            Call::Infer(fails) => Some((
                if *fails {
                    CallStatus::Error
                } else {
                    CallStatus::Ok
                },
                if *fails { 0.4 } else { 0.25 },
            )),
            _ => None,
        })
        .collect();
    let mut actual_infer: Vec<(CallStatus, f64)> = live
        .rows
        .iter()
        .filter(|row| row.name == "infer")
        .map(|row| (row.status, row.cost.expect("reported infer cost")))
        .collect();
    expected_infer.sort_by(|a, b| a.1.total_cmp(&b.1));
    actual_infer.sort_by(|a, b| a.1.total_cmp(&b.1));
    assert_eq!(actual_infer, expected_infer);
    // In the order they came, too.
    let mut in_order = host.data();
    in_order.args = data.args.clone();
    assert_eq!(
        timeless(&ui::calls(CALL, &in_order).rows),
        timeless(&stored.rows)
    );
    // The row counts the calls; what they cost is never shown.
    let (receipt, failed) = ui::receipt(&live, None);
    let said: Vec<String> = receipt.iter().map(|part| part.text()).collect();
    assert!(
        !said.concat().contains('$')
            && !failed.unwrap_or_default().contains('$')
    );

    // The call ends: the card draws from its result, as from history.
    data.result = Some(CallResult {
        text: text.clone(),
        details: Some(details.clone()),
        error: outcome.is_error(),
    });
    data.end();
    assert_eq!(ui::calls(CALL, &data), stored);
    // What it printed is its own text: its calls' values it never gave
    // back.
    let returned: Vec<&str> = stored
        .rows
        .iter()
        .filter_map(|row| row.value.as_deref())
        .collect();
    assert_eq!(
        printed(&details, &returned).lines,
        output.lines().map(str::to_owned).collect::<Vec<_>>()
    );
    let failure = ui::failure(&text, outcome.is_error());
    assert_eq!(
        failure,
        outcome.failure.as_ref().map(|failure| failure.head())
    );
    assert_eq!(failure.is_some(), raise);
}

/// A decider request shows on the card as soon as it starts, before any
/// tool call the script makes after it, and its row updates in place
/// when it ends.
#[test]
fn a_decide_request_shows_while_it_runs() {
    let host = Arc::new(CardHost::default());
    let code = "pcall(function() return decide.predicate({ state = 1, question = 'ok' }) end)\n\
                tools.echo({ s = 'a' })\n\
                decide.predicate({ state = 2, question = 'ok' })";
    block_on_io(script(&host, code));
    let folded = host.folded.lock().unwrap().clone();
    // Only the first update: the request has started, nothing else.
    let mut data = CallData::default();
    folded[0].apply(&mut data);
    let rows = ui::calls(CALL, &data).rows;
    assert_eq!(rows.len(), 1);
    assert_eq!(
        (rows[0].id.as_str(), rows[0].name.as_str(), rows[0].status),
        ("call_1/decide/1", "decide.predicate", CallStatus::Running)
    );
    // Everything: the rows in the order the script made the calls.
    let data = host.data();
    let rows = ui::calls(CALL, &data).rows;
    let names: Vec<(&str, CallStatus)> = rows
        .iter()
        .map(|row| (row.id.as_str(), row.status))
        .collect();
    assert_eq!(
        names,
        [
            ("call_1/decide/1", CallStatus::Ok),
            ("call_1/1", CallStatus::Ok),
            ("call_1/decide/2", CallStatus::Ok),
        ]
    );
    assert!(rows[0].cost.is_some_and(|cost| cost > 0.0));
    assert_eq!(data.updates.len(), 4, "a start and an end for each");
}

/// A call that fails before its script runs says only why.
#[test]
fn a_call_that_never_ran_says_why() {
    assert_eq!(
        ui::failure("@options must be a JSON object.", true).as_deref(),
        Some("@options must be a JSON object.")
    );
    assert_eq!(ui::stored_rows(&Value::Null), None);
}

/// A plugin's verdict on a call shows on its row, live and once the
/// script ended.
#[test]
fn verdicts_mark_their_rows() {
    let mut data = CallData::default();
    data.nested_start(
        "call_1/1",
        CALL,
        "exec_command",
        &json!({ "cmd": "rm" }),
    );
    data.mark_nested(
        "call_1/1",
        "heiko-constitution",
        CardMark::Blocked {
            reason: "rule R1".into(),
            by: None,
        },
    );
    data.nested_end("call_1/1", &ToolOutput::text("blocked"), true);
    // A call another call made is that call's to show.
    data.nested_start("call_1/1/1", "call_1/1", "read", &json!({}));
    let live = ui::calls(CALL, &data);
    assert_eq!(live.rows.len(), 1);
    assert_eq!(live.rows[0].marks.len(), 1);
    data.result = Some(CallResult {
        text: "Script completed\nWall time 0.0 seconds\nOutput:\n".into(),
        details: Some(json!({
            "calls": [{ "id": "call_1/1", "name": "exec_command", "args": "{}",
                        "status": "error", "ms": 3, "error": "blocked",
                        "cost": null }],
            "complete": true, "store": null, "usage": {}, "wall_ms": 12,
        })),
        error: false,
    });
    data.end();
    let stored = ui::calls(CALL, &data);
    assert_eq!(stored.rows[0].marks, live.rows[0].marks);
    // Its row in the card is refused, by the plugin that refused it, and
    // the script's row says one of its calls failed.
    assert_eq!(
        ui::inner(&stored.rows[0]).went,
        Went::Refused {
            by: "heiko-constitution".into(),
            reason: "rule R1".into()
        }
    );
    assert_eq!(
        ui::receipt(&stored, None),
        (Vec::new(), Some("1 of 1 failed".into()))
    );
}

/// Source and restored folds expose the same exact private sections only
/// after opening, while pending and uncertain traces never read as success.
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
    let live_traces = ui::inference_traces(&live);
    let history_traces = ui::inference_traces(history);
    assert_eq!(history_traces["complete"].status(), "finished");
    assert_eq!(
        history_traces["pending"].status(),
        "interrupted / incomplete"
    );
    assert!(ui::trace_sections(&history_traces["complete"], false).is_empty());
    let visible = ui::trace_sections(&history_traces["complete"], true);
    assert_eq!(visible, ui::trace_sections(&live_traces["complete"], true));
    assert!(visible.contains(&("Task", "exact task\nwith second line".into())));
    assert!(visible.contains(&("Raw answer", "raw answer\nverbatim".into())));
    assert!(visible.iter().any(
        |(name, text)| *name == "Attempts" && text.contains("sdk_reported")
    ));
    assert!(
        ui::trace_sections(&history_traces["pending"], true)
            .iter()
            .any(|(_, text)| text.contains("no terminal trace"))
    );
}

#[test]
fn infer_progress_and_partial_cost_survive_channel_interleaving() {
    let id = "call_1/1";
    let mut data = CallData::default();
    // Codemode's update may fold before the nested ToolStart and ToolEnd.
    data.updates.push(
        json!({"infer": {"id": id, "name": "infer", "args": "{}",
        "status": "running", "ms": 0, "error": null, "cost": null,
        "usage_uncertain": false}}),
    );
    data.nested_start(id, CALL, "infer", &json!({"task": "a"}));
    data.nested_update(id, &ToolOutput::text("attempt 2 started"));
    assert_eq!(
        ui::calls(CALL, &data).rows[0].progress.as_deref(),
        Some("attempt 2 started")
    );
    let final_row = json!({"id": id, "name": "infer", "args": "{}",
        "status": "error", "ms": 7, "error": "unknown final usage",
        "cost": 0.7, "usage_uncertain": true});
    data.updates.push(json!({"infer": final_row}));
    data.nested_end(id, &ToolOutput::text(""), true);
    let live = ui::calls(CALL, &data);
    assert_eq!(live.rows[0].status, CallStatus::Error);
    assert_eq!(live.rows[0].cost, Some(0.7));
    assert!(live.rows[0].usage_uncertain);
    assert_eq!(live.rows[0].progress, None);
    assert!(said(&ui::receipt(&live, None).0).contains("final usage unknown"));
    let details = json!({"calls": [final_row], "complete": true,
        "usage": {"cost": {"total": 0.7}}, "wall_ms": 7});
    data.result = Some(CallResult {
        text: "".into(),
        details: Some(details),
        error: false,
    });
    data.end();
    assert_eq!(ui::calls(CALL, &data).rows[0].cost, Some(0.7));
    assert!(
        said(&ui::receipt(&ui::calls(CALL, &data), None).0)
            .contains("final usage unknown")
    );
}

/// A receipt as the row writes it.
fn said(receipt: &[heiko_ui_plugin::step::Receipt]) -> String {
    receipt
        .iter()
        .map(heiko_ui_plugin::step::Receipt::text)
        .collect::<Vec<_>>()
        .join(" · ")
}

/// A row of a result's `details.calls`, as the tree's tests list them.
fn stored_row(n: usize, name: &str, status: &str) -> Value {
    json!({ "id": format!("{CALL}/{n}"), "name": name, "args": "{}",
            "status": status, "ms": 3, "error": null, "cost": null })
}

fn calls_of(rows: Vec<Value>) -> ui::Calls {
    ui::stored_rows(&json!({ "calls": rows, "complete": true })).unwrap()
}

/// The row says what the script called, in the order of first use,
/// in words, and never its source.
#[test]
fn the_row_counts_what_the_script_called() {
    let mut rows: Vec<Value> = ["read", "read", "grep", "read", "grep"]
        .iter()
        .enumerate()
        .map(|(n, name)| stored_row(n + 1, name, "ok"))
        .collect();
    let calls = calls_of(rows.clone());
    assert_eq!(ui::counts(&calls), [("read", 3), ("grep", 2)]);
    assert_eq!(ui::subject(&calls, true), "read ×3, grep ×2");
    assert_eq!(said(&ui::receipt(&calls, None).0), "5 calls");
    rows[2] = stored_row(3, "grep", "error");
    assert_eq!(
        ui::receipt(&calls_of(rows), None),
        (Vec::new(), Some("1 of 5 failed".into()))
    );

    // With nothing called: nothing while it runs, then no calls.
    let none = calls_of(Vec::new());
    assert_eq!(ui::subject(&none, false), "");
    assert_eq!(ui::subject(&none, true), "no calls");
    assert_eq!(ui::receipt(&none, None), (Vec::new(), None));
}

/// A call reads as a top-level call's row: the argument worth reading,
/// never JSON; arguments cut too short to read show as they are.
#[test]
fn a_call_is_its_tools_row() {
    let mut row = stored_row(1, "grep", "ok");
    row["args"] = json!(r#"{"pattern":"retry","path":"src"}"#);
    let mut cut = stored_row(2, "read", "error");
    cut["args"] = json!(r#"{"path":"a very long pa"#);
    cut["error"] = json!("no such file");
    let calls = calls_of(vec![row, cut]);
    let grep = ui::inner(&calls.rows[0]);
    assert_eq!(
        (grep.tool.as_str(), grep.subject.as_str(), &grep.went),
        ("grep", "\"retry\" src", &Went::Done)
    );
    assert_eq!(grep.args, json!({ "pattern": "retry", "path": "src" }));
    let read = ui::inner(&calls.rows[1]);
    assert_eq!(read.subject, r#"{"path":"a very long pa"#);
    assert_eq!(read.args, Value::Null);
    assert_eq!(
        read.went,
        Went::Failed {
            error: "no such file".into()
        }
    );
    // A failed call's row draws from its error, as a top-level one does.
    assert_eq!(
        read.result,
        Some(CallResult {
            text: "no such file".into(),
            details: None,
            error: true
        })
    );
}

/// Whatever a script gives back of what its calls returned, through
/// Luau and back, is not printed again: only its own words are, behind
/// their button.
#[hegel::test(test_cases = 60)]
fn a_scripts_calls_values_are_not_printed_again(tc: hegel::TestCase) {
    let words = || gs::text().alphabet("abc xyz").max_size(40);
    let calls: Vec<String> = tc.draw(gs::vecs(words()).max_size(6));
    let own: Option<String> = tc.draw(gs::optional(
        gs::text().alphabet("qrs").min_size(1).max_size(20),
    ));
    let mut code = String::from("local _ = 0\n");
    // A table's keys come back from Luau in any order, its whole
    // numbers as floats.
    for text in &calls {
        code.push_str(&format!(
            "text(tools.echo({{ s = \"{text}\", n = 7, m = {{ 1, 2 }} }}))\n"
        ));
    }
    if let Some(own) = &own {
        code.push_str(&format!("text(\"{own}\")\n"));
    }
    let host = Arc::new(CardHost::default());
    let outcome = block_on_io(script(&host, &code));
    let (text, details) = result_text(&outcome);
    let mut data = CallData {
        args: json!({ "code": code }),
        result: Some(CallResult {
            text,
            details: Some(details.clone()),
            error: outcome.is_error(),
        }),
        ..CallData::default()
    };
    data.end();
    let stored = ui::calls(CALL, &data);
    assert_eq!(stored.rows.len(), calls.len());
    let returned: Vec<&str> = stored
        .rows
        .iter()
        .filter_map(|row| row.value.as_deref())
        .collect();
    assert_eq!(returned.len(), calls.len(), "every ok call keeps its value");
    let shown = printed(&details, &returned);
    assert_eq!(
        shown,
        Printed {
            lines: own.iter().cloned().collect(),
            quiet: Vec::new(),
        }
    );
}

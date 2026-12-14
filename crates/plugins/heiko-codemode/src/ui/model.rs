//! Retained UI state, actions, call row projection, and formatting
//! helpers for `heiko-codemode`.

use std::{collections::BTreeMap, io::Write};

use heiko_agent::tool::RunId;
use heiko_ui_plugin::{
    CallData,
    CallResult,
    CardMark,
    Fold,
    Handle,
    NestedMark,
    RunCx,
    step::{Call, Receipt, Went},
};
use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::{
    CallStatus,
    live::{DecideUpdate, InferUpdate},
    modules,
    promotion,
    result::{MAX_ARGS_CHARS, MAX_ERROR_CHARS, Returned, preview},
    store::{Record, Snapshot},
};

/// A button's action: carry out the [`Action`] its arguments hold.
pub(super) const ACT: &str = "act";

/// The action of the card's buttons: set the UI state `key` to `open`.
pub const OPEN: &str = "open";

/// A user request to select an already persisted immutable version.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "action", rename_all = "snake_case", deny_unknown_fields)]
pub enum Action {
    Select {
        run: RunId,
        name: String,
        version: String,
    },
    Promote {
        run: RunId,
        request_id: String,
        decision: promotion::Decision,
    },
}

/// What the host half answers an [`Action`] it could not carry out.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ActionReply {
    pub error: String,
}

/// Validate against the run's persisted fork records, never the view state.
pub fn validate_selection(
    records: &[Value],
    name: &str,
    version: &str,
) -> Result<modules::Record, String> {
    for value in records {
        if value.get("kind").and_then(Value::as_str) == Some("module")
            && value.get("op").and_then(Value::as_str) == Some("define")
            && value.pointer("/definition/version").and_then(Value::as_str)
                == Some(version)
            && value.pointer("/definition/name").and_then(Value::as_str)
                == Some(name)
        {
            let record: Record = serde_json::from_value(value.clone())
                .map_err(|_| {
                    "The saved module definition is corrupt".to_owned()
                })?;
            if let Record::Module(modules::Record::Define { definition }) =
                record
            {
                definition.verify().map_err(|error| {
                    format!("The saved module definition is corrupt: {error}")
                })?;
            }
        }
    }
    let library = modules::fold(records);
    match library.versions().get(version) {
        Some(definition) if definition.name() == name => {
            Ok(modules::Record::Select {
                name: name.to_owned(),
                version: version.to_owned(),
            })
        }
        Some(_) => Err("That version belongs to another module".into()),
        None => Err("That module version is missing from this run".into()),
    }
}

/// The inspector's button sends only run, name, and exact version.
pub fn select_version(run: &RunId, name: &str, version: &str, handle: &Handle) {
    handle.act(Action::Select {
        run: run.clone(),
        name: name.to_owned(),
        version: version.to_owned(),
    });
}

/// The button sends only the persisted request identity and decision.
pub fn decide_promotion(
    run: &RunId,
    request_id: &str,
    decision: promotion::Decision,
    handle: &Handle,
) {
    handle.act(Action::Promote {
        run: run.clone(),
        request_id: request_id.to_owned(),
        decision,
    });
}

/// What a run's scripts kept in the store, as its records leave it.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct State {
    /// The store's values, by key.
    pub store: Snapshot,
    /// The writes folded: one per script that wrote something.
    pub writes: usize,
    /// Immutable module versions and the current version of each name.
    pub modules: modules::Library,
    /// Full immutable repository source snapshots, keyed by owning run ID.
    pub repository_pins: BTreeMap<String, modules::RepositoryPin>,
    /// Durable promotion requests and terminal decisions, suitable for phones.
    pub promotions: Vec<promotion::Record>,
    /// Serialized size of the folded promotion records.
    pub promotion_bytes: usize,
    /// Private inference records; a start without a finish is interrupted.
    pub inference: Vec<crate::inference_trace::Record>,
}

impl Fold for State {
    type Record = Record;

    /// Folds one of the plugin's records: a script's store writes.
    fn apply(&mut self, record: Record, _run: &mut dyn RunCx) {
        match record {
            Record::Store(writes) => {
                writes.apply(&mut self.store);
                self.writes += 1;
            }
            Record::Module(record) => {
                let _ = self.modules.apply(&record);
            }
            Record::RepositoryPin(pin) => {
                if pin.verify().is_ok() {
                    self.repository_pins.insert(pin.owner.clone(), pin);
                }
            }
            Record::Promotion(record) => {
                if self.promotion_bytes == 0 && !self.promotions.is_empty() {
                    self.promotion_bytes = self
                        .promotions
                        .iter()
                        .map(|item| {
                            serde_json::to_vec(item)
                                .map_or(0, |bytes| bytes.len())
                        })
                        .sum();
                }
                if self.promotions.len() < promotion::MAX_REQUESTS * 2 {
                    let size = serde_json::to_vec(&record)
                        .map_or(usize::MAX, |bytes| bytes.len());
                    if self.promotion_bytes.saturating_add(size)
                        <= promotion::MAX_FOLDED_BYTES
                    {
                        self.promotion_bytes += size;
                        self.promotions.push(record);
                    }
                }
            }
            Record::Inference(record) => self.inference.push(record),
            Record::Artifact(_) | Record::Context { .. } => {}
        }
    }
}

impl State {
    /// A start stays incomplete until a matching durable finish arrives.
    pub fn inference_statuses(&self) -> BTreeMap<String, &'static str> {
        inference_traces(self)
            .into_iter()
            .map(|(id, trace)| (id, trace.status()))
            .collect()
    }
}

/// The durable records belonging to one private inference trace.
#[derive(Default)]
pub struct TraceView<'a> {
    pub started: Option<&'a crate::inference_trace::Record>,
    pub reservations: Vec<u32>,
    pub finished: Option<&'a crate::inference_trace::Record>,
}

impl TraceView<'_> {
    pub fn status(&self) -> &'static str {
        match (self.started, self.finished) {
            (Some(_), Some(crate::inference_trace::Record::Finished { complete: true, error: None, attempts, .. }))
                if attempts.iter().map(|attempt| attempt.number).eq(self.reservations.iter().copied())
                    && attempts.iter().all(|attempt| attempt.outcome == crate::inference_trace::AttemptOutcome::Finished
                        && matches!(attempt.usage_provenance, crate::inference_trace::UsageProvenance::SdkReported | crate::inference_trace::UsageProvenance::SdkZeroOrDefault)) => "finished",
            (Some(_), Some(crate::inference_trace::Record::Finished { complete: true, error: Some(_), attempts, .. }))
                if attempts.iter().map(|attempt| attempt.number).eq(self.reservations.iter().copied())
                    && attempts.iter().all(|attempt| attempt.outcome == crate::inference_trace::AttemptOutcome::Finished
                        && matches!(attempt.usage_provenance, crate::inference_trace::UsageProvenance::SdkReported | crate::inference_trace::UsageProvenance::SdkZeroOrDefault)) => "failed",
            _ => "interrupted / incomplete",
        }
    }
}

/// Group the already folded records; a missing phase remains visible.
pub fn inference_traces(state: &State) -> BTreeMap<String, TraceView<'_>> {
    let mut traces = BTreeMap::<String, TraceView<'_>>::new();
    for record in &state.inference {
        let trace = traces.entry(record.trace_id().to_owned()).or_default();
        match record {
            crate::inference_trace::Record::Started { .. } => {
                trace.started = Some(record)
            }
            crate::inference_trace::Record::Attempt { number, .. } => {
                trace.reservations.push(*number)
            }
            crate::inference_trace::Record::Finished { .. } => {
                trace.finished = Some(record)
            }
        }
    }
    traces
}

/// One call a script made, as its card lists it.
#[derive(Debug, Clone, PartialEq)]
pub struct Row {
    pub id: String,
    /// The tool, or `decide.<function>`.
    pub name: String,
    /// Compact JSON, cut at [`MAX_ARGS_CHARS`].
    pub args: String,
    pub status: CallStatus,
    /// How long it took; known once the script ended.
    pub ms: Option<u64>,
    /// Cut at [`MAX_ERROR_CHARS`].
    pub error: Option<String>,
    /// Reported US dollars for the decider or all admitted infer attempts.
    pub cost: Option<f64>,
    pub usage_uncertain: bool,
    /// Latest nested infer progress, while its call is still running.
    pub progress: Option<String>,
    /// What plugins decided about it.
    pub marks: Vec<NestedMark>,
    /// What came of work it left going after returning.
    pub later: Option<heiko_ui_plugin::Later>,
    /// What an ok call returned, as its tool's plugin draws it; none
    /// past the result's cap on what its rows keep.
    pub result: Option<CallResult>,
    /// The digest of the value the script got
    /// ([`crate::result::Returned::value`]); known once the script ended.
    pub value: Option<String>,
}

/// A card's calls, and whether they are all there.
#[derive(Debug, Clone, PartialEq)]
pub struct Calls {
    pub rows: Vec<Row>,
    /// False past the result's cap on rows.
    pub complete: bool,
}

/// The calls the script `call_id` has made so far, in the order they
/// started, as its result's `details.calls` will list them:
///
/// - its tool calls, from the nested calls heiko-ui folds into its card.
///   Only its own: a call one of them made is that call's business;
/// - its decider requests, which make no run events, from the updates the
///   call reported ([`DecideUpdate`]), the latest of each standing. Each
///   goes after the tool calls started before it.
///
/// The order events and updates came in does not matter: rows are
/// placed by their ids and by what the updates say.
pub fn live_rows(call_id: &str, data: &CallData) -> Vec<Row> {
    let prefix = format!("{call_id}/");
    // (tool calls before it, 0 for a tool call and 1 for the decider, its
    // number), with the number of a tool call its own place.
    let mut keyed: Vec<((usize, u8, usize), Row)> = data
        .nested
        .iter()
        .filter(|call| call.parent == call_id)
        .map(|call| {
            let (status, error) = match &call.result {
                None => (CallStatus::Running, None),
                Some(result) if result.error => (
                    CallStatus::Error,
                    Some(preview(&result.text, MAX_ERROR_CHARS)),
                ),
                Some(_) => (CallStatus::Ok, None),
            };
            let n = call
                .id
                .strip_prefix(&prefix)
                .and_then(|n| n.parse().ok())
                .unwrap_or(usize::MAX);
            let row = Row {
                id: call.id.clone(),
                name: call.tool.clone(),
                args: preview(&call.args.to_string(), MAX_ARGS_CHARS),
                status,
                ms: None,
                error,
                cost: None,
                usage_uncertain: false,
                progress: (status == CallStatus::Running)
                    .then(|| call.partial.clone())
                    .flatten(),
                marks: Vec::new(),
                later: None,
                // A failed call's row draws from its error.
                result: call.result.clone().filter(|result| !result.error),
                value: None,
            };
            ((n, 0, 0), row)
        })
        .collect();
    let mut decide: Vec<((usize, u8, usize), Row)> = Vec::new();
    for update in data.updates.iter().filter_map(DecideUpdate::from_details) {
        let Some(mut row) = row_of(&update.row) else {
            continue;
        };
        if row.status == CallStatus::Running {
            row.ms = None;
        }
        let n = row
            .id
            .strip_prefix(&prefix)
            .and_then(|rest| rest.strip_prefix("decide/"))
            .and_then(|n| n.parse().ok())
            .unwrap_or(usize::MAX);
        match decide.iter_mut().find(|(_, kept)| kept.id == row.id) {
            Some(kept) => *kept = ((update.after, 1, n), row),
            None => decide.push(((update.after, 1, n), row)),
        }
    }
    keyed.extend(decide);
    // ToolEnd events and Codemode updates use independent channels. The
    // infer update is the authoritative full row, whichever arrived first.
    for update in data.updates.iter().filter_map(InferUpdate::from_details) {
        let Some(mut latest) = row_of(&update.row) else {
            continue;
        };
        if latest.status == CallStatus::Running {
            latest.ms = None;
        }
        if let Some((_, row)) =
            keyed.iter_mut().find(|(_, row)| row.id == latest.id)
        {
            latest.progress = row.progress.take();
            if latest.status != CallStatus::Running {
                latest.progress = None;
            }
            *row = latest;
        }
    }
    // Stable: calls whose ids say nothing keep the order they came in.
    keyed.sort_by_key(|(key, _)| *key);
    keyed.into_iter().map(|(_, row)| row).collect()
}

/// A row of `details.calls`.
fn row_of(row: &Value) -> Option<Row> {
    let returned = row.get("result").and_then(Returned::from_json);
    Some(Row {
        id: row.get("id")?.as_str()?.to_owned(),
        name: row.get("name")?.as_str()?.to_owned(),
        args: row
            .get("args")
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_owned(),
        status: CallStatus::parse(row.get("status")?.as_str()?)?,
        ms: row.get("ms").and_then(Value::as_u64),
        error: row.get("error").and_then(Value::as_str).map(str::to_owned),
        cost: row.get("cost").and_then(Value::as_f64),
        usage_uncertain: row
            .get("usage_uncertain")
            .and_then(Value::as_bool)
            .unwrap_or(false),
        progress: None,
        marks: Vec::new(),
        later: None,
        value: returned.as_ref().map(|returned| returned.value.clone()),
        result: returned.map(|returned| CallResult {
            text: returned.text,
            details: returned.details,
            error: false,
        }),
    })
}

/// The calls a finished script's `details` list, or `None` when they
/// list none (a call that failed before the script ran).
pub fn stored_rows(details: &Value) -> Option<Calls> {
    let rows = details
        .get("calls")?
        .as_array()?
        .iter()
        .filter_map(row_of)
        .collect();
    Some(Calls {
        rows,
        complete: details
            .get("complete")
            .and_then(Value::as_bool)
            .unwrap_or(true),
    })
}

/// The calls the card `call_id` lists: its result's once it ended, else
/// those made so far; each with what plugins decided about it.
pub fn calls(call_id: &str, data: &CallData) -> Calls {
    let mut calls = data
        .result
        .as_ref()
        .and_then(|result| result.details.as_ref())
        .and_then(stored_rows)
        .unwrap_or_else(|| Calls {
            rows: live_rows(call_id, data),
            complete: true,
        });
    for row in &mut calls.rows {
        row.marks = data.marks_of(&row.id).cloned().collect();
        row.later = data.later_of(&row.id);
    }
    calls
}

/// Why a finished script failed, from its result's text: the
/// `Script error:` item's message. A call that failed before the script
/// ran (a bad options line) has only its message.
pub fn failure(text: &str, failed: bool) -> Option<String> {
    if !failed {
        return None;
    }
    let Some((_, rest)) = text.split_once("\nOutput:\n") else {
        return Some(text.trim().to_owned());
    };
    let (_, error) = rest.rsplit_once("Script error:\n")?;
    // The list of calls made before it is the card's rows.
    let head = error.split("\n\n").next().unwrap_or(error);
    Some(head.trim().to_owned())
}

/// The script's source, from the call's arguments.
pub fn script(data: &CallData) -> &str {
    data.args
        .get("code")
        .and_then(Value::as_str)
        .unwrap_or_default()
}

/// The script's wall time, as the card's foot says it: `35 ms`,
/// `1.2 s`.
pub fn wall(ms: u64) -> String {
    if ms < 1000 {
        format!("{ms} ms")
    } else {
        format!("{:.1} s", ms as f64 / 1000.0)
    }
}

/// How many times the script called each tool, in the order it first
/// called them.
pub fn counts(calls: &Calls) -> Vec<(&str, usize)> {
    let mut counts: Vec<(&str, usize)> = Vec::new();
    for row in &calls.rows {
        match counts.iter_mut().find(|(name, _)| *name == row.name) {
            Some((_, n)) => *n += 1,
            None => counts.push((&row.name, 1)),
        }
    }
    counts
}

/// The id the script of the card `call_id` opens under: its UI state
/// key is this id's [`heiko_ui_plugin::tree::open_key`].
pub fn code_key(call_id: &str) -> String {
    format!("codemode-code-{call_id}")
}

/// The id the calls of the card `call_id` open under.
pub fn calls_key(call_id: &str) -> String {
    format!("codemode-calls-{call_id}")
}

/// The id what the script of the card `call_id` printed opens under.
pub fn printed_key(call_id: &str) -> String {
    format!("codemode-printed-{call_id}")
}

/// The row's subject: what the script called, `read ×2, ls`.
pub fn subject(calls: &Calls, ended: bool) -> String {
    let mut parts = Vec::new();
    for (name, count) in counts(calls) {
        parts.push(match count {
            1 => name.to_owned(),
            n => format!("{name} ×{n}"),
        });
    }
    // While it runs, the row's icon says so.
    if calls.rows.is_empty() && ended {
        parts.push("no calls".into());
    }
    parts.join(", ")
}

/// A row's call failed, stopped or was refused.
fn bad(row: &Row) -> bool {
    went(row).bad()
}

/// How the row's call went, as its own row says it.
fn went(row: &Row) -> Went {
    let refused = row.marks.iter().find_map(|mark| match &mark.mark {
        CardMark::Blocked { reason, by } => Some(Went::Refused {
            by: by.clone().unwrap_or_else(|| mark.plugin.clone()),
            reason: reason.clone(),
        }),
        CardMark::Flagged => None,
    });
    if let Some(refused) = refused {
        return refused;
    }
    match row.status {
        CallStatus::Running => Went::Running,
        CallStatus::Error => Went::Failed {
            error: row.error.clone().unwrap_or_default(),
        },
        CallStatus::Cancelled => Went::Stopped,
        CallStatus::Ok => {
            match row.marks.iter().find(|mark| mark.mark == CardMark::Flagged) {
                Some(mark) => Went::Flagged {
                    by: mark.plugin.clone(),
                },
                None => Went::Done,
            }
        }
    }
}

/// What the row says came back: how many calls the script made, and,
/// when the script failed, why; else, when some of its calls did, how
/// many (`1 of 4 failed`), in place of the count.
pub fn receipt(
    calls: &Calls,
    failed: Option<&str>,
) -> (Vec<Receipt>, Option<String>) {
    let n = calls.rows.len();
    let count = (n > 0).then(|| Receipt::count(n, "call"));
    let mut parts: Vec<Receipt> = Vec::new();
    let failed = match failed {
        Some(error) => {
            parts.extend(count);
            Some(error.lines().next().unwrap_or_default().to_owned())
        }
        None => match calls.rows.iter().filter(|row| bad(row)).count() {
            0 => {
                parts.extend(count);
                None
            }
            bad => Some(format!("{bad} of {n} failed")),
        },
    };
    if calls.rows.iter().any(|row| row.usage_uncertain) {
        parts.push(Receipt::measure("final usage unknown"));
    }
    (parts, failed)
}

/// A call the script made, for its tool's plugin to draw as the feed
/// draws a top-level call: its arguments, when they still read as
/// JSON, and what it returned.
pub fn inner(row: &Row) -> Call {
    let args = serde_json::from_str::<Value>(&row.args).ok();
    // Arguments cut too short to read show as they are.
    let subject = args
        .as_ref()
        .map(heiko_ui_plugin::summarize_args)
        .unwrap_or_else(|| row.args.clone());
    let went = went(row);
    let result = match &went {
        Went::Failed { error } => Some(CallResult {
            text: error.clone(),
            details: None,
            error: true,
        }),
        _ => row.result.clone(),
    };
    Call {
        id: row.id.clone(),
        tool: row.name.clone(),
        args: args.unwrap_or(Value::Null),
        subject,
        went,
        result,
        later: row.later.clone(),
    }
}

/// Its entry on the Plugins screen: the decider is optional.
pub fn description(decide: bool) -> String {
    if decide {
        "Lets agents run sandboxed scripts that compose tool calls in a \
         single step."
            .to_owned()
    } else {
        "Lets agents run sandboxed scripts that compose tool calls in a \
         single step — add a TypeSafe key in Models for in-script decisions."
            .to_owned()
    }
}

/// How the request `request` was decided in `records`: each decision
/// of this exact request, by its id, its owner and its digest. None
/// while it waits on the person.
pub(super) fn decisions(
    records: &[promotion::Record],
    request: &promotion::Request,
) -> Vec<promotion::Decision> {
    records
        .iter()
        .filter_map(|record| match record {
            promotion::Record::Decided(terminal)
                if terminal.request_id == request.id
                    && terminal.owner == request.owner
                    && terminal.digest == request.digest =>
            {
                Some(terminal.decision)
            }
            _ => None,
        })
        .collect()
}

/// The promotion requests `run` made, in `records`' order.
pub(super) fn requests_of<'a>(
    records: &'a [promotion::Record],
    run: &RunId,
) -> Vec<&'a promotion::Request> {
    records
        .iter()
        .filter_map(|record| match record {
            promotion::Record::Requested(request)
                if request.owner == run.0.as_ref() =>
            {
                Some(request.as_ref())
            }
            _ => None,
        })
        .collect()
}

/// Compact JSON written into a byte cap; a large fake fixture never gets
/// expanded into pretty JSON just to draw the inspector.
pub fn compact_json_preview(value: &impl Serialize, limit: usize) -> String {
    struct Limited(Vec<u8>, usize, bool);
    impl Write for Limited {
        fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
            let remaining = self.1.saturating_sub(self.0.len());
            self.0
                .extend_from_slice(&bytes[..bytes.len().min(remaining)]);
            if bytes.len() > remaining {
                self.2 = true;
                Err(std::io::Error::other("preview limit"))
            } else {
                Ok(bytes.len())
            }
        }
        fn flush(&mut self) -> std::io::Result<()> {
            Ok(())
        }
    }
    let mut out = Limited(Vec::new(), limit, false);
    let _ = serde_json::to_writer(&mut out, value);
    let mut text = String::from_utf8_lossy(&out.0).into_owned();
    if out.2 {
        text.push('…');
    }
    text
}

/// Text rendered by the inspector's trace fold. Closed folds expose none
/// of the private fields. Compact JSON avoids pretty-print amplification.
pub fn trace_sections(
    trace: &TraceView<'_>,
    open: bool,
) -> Vec<(&'static str, String)> {
    if !open {
        return Vec::new();
    }
    let mut sections = Vec::new();
    if let Some(crate::inference_trace::Record::Started {
        task,
        context,
        schema,
        model,
        effort,
        ..
    }) = trace.started
    {
        sections.push((
            "Model",
            format!(
                "{model} · reasoning: {}",
                effort.as_deref().unwrap_or("default")
            ),
        ));
        sections.push(("Task", task.clone()));
        sections.push(("Context", context.to_string()));
        if let Some(schema) = schema {
            sections.push(("Schema", schema.to_string()));
        }
    } else {
        sections.push((
            "Trace",
            "Missing start record; task and context unavailable.".into(),
        ));
    }
    if let Some(crate::inference_trace::Record::Finished {
        attempts,
        total_usage,
        selected,
        raw_output,
        raw_output_truncated,
        error,
        complete,
        ..
    }) = trace.finished
    {
        sections.push((
            "Attempts",
            serde_json::to_string(attempts).unwrap_or_default(),
        ));
        sections.push((
            "Reported usage",
            format!(
                "{} tokens{}",
                total_usage.total_tokens,
                if *complete {
                    ""
                } else {
                    " · final usage unknown"
                }
            ),
        ));
        if attempts.iter().any(|attempt| {
            attempt.usage_provenance
                == crate::inference_trace::UsageProvenance::SdkZeroOrDefault
        }) {
            sections
                .push(("Usage", "Provider did not report token usage.".into()));
        }
        sections.push((
            "Raw answer",
            raw_output
                .clone()
                .unwrap_or_else(|| "Raw answer unavailable.".into()),
        ));
        if *raw_output_truncated {
            sections.push((
                "Raw answer limit",
                "Raw answer was truncated in the trace.".into(),
            ));
        }
        if let Some(selected) = selected {
            sections.push(("Selected value", selected.to_string()));
        }
        if let Some(error) = error {
            sections.push(("Error", error.clone()));
        }
    } else {
        sections.push((
            "Trace",
            format!(
                "{} attempt reservations · no terminal trace; final usage unknown.",
                trace.reservations.len()
            ),
        ));
    }
    sections
}

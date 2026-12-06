//! heiko-codemode's UI (ADR 0017): the `codemode` call, one row saying
//! what the script called, which opens to a card of the calls it made,
//! each drawn as the feed draws a call of its tool, the script and what
//! it printed behind buttons at its foot (ADR 0075); the store a run's
//! scripts keep, in the inspector; and its line in the run's plugin
//! list.
//!
//! A card's calls come from one of two places, and agree:
//!
//! - while the script runs, from the nested calls heiko-ui folds into the
//!   card's [`CallData::nested`] from run events, and from decider rows
//!   the call reports in its updates ([`CallData::updates`]);
//! - once it ends, from its result's `details.calls`, the only record a
//!   stored run has. heiko-ui empties the live rows then, so a live card
//!   and a stored one draw the same thing by construction.
//!
//! Plugins' verdicts on a nested call ([`CallData::nested_marks`]) mark
//! its row in both.
//!
//! Each is a view tree (ADR 0045): the script, what it printed, a
//! trace, a module's source and tests and a promotion's exact request
//! open and close as the interface keeps them.

use std::{collections::BTreeMap, io::Write};

use heiko_agent::tool::RunId;
use heiko_ui_data::theme;
use heiko_ui_plugin::{
    CallData,
    CallResult,
    CardMark,
    Fold,
    Handle,
    Manifest,
    NestedMark,
    PluginStatus,
    RunCx,
    UiPlugin,
    ViewCx,
    points::{
        self,
        AtCard,
        AtProject,
        AtRun,
        InboxAction,
        InboxItem,
        InboxMark,
    },
    step::{Body, Call, Receipt, Step, Went},
    tree::{ButtonSize, KeyValue, Kind, Node, Tone, open_key},
};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use crate::{
    CallStatus,
    PLUGIN,
    description::NAME,
    format::formatted,
    live::{DecideUpdate, InferUpdate},
    modules,
    printed::printed,
    promotion,
    result::{MAX_ARGS_CHARS, MAX_ERROR_CHARS, Returned, preview},
    store::{Record, Snapshot, Writes},
};

/// heiko-codemode with its UI.
#[derive(Debug, Clone, Copy, Default)]
pub struct CodemodeUi;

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
            Record::Context { .. } => {}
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
/// key is this id's [`open_key`].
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

/// A small ghost button at the card's foot that opens what `key` names,
/// or closes it.
fn foot_button(key: &str, open: bool, show: &str, hide: &str) -> Node {
    Node::Button {
        label: if open { hide } else { show }.into(),
        action: OPEN.into(),
        args: json!({ "key": open_key(key), "open": !open }),
        kind: Kind::Ghost,
        icon: None,
        size: ButtonSize::Small,
        wide: false,
    }
}

/// The action of the card's buttons: set the UI state `key` to `open`.
pub const OPEN: &str = "open";

impl UiPlugin for CodemodeUi {
    type State = State;
    type Data = ();
    type ProjectData = ();
    type Settings = ();

    fn name(&self) -> &'static str {
        PLUGIN
    }

    fn reply(&self, reply: Value, handle: &Handle) {
        if let Ok(reply) = serde_json::from_value::<ActionReply>(reply) {
            let title = if reply.error.starts_with("Promotion:") {
                "Module promotion failed"
            } else {
                "Module selection failed"
            };
            handle.alert(title, reply.error);
        }
    }

    fn declaration(&self) -> heiko_ui_plugin::Declaration {
        // Its `start` lists the Luau signatures of the tools in the run's
        // plan and nests `Direct` tools under `codemode`, so every plugin
        // that adds tools comes first.
        heiko_ui_plugin::Declaration::new()
            .after(&[
                "heiko-agents",
                "heiko-luau-plugins",
                "heiko-mcp",
                "heiko-tools",
                "heiko-vcs",
            ])
            .seams(&[
                heiko_ui_plugin::Seam::Tools,
                heiko_ui_plugin::Seam::Start,
            ])
            .services(&[heiko_decide::SERVICE])
    }

    fn manifest(&self) -> Manifest<Self> {
        Manifest::new()
            .contribute(points::CARD, card)
            .contribute(points::INSPECTOR, inspector)
            .contribute_many(points::INBOX, inbox)
            .contribute(points::STATUS, |at: &AtRun, view| {
                let scripts = view
                    .cards(&at.run.id)
                    .iter()
                    .filter(|card| card.tool == NAME)
                    .count();
                let keys = view.state.map_or(0, |state| state.store.len());
                let state = match (scripts, keys) {
                    (0, 0) => "no scripts yet".to_owned(),
                    (1, keys) => format!("1 script · {keys} stored"),
                    (n, keys) => format!("{n} scripts · {keys} stored"),
                };
                Some(PluginStatus {
                    name: PLUGIN.into(),
                    state,
                    tone: theme::Tone::Quiet,
                })
            })
    }

    /// What a tree's buttons ask: the [`Action`] in their arguments,
    /// or the script or an output item opened or closed.
    fn on_action(
        &self,
        action: &str,
        args: &Value,
        view: &mut ViewCx<'_, Self>,
    ) {
        match action {
            ACT => {
                if let Ok(action) =
                    serde_json::from_value::<Action>(args.clone())
                {
                    view.handle.act(action);
                }
            }
            OPEN => {
                if let (Some(key), Some(open)) = (
                    args.get("key").and_then(Value::as_str),
                    args.get("open").and_then(Value::as_bool),
                ) {
                    view.handle.set_ui(key, Some(Value::Bool(open)));
                }
            }
            _ => {}
        }
    }
}

/// A button's action: carry out the [`Action`] its arguments hold.
const ACT: &str = "act";

/// A button that asks the host half for `action`.
fn button(label: &str, action: &Action) -> Node {
    Node::Button {
        label: label.into(),
        action: ACT.into(),
        args: serde_json::to_value(action).unwrap_or(Value::Null),
        kind: Kind::Plain,
        icon: None,
        size: ButtonSize::Small,
        wide: false,
    }
}

fn icon(name: &str, tone: Tone) -> Node {
    Node::Icon {
        name: name.into(),
        tone,
    }
}

fn mono(text: impl Into<String>) -> Node {
    Node::Mono { text: text.into() }
}

fn heading(text: impl Into<String>) -> Node {
    Node::Heading { text: text.into() }
}

fn code(lang: &str, text: impl AsRef<str>) -> Node {
    Node::Code {
        lang: Some(lang.into()),
        text: text.as_ref().to_owned(),
        first_line: None,
    }
}

/// A line marked by an icon in its tone: an error, a verdict.
fn marked(name: &str, tone: Tone, text: impl Into<String>) -> Node {
    Node::row([icon(name, tone), mono(text)])
}

/// Its entry on the Plugins screen: the decider is optional.
pub fn description(decide: bool) -> String {
    if decide {
        "Runs Luau scripts that call tools, with the decider".to_owned()
    } else {
        "Runs Luau scripts that call tools; with a TypeSafe key (Models), \
         scripts ask the decider too"
            .to_owned()
    }
}

/// The `codemode` step: one row, which opens to its calls.
pub fn card(at: &AtCard, view: &mut ViewCx<'_, CodemodeUi>) -> Option<Step> {
    if at.tool != NAME {
        return None;
    }
    let data = &at.data;
    let open = |key: String| {
        view.ui_value(&open_key(&key))
            .and_then(Value::as_bool)
            .unwrap_or(false)
    };
    let opened = Opened {
        calls: open(calls_key(&at.call_id)),
        code: open(code_key(&at.call_id)),
        printed: open(printed_key(&at.call_id)),
    };
    Some(step(&at.call_id, data, opened))
}

/// What of a `codemode` call the person opened, as the plugin's UI
/// state keeps it: its calls, its script and what it printed.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Opened {
    pub calls: bool,
    pub code: bool,
    pub printed: bool,
}

/// [`card`] for the call `call_id` with `data`, as far as it is
/// `opened`.
pub fn step(call_id: &str, data: &CallData, opened: Opened) -> Step {
    let calls = calls(call_id, data);
    let details = data.result.as_ref().and_then(|r| r.details.as_ref());
    let failed = data
        .result
        .as_ref()
        .and_then(|result| failure(&result.text, result.error));
    let (receipt, line_failed) = receipt(&calls, failed.as_deref());
    Step {
        subject: Some(subject(&calls, data.result.is_some())),
        receipt,
        failed: line_failed,
        body: Some(body(
            call_id,
            script(data),
            &calls,
            failed.as_deref(),
            details,
            opened,
        )),
        kind: Some(theme::ToolKind::Run),
        ..Step::default()
    }
}

/// The card under the row, there while it is `opened`: the calls, each
/// as its tool draws it; under them the script and what it printed,
/// when opened too, why it `failed` and what it stored; at the foot its
/// wall time and the buttons that show the script and what it printed.
pub fn body(
    call_id: &str,
    code: &str,
    calls: &Calls,
    failed: Option<&str>,
    details: Option<&Value>,
    opened: Opened,
) -> Body {
    let Opened {
        calls: open,
        code: code_open,
        printed: printed_open,
    } = opened;
    let returned: Vec<&str> = calls
        .rows
        .iter()
        .filter_map(|row| row.value.as_deref())
        .collect();
    let printed = details
        .map(|details| printed(details, &returned))
        .unwrap_or_default();
    let mut after = Vec::new();
    if !calls.complete {
        after.push(Body::output(vec![
            "More calls were made than the result lists.".into(),
        ]));
    }
    if code_open {
        after.push(Body::Code {
            lang: Some("luau".into()),
            text: formatted(code).to_string(),
            first_line: Some(1),
        });
    }
    if printed_open && !printed.is_empty() {
        after.push(Body::Output {
            lines: printed.lines.clone(),
            bad: Some(Vec::new()),
            quiet: printed.quiet.clone(),
            foot: Vec::new(),
            copy: false,
        });
    }
    if let Some(error) = failed {
        let lines: Vec<String> = error.lines().map(str::to_owned).collect();
        after.push(Body::Output {
            bad: Some((0..lines.len()).collect()),
            lines,
            quiet: Vec::new(),
            foot: Vec::new(),
            copy: false,
        });
    }
    let writes = details
        .and_then(|details| details.get("store"))
        .and_then(|store| serde_json::from_value::<Writes>(store.clone()).ok())
        .filter(|writes| !writes.is_empty());
    if let Some(writes) = writes {
        let mut parts = Vec::new();
        if !writes.set.is_empty() {
            let keys: Vec<&str> =
                writes.set.keys().map(String::as_str).collect();
            parts.push(format!("stored {}", keys.join(", ")));
        }
        if !writes.delete.is_empty() {
            parts.push(format!("deleted {}", writes.delete.join(", ")));
        }
        after.push(Body::output(vec![parts.join(" · ")]));
    }
    let foot = details
        .and_then(|details| details["wall_ms"].as_u64())
        .map(wall)
        .into_iter()
        .collect();
    let mut actions = Vec::new();
    if !printed.is_empty() {
        actions.push(foot_button(
            &printed_key(call_id),
            printed_open,
            "Show what it printed",
            "Hide what it printed",
        ));
    }
    if !code.is_empty() {
        actions.push(foot_button(
            &code_key(call_id),
            code_open,
            "Show the script",
            "Hide the script",
        ));
    }
    Body::Calls {
        calls: calls.rows.iter().map(inner).collect(),
        open,
        key: open_key(&calls_key(call_id)),
        after,
        foot,
        actions,
    }
}

/// The inspector: the store a run's scripts kept, its repository's
/// modules, its own, and its promotion requests.
pub fn inspector(_: &AtRun, view: &mut ViewCx<'_, CodemodeUi>) -> Option<Node> {
    let state = view.state?;
    let run = view.run.map(|run| &run.id);
    Some(inspector_tree(state, run))
}

/// The inspector's tree for `state`, in `run` when there is one.
pub fn inspector_tree(state: &State, run: Option<&RunId>) -> Node {
    let mut sections = vec![store_section(state, run)];
    if let Some((run, pin)) = run
        .and_then(|run| Some((run, state.repository_pins.get(run.0.as_ref())?)))
    {
        sections.push(repository_section(pin, run));
    }
    sections.push(modules_section(&state.modules, run));
    if let Some(run) = run {
        sections.push(promotions_section(&state.promotions, run));
    }
    Node::stack(sections)
}

/// The store a run's scripts kept, key by key, and its scripts' private
/// inference traces, each a section that opens to what it holds.
fn store_section(state: &State, run: Option<&RunId>) -> Node {
    let run = run.map_or(String::new(), ToString::to_string);
    let mut section =
        vec![heading(format!("Codemode store · {}", state.store.len()))];
    section.push(if state.store.is_empty() {
        Node::text("Its scripts deleted everything they stored.")
    } else {
        Node::Rows {
            rows: state
                .store
                .iter()
                .map(|(key, value)| KeyValue {
                    key: key.clone(),
                    value: preview(&value.to_string(), 200),
                })
                .collect(),
        }
    });
    let inference = inference_traces(state);
    if !inference.is_empty() {
        section.push(heading("Inference traces"));
        section.extend(inference.into_iter().map(|(id, trace)| {
            Node::Section {
                small: false,
                lead: Vec::new(),
                id: format!("codemode-trace-{run}-{id}"),
                title: format!("{id} · {}", trace.status()),
                open: false,
                children: trace_sections(&trace, true)
                    .into_iter()
                    .flat_map(|(name, value)| {
                        [
                            heading(name),
                            Node::Code {
                                lang: None,
                                text: value,
                                first_line: None,
                            },
                        ]
                    })
                    .collect(),
            }
        }));
    }
    Node::stack(section)
}

/// The selected version first, followed by each previous immutable version.
fn modules_section(library: &modules::Library, run: Option<&RunId>) -> Node {
    let mut section = vec![heading(format!(
        "Codemode modules · {}",
        library.selected().len()
    ))];
    if library.selected().is_empty() {
        section.push(Node::text("No modules defined in this run."));
        return Node::stack(section);
    }
    let Some(run) = run else {
        return Node::stack(section);
    };
    for (name, selected) in library.selected() {
        section.push(heading(name.clone()));
        if let Some(definition) = library.versions().get(selected) {
            section.push(version_row(
                definition,
                true,
                library.tests(selected),
                Scope::Run(run),
            ));
        }
        let previous: Vec<_> = library
            .versions()
            .values()
            .filter(|definition| {
                definition.name() == name && definition.version() != selected
            })
            .collect();
        if !previous.is_empty() {
            section.push(Node::text("Previous immutable versions"));
            for definition in previous {
                section.push(version_row(
                    definition,
                    false,
                    library.tests(definition.version()),
                    Scope::Run(run),
                ));
            }
        }
    }
    Node::stack(section)
}

/// Draw only definitions captured in this run's persisted repository pin.
fn repository_section(pin: &modules::RepositoryPin, run: &RunId) -> Node {
    let mut section = vec![heading(format!(
        "Repository modules · {} selected",
        pin.selected.len()
    ))];
    for (name, version) in &pin.selected {
        if let Some(definition) = pin.resolve(name, Some(version)) {
            section.push(heading(name.clone()));
            section.push(version_row(definition, true, &[], Scope::Pin(run)));
        }
    }
    for definition in pin.versions.values() {
        if pin
            .selected
            .get(definition.name())
            .is_some_and(|version| version == definition.version())
        {
            continue;
        }
        section.push(heading(definition.name().to_owned()));
        section.push(version_row(definition, false, &[], Scope::Pin(run)));
    }
    Node::stack(section)
}

/// How the request `request` was decided in `records`: each decision
/// of this exact request, by its id, its owner and its digest. None
/// while it waits on the person.
fn decisions(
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
fn requests_of<'a>(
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

/// A request, exactly: where it would go, its digest, what it depends
/// on, its source, its signatures and its tests' evidence.
fn exact_request(request: &promotion::Request) -> Vec<Node> {
    let mut exact = vec![
        Node::text(format!(
            "Repository: {} · key {}",
            request.repository_scope, request.repository_key
        )),
        Node::text(format!("Content digest: {}", request.digest)),
        Node::text(format!(
            "Dependencies: {}",
            compact_json_preview(request.root.dependencies(), 2048)
        )),
        Node::text(format!(
            "Closure: {}",
            compact_json_preview(&request.versions, 4096)
        )),
        Node::text(format!("Test evidence: {}", request.tests.len())),
        code("luau", formatted(request.root.source())),
        code(
            "json",
            compact_json_preview(request.root.signatures(), 16 * 1024),
        ),
    ];
    exact.extend(
        request
            .tests
            .iter()
            .map(|test| code("json", compact_json_preview(test, 4096))),
    );
    exact
}

/// What the project's inbox holds of its runs' modules (ADR 0075): each
/// request to promote one to the repository that no one decided.
pub fn inbox(
    at: &AtProject,
    view: &mut ViewCx<'_, CodemodeUi>,
) -> Vec<InboxItem> {
    let mut seen = std::collections::BTreeSet::new();
    view.runs()
        .into_iter()
        .filter(|(run, _)| run.project == at.project)
        .flat_map(|(run, state)| inbox_items(&state.promotions, &run.id))
        // A request recorded twice is one item.
        .filter(|item| seen.insert(item.id.clone()))
        .collect()
}

/// [`inbox`] for the requests `run` made in `records`: one item for
/// each that waits, with the two decisions the run's panel gives it.
/// A request does not hold its run, so the item is no run's.
pub fn inbox_items(
    records: &[promotion::Record],
    run: &RunId,
) -> Vec<InboxItem> {
    requests_of(records, run)
        .into_iter()
        .filter(|request| decisions(records, request).is_empty())
        .map(|request| inbox_item(request, run))
        .collect()
}

/// The id of `run`'s request `request_id` among its project's inbox
/// items.
pub fn promotion_item_id(run: &RunId, request_id: &str) -> String {
    format!("promotion:{run}:{request_id}")
}

fn inbox_item(request: &promotion::Request, run: &RunId) -> InboxItem {
    let module = format!("{}@{}", request.root.name(), request.root.version());
    let answer = |label: &str, decision, primary, said: String| InboxAction {
        label: label.into(),
        action: ACT.into(),
        args: serde_json::to_value(Action::Promote {
            run: run.clone(),
            request_id: request.id.clone(),
            decision,
        })
        .unwrap_or(Value::Null),
        primary,
        said,
    };
    InboxItem {
        id: promotion_item_id(run, &request.id),
        mark: InboxMark::Icon(heiko_ui_data::assets::Icon::Braces),
        title: "Modules".into(),
        line: format!("{module} asks to be the repository's"),
        at: None,
        run: None,
        issue: None,
        detail: Node::stack(exact_request(request)),
        prompt: format!(
            "A run asks to keep {module} for the repository's runs"
        ),
        actions: vec![
            answer(
                "Approve",
                promotion::Decision::Approved,
                true,
                format!("You approved {module}"),
            ),
            answer(
                "Decline",
                promotion::Decision::Declined,
                false,
                format!("You declined {module}"),
            ),
        ],
        open: None,
    }
}

fn promotions_section(records: &[promotion::Record], run: &RunId) -> Node {
    let requests = requests_of(records, run);
    let mut section = vec![heading(format!(
        "Repository promotion requests · {}",
        requests.len()
    ))];
    for request in requests {
        let status = match decisions(records, request).as_slice() {
            [] => "Pending",
            [promotion::Decision::Approved] => "Approved",
            [promotion::Decision::Declined] => "Declined",
            _ => "Conflicting",
        };
        let mut card = vec![
            mono(format!(
                "{status} · {}@{} · {}",
                request.root.name(),
                request.root.version(),
                request.id
            )),
            Node::Section {
                small: false,
                lead: Vec::new(),
                id: format!("codemode-promotion-{run}-{}", request.id),
                title: "Show exact request".into(),
                open: false,
                children: exact_request(request),
            },
        ];
        if status == "Pending" {
            card.push(Node::row(
                [
                    ("Approve", promotion::Decision::Approved),
                    ("Decline", promotion::Decision::Declined),
                ]
                .map(|(label, decision)| {
                    button(
                        label,
                        &Action::Promote {
                            run: run.clone(),
                            request_id: request.id.clone(),
                            decision,
                        },
                    )
                }),
            ));
        }
        section.push(Node::Card {
            children: vec![Node::stack(card)],
        });
    }
    Node::stack(section)
}

/// Where a module version is listed: among the run's own, which it can
/// select and which have tests, or in its repository's pin.
#[derive(Clone, Copy)]
enum Scope<'a> {
    Run(&'a RunId),
    Pin(&'a RunId),
}

/// One module version: what it is, its source, signatures and tests,
/// each a section that opens; a previous one of the run's own can be
/// selected.
fn version_row(
    definition: &modules::Definition,
    selected: bool,
    tests: &[modules::ModuleTest],
    scope: Scope<'_>,
) -> Node {
    let name = definition.name();
    let version = definition.version();
    let (run, own) = match scope {
        Scope::Run(run) => (run, true),
        Scope::Pin(run) => (run, false),
    };
    let id = |what: &str| {
        format!(
            "codemode-module-{}-{run}-{what}-{version}",
            if own { "run" } else { "pin" }
        )
    };
    let mut header = vec![mono(format!(
        "{} · {}",
        if selected { "Selected" } else { "Version" },
        version
    ))];
    if !selected && own {
        header.push(Node::Spacer);
        header.push(button(
            "Select version",
            &Action::Select {
                run: run.clone(),
                name: name.to_owned(),
                version: version.to_owned(),
            },
        ));
    }
    // Compact definitions are bounded at 16 KiB; no pretty-print
    // amplification.
    let signatures = serde_json::to_string(definition.signatures())
        .expect("signatures are JSON");
    let mut row = vec![
        Node::row(header),
        Node::text(format!(
            "Signatures: {}",
            compact_json_preview(definition.signatures(), 1024)
        )),
        Node::text(format!(
            "Dependencies: {}",
            if definition.dependencies().is_empty() {
                "none".to_owned()
            } else {
                definition
                    .dependencies()
                    .iter()
                    .map(|(name, version)| format!("{name}@{version}"))
                    .collect::<Vec<_>>()
                    .join(", ")
            }
        )),
        Node::Section {
            small: false,
            lead: Vec::new(),
            id: id("source"),
            title: "Show source".into(),
            open: false,
            children: vec![code("luau", formatted(definition.source()))],
        },
        Node::Section {
            small: false,
            lead: Vec::new(),
            id: id("signatures"),
            title: "Show signatures".into(),
            open: false,
            children: vec![code("json", signatures)],
        },
    ];
    if own {
        row.push(mono(format!("Controlled tests · {}", tests.len())));
        row.push(Node::text(
            "Tests use supplied fake calls and exact module versions; \
             passing is evidence for those inputs, not proof of live \
             behavior.",
        ));
        for (index, test) in tests.iter().enumerate() {
            row.push(test_section(
                test,
                index,
                version,
                id(&format!("test-{index}")),
            ));
        }
    }
    Node::Card {
        children: vec![Node::stack(row)],
    }
}

/// A module's test: whether it passed, and, open, its script, the fake
/// calls it was given, what it returned and called, and its error.
fn test_section(
    test: &modules::ModuleTest,
    index: usize,
    version: &str,
    id: String,
) -> Node {
    let report = test.result();
    let mut children = vec![
        code("luau", formatted(test.code())),
        Node::text(format!(
            "Fake calls: {}",
            compact_json_preview(&test.tools(), 2048)
        )),
        Node::text(format!(
            "Output{}: {}",
            if report.output_truncated {
                " (truncated)"
            } else {
                ""
            },
            preview(&report.output, 2048)
        )),
        Node::text(format!(
            "Calls: {}",
            compact_json_preview(&report.calls, 2048)
        )),
    ];
    if let Some(error) = &report.error {
        children.push(marked(
            "blocked",
            Tone::Bad,
            format!(
                "Error{}: {}",
                if report.error_truncated {
                    " (truncated)"
                } else {
                    ""
                },
                preview(error, 2048)
            ),
        ));
    }
    Node::Section {
        small: false,
        lead: Vec::new(),
        id,
        title: format!(
            "{} · test {} · {}",
            if report.passed { "Passed" } else { "Failed" },
            index + 1,
            version
        ),
        open: false,
        children,
    }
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
            sections.push(("Usage provenance", "SDK zero or default usage does not establish zero provider usage.".into()));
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
        sections.push(("Trace", format!("{} attempt reservations · no terminal trace; final usage unknown.", trace.reservations.len())));
    }
    sections
}

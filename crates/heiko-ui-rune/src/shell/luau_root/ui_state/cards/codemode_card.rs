#![allow(dead_code, unused_imports)]
pub(crate) mod types {
    // Bounded read model and actions for `heiko-codemode` call cards from
    // streaming and stored data (#379).

    use heiko_ui_client::common::bind_revision;
    use serde::{Deserialize, Serialize};

    /// Plugin owner for all codemode call cards.
    pub const OWNER: &str = "heiko-codemode";

    pub const MAX_CARDS: usize = 64;
    pub const MAX_ROWS_PER_CARD: usize = 256;
    pub const MAX_ARGS_BYTES: usize = 512;
    pub const MAX_ERROR_BYTES: usize = 512;
    pub const MAX_PROGRESS_BYTES: usize = 256;
    pub const MAX_SCRIPT_BYTES: usize = 8192;
    pub const MAX_PRINTED_LINES: usize = 128;
    pub const MAX_PRINTED_LINE_BYTES: usize = 512;
    pub const MAX_MARKS_PER_ROW: usize = 8;

    /// Scoped key for one nested call inside a codemode card (`"{call_id}/{inner_id}"`).
    pub fn scoped_nested_key(call_id: &str, inner_id: &str) -> String {
        format!("{call_id}/{inner_id}")
    }

    /// Optional native body slot name for an expanded nested call row.
    pub fn nested_body_slot(call_id: &str, inner_id: &str) -> String {
        format!("native/codemode-nested/{call_id}/{inner_id}")
    }

    heiko_ui_client::define_str_enum! {
        /// Where a codemode card's rows came from.
        pub enum SourceKind {
            Live => "live",
            Stored => "stored",
            Malformed => "malformed",
        }
    }

    heiko_ui_client::define_str_enum! {
        /// Normalized status of one nested call row.
        pub enum NestedStatus {
            Running => "running",
            Ok => "ok",
            Error => "error",
            Unknown => "unknown",
        }
    }

    /// One nested tool or decider call inside a `codemode` script card.
    #[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
    #[serde(deny_unknown_fields)]
    pub struct NestedCallRow {
        pub inner_id: String,
        pub scoped_key: String,
        pub name: String,
        pub args_preview: String,
        pub status: NestedStatus,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        pub ms: Option<u64>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        pub error: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        pub cost_label: Option<String>,
        #[serde(default)]
        pub usage_uncertain: bool,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        pub progress: Option<String>,
        #[serde(default)]
        pub marks: Vec<String>,
        #[serde(default)]
        pub expanded: bool,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        pub body_slot: Option<String>,
    }

    /// Projected view of one `codemode` tool call card.
    ///
    /// `script_text` is strictly inert display text and is never evaluated.
    #[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
    #[serde(deny_unknown_fields)]
    pub struct CodemodeCallCard {
        pub call_id: String,
        pub owner: String,
        pub source_kind: SourceKind,
        pub subject: String,
        #[serde(default)]
        pub receipt: Vec<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        pub failed: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        pub elapsed_label: Option<String>,
        #[serde(default)]
        pub rows: Vec<NestedCallRow>,
        pub complete: bool,
        pub calls_open: bool,
        pub code_open: bool,
        pub printed_open: bool,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        pub script_text: Option<String>,
        #[serde(default)]
        pub printed_lines: Vec<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        pub store_summary: Option<String>,
        pub has_script: bool,
        pub has_printed: bool,
    }

    /// Bounded read model for all `codemode` call cards on the active run.
    #[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
    #[serde(deny_unknown_fields)]
    pub struct View {
        pub run: String,
        pub revision: String,
        pub cards: Vec<CodemodeCallCard>,
    }
}
// Bounded host projection and expansion state for `heiko-codemode` call cards
// from streaming and stored data (#379).
//
// Normalizes live (`CallData::nested` + `CallData::updates`) and stored
// (`result.details.calls`) rows identically to `heiko_codemode::ui`, rejects
// mismatched `call_id` / stale updates, maps malformed stored details or
// absent results to [`SourceKind::Malformed`] without inferring success, and
// keeps script text strictly inert.
use std::collections::BTreeSet;

use heiko_agent::tool::RunId;
use heiko_ui_plugin::{
    CallData,
    CardMark,
    NestedMark,
    wire_dto::codemode::StoreWritesMirror,
};
use heiko_ui_state::{
    route::Route,
    view::{Item, RunView, ToolCard, ToolState},
};
use serde_json::Value;
pub(crate) use types::*;

pub(crate) use self::types::{
    CodemodeCallCard,
    MAX_ARGS_BYTES,
    MAX_CARDS,
    MAX_ERROR_BYTES,
    MAX_MARKS_PER_ROW,
    MAX_PRINTED_LINE_BYTES,
    MAX_PRINTED_LINES,
    MAX_PROGRESS_BYTES,
    MAX_ROWS_PER_CARD,
    MAX_SCRIPT_BYTES,
    NestedCallRow,
    NestedStatus,
    OWNER,
    SourceKind,
    View,
    scoped_nested_key,
};
use crate::{
    shell::luau_root::{
        canonical_digest as digest,
        display_capped as display,
        plugin_helpers::{local_ui_bool, local_ui_set_raw},
    },
    state::RuneShellState,
};

const TOOL_NAME: &str = "codemode";
const UI_NAMESPACE: &str = "heiko-codemode-card";

/// UI state key for a card's calls fold (mirrors `heiko_codemode::ui::calls_key`).
pub(crate) fn calls_key(call_id: &str) -> String {
    format!("codemode-calls-{call_id}")
}

/// UI state key for a card's script fold (mirrors `heiko_codemode::ui::code_key`).
pub(crate) fn code_key(call_id: &str) -> String {
    format!("codemode-code-{call_id}")
}

/// UI state key for a card's printed output fold (mirrors `heiko_codemode::ui::printed_key`).
pub(crate) fn printed_key(call_id: &str) -> String {
    format!("codemode-printed-{call_id}")
}

/// UI state key for one nested call row inside a codemode card.
pub(crate) fn nested_key(call_id: &str, inner_id: &str) -> String {
    format!("codemode-nested-{call_id}/{inner_id}")
}

fn scoped_ui_key(run_id: &str, key: &str) -> String {
    format!("{run_id}\u{1f}{key}")
}

fn is_open(state: &RuneShellState, run_id: &str, key: &str) -> bool {
    local_ui_bool(state, UI_NAMESPACE, &scoped_ui_key(run_id, key))
}

fn toggle_open(state: &mut RuneShellState, run_id: &str, key: &str) {
    let next = !is_open(state, run_id, key);
    local_ui_set_raw(
        state,
        UI_NAMESPACE,
        scoped_ui_key(run_id, key),
        Value::Bool(next),
    );
}

/// Mirrors `heiko_codemode::ui::wall`.
pub(crate) fn wall(ms: u64) -> String {
    if ms < 1000 {
        format!("{ms} ms")
    } else {
        format!("{:.1} s", ms as f64 / 1000.0)
    }
}

/// Mirrors `heiko_codemode::ui::failure`.
pub(crate) fn failure(text: &str, failed: bool) -> Option<String> {
    if !failed {
        return None;
    }
    let Some((_, rest)) = text.split_once("\nOutput:\n") else {
        let trimmed = text.trim();
        return (!trimmed.is_empty()).then(|| trimmed.to_owned());
    };
    let (_, error) = rest.rsplit_once("Script error:\n")?;
    let head = error.split("\n\n").next().unwrap_or(error);
    let trimmed = head.trim();
    (!trimmed.is_empty()).then(|| trimmed.to_owned())
}

fn display_multiline_capped(text: &str, limit: usize) -> String {
    let mut out = String::new();
    for ch in text.chars() {
        if ch.is_control() && ch != '\n' && ch != '\t' {
            continue;
        }
        if out.len() + ch.len_utf8() > limit {
            break;
        }
        out.push(ch);
    }
    out
}

fn strip_inner_id<'a>(call_id: &str, raw_id: &'a str) -> Option<&'a str> {
    let prefix = format!("{call_id}/");
    if let Some(rest) = raw_id.strip_prefix(&prefix) {
        return (!rest.is_empty()).then_some(rest);
    }
    // Reject any row id scoped to a different parent call_id.
    if raw_id.contains('/') {
        return None;
    }
    (!raw_id.is_empty()).then_some(raw_id)
}

fn format_cost(cost: Option<f64>) -> Option<String> {
    cost.filter(|value| value.is_finite() && *value >= 0.0)
        .map(|value| format!("${value:.4}"))
}

fn format_marks(marks: &[NestedMark]) -> Vec<String> {
    marks
        .iter()
        .take(MAX_MARKS_PER_ROW)
        .map(|mark| match &mark.mark {
            CardMark::Blocked { reason, by } => {
                let actor = by.as_deref().unwrap_or(mark.plugin.as_str());
                display(&format!("blocked by {actor}: {reason}"), 160)
            }
            CardMark::Flagged => {
                display(&format!("flagged by {}", mark.plugin), 120)
            }
        })
        .collect()
}

fn has_blocked_mark(marks: &[NestedMark]) -> bool {
    marks
        .iter()
        .any(|mark| matches!(mark.mark, CardMark::Blocked { .. }))
}

#[derive(Clone, Debug)]
struct NormalizedRow {
    inner_id: String,
    scoped_key: String,
    name: String,
    args_preview: String,
    status: NestedStatus,
    ms: Option<u64>,
    error: Option<String>,
    cost_label: Option<String>,
    usage_uncertain: bool,
    progress: Option<String>,
    marks: Vec<NestedMark>,
}

impl NormalizedRow {
    fn is_bad(&self) -> bool {
        matches!(self.status, NestedStatus::Error)
            || has_blocked_mark(&self.marks)
    }

    fn is_terminal(&self) -> bool {
        matches!(self.status, NestedStatus::Ok | NestedStatus::Error)
    }
}

fn parse_update_row(
    call_id: &str,
    row: &Value,
    card_running: bool,
) -> Option<NormalizedRow> {
    let obj = row.as_object()?;
    let raw_id = obj.get("id")?.as_str()?;
    let inner_id = strip_inner_id(call_id, raw_id)?.to_owned();
    let name = obj.get("name")?.as_str()?.to_owned();
    let status_str = obj.get("status")?.as_str()?;
    let status = match status_str {
        "running" => {
            if card_running {
                NestedStatus::Running
            } else {
                NestedStatus::Unknown
            }
        }
        "ok" => NestedStatus::Ok,
        "error" => NestedStatus::Error,
        "cancelled" => NestedStatus::Unknown,
        _ => return None,
    };
    let args_preview = display(
        obj.get("args").and_then(Value::as_str).unwrap_or_default(),
        MAX_ARGS_BYTES,
    );
    let ms = if status == NestedStatus::Running {
        None
    } else {
        obj.get("ms").and_then(Value::as_u64)
    };
    let error = obj
        .get("error")
        .and_then(Value::as_str)
        .filter(|err| !err.is_empty())
        .map(|err| display(err, MAX_ERROR_BYTES));
    let cost_label = format_cost(obj.get("cost").and_then(Value::as_f64));
    let usage_uncertain = obj
        .get("usage_uncertain")
        .and_then(Value::as_bool)
        .unwrap_or(false);
    Some(NormalizedRow {
        scoped_key: scoped_nested_key(call_id, &inner_id),
        inner_id,
        name: display(&name, 128),
        args_preview,
        status,
        ms,
        error,
        cost_label,
        usage_uncertain,
        progress: None,
        marks: Vec::new(),
    })
}

/// Normalizes live nested calls and updates in the exact order of
/// `heiko_codemode::ui::live_rows`, rejecting mismatched `call_id`s,
/// deduplicating rows, and ignoring stale running updates after completion.
fn live_rows(call_id: &str, card: &ToolCard) -> Vec<NormalizedRow> {
    let card_running = matches!(card.state, ToolState::Running);
    let data = &card.data;
    let mut keyed: Vec<((usize, u8, usize), NormalizedRow)> = Vec::new();

    for call in data.nested.iter().filter(|call| call.parent == call_id) {
        let Some(inner_id) = strip_inner_id(call_id, &call.id) else {
            continue;
        };
        let (status, error) = match &call.result {
            None => (
                if card_running {
                    NestedStatus::Running
                } else {
                    NestedStatus::Unknown
                },
                None,
            ),
            Some(result) if result.error => (
                NestedStatus::Error,
                Some(display(&result.text, MAX_ERROR_BYTES)),
            ),
            Some(_) => (NestedStatus::Ok, None),
        };
        let n = inner_id.parse::<usize>().unwrap_or(usize::MAX);
        let row = NormalizedRow {
            inner_id: inner_id.to_owned(),
            scoped_key: scoped_nested_key(call_id, inner_id),
            name: display(&call.tool, 128),
            args_preview: display(&call.args.to_string(), MAX_ARGS_BYTES),
            status,
            ms: None,
            error,
            cost_label: None,
            usage_uncertain: false,
            progress: (status == NestedStatus::Running)
                .then(|| call.partial.as_deref())
                .flatten()
                .map(|p| display(p, MAX_PROGRESS_BYTES)),
            marks: Vec::new(),
        };
        if let Some((_, existing)) = keyed
            .iter_mut()
            .find(|(_, existing)| existing.inner_id == row.inner_id)
        {
            // Never let a stale non-terminal entry overwrite a terminal row.
            if !existing.is_terminal() || row.is_terminal() {
                *existing = row;
            }
        } else {
            keyed.push(((n, 0, 0), row));
        }
    }

    let mut decide: Vec<((usize, u8, usize), NormalizedRow)> = Vec::new();
    for details in &data.updates {
        let Some(row_val) = details.get("decide") else {
            continue;
        };
        let Some(after) = details
            .get("after")
            .and_then(Value::as_u64)
            .and_then(|v| usize::try_from(v).ok())
        else {
            continue;
        };
        let Some(row) = parse_update_row(call_id, row_val, card_running) else {
            continue;
        };
        let n = row
            .inner_id
            .strip_prefix("decide/")
            .and_then(|num| num.parse::<usize>().ok())
            .unwrap_or(usize::MAX);
        if let Some((sort_key, kept)) = decide
            .iter_mut()
            .find(|(_, kept)| kept.inner_id == row.inner_id)
        {
            if !kept.is_terminal() || row.is_terminal() {
                *sort_key = (after, 1, n);
                *kept = row;
            }
        } else {
            decide.push(((after, 1, n), row));
        }
    }
    keyed.extend(decide);

    for details in &data.updates {
        let Some(row_val) = details.get("infer") else {
            continue;
        };
        let Some(mut latest) = parse_update_row(call_id, row_val, card_running)
        else {
            continue;
        };
        if let Some((_, row)) = keyed
            .iter_mut()
            .find(|(_, row)| row.inner_id == latest.inner_id)
        {
            if row.is_terminal() && !latest.is_terminal() {
                continue;
            }
            latest.progress = if latest.status == NestedStatus::Running {
                row.progress.take()
            } else {
                None
            };
            *row = latest;
        }
    }

    keyed.sort_by_key(|(key, _)| *key);
    keyed
        .into_iter()
        .take(MAX_ROWS_PER_CARD)
        .map(|(_, row)| row)
        .collect()
}

enum StoredParse {
    Rows {
        rows: Vec<NormalizedRow>,
        complete: bool,
    },
    Absent,
    Malformed,
}

/// Normalizes stored `details.calls`, rejecting mismatched `call_id` rows and
/// returning [`StoredParse::Malformed`] on corrupt structures rather than
/// inferring success.
fn stored_rows(call_id: &str, details: &Value) -> StoredParse {
    let Some(obj) = details.as_object() else {
        return StoredParse::Malformed;
    };
    let Some(calls_val) = obj.get("calls") else {
        return StoredParse::Absent;
    };
    let Some(arr) = calls_val.as_array() else {
        return StoredParse::Malformed;
    };
    let mut rows: Vec<NormalizedRow> = Vec::new();
    for entry in arr.iter().take(MAX_ROWS_PER_CARD) {
        let Some(entry_obj) = entry.as_object() else {
            return StoredParse::Malformed;
        };
        let Some(raw_id) = entry_obj.get("id").and_then(Value::as_str) else {
            return StoredParse::Malformed;
        };
        let Some(name) = entry_obj.get("name").and_then(Value::as_str) else {
            return StoredParse::Malformed;
        };
        let Some(status_str) = entry_obj.get("status").and_then(Value::as_str)
        else {
            return StoredParse::Malformed;
        };
        let status = match status_str {
            "ok" => NestedStatus::Ok,
            "error" => NestedStatus::Error,
            "running" | "cancelled" => NestedStatus::Unknown,
            _ => return StoredParse::Malformed,
        };
        // Reject rows belonging to another codemode call_id.
        let Some(inner_id) = strip_inner_id(call_id, raw_id) else {
            continue;
        };
        let row = NormalizedRow {
            inner_id: inner_id.to_owned(),
            scoped_key: scoped_nested_key(call_id, inner_id),
            name: display(name, 128),
            args_preview: display(
                entry_obj
                    .get("args")
                    .and_then(Value::as_str)
                    .unwrap_or_default(),
                MAX_ARGS_BYTES,
            ),
            status,
            ms: entry_obj.get("ms").and_then(Value::as_u64),
            error: entry_obj
                .get("error")
                .and_then(Value::as_str)
                .filter(|err| !err.is_empty())
                .map(|err| display(err, MAX_ERROR_BYTES)),
            cost_label: format_cost(
                entry_obj.get("cost").and_then(Value::as_f64),
            ),
            usage_uncertain: entry_obj
                .get("usage_uncertain")
                .and_then(Value::as_bool)
                .unwrap_or(false),
            progress: None,
            marks: Vec::new(),
        };
        if let Some(existing) = rows
            .iter_mut()
            .find(|existing| existing.inner_id == row.inner_id)
        {
            *existing = row;
        } else {
            rows.push(row);
        }
    }
    let complete = obj.get("complete").and_then(Value::as_bool).unwrap_or(true);
    StoredParse::Rows { rows, complete }
}

fn attach_marks(rows: &mut [NormalizedRow], data: &CallData) {
    for row in rows {
        let mut marks: Vec<NestedMark> =
            data.marks_of(&row.scoped_key).cloned().collect();
        if marks.is_empty() && row.inner_id != row.scoped_key {
            marks = data.marks_of(&row.inner_id).cloned().collect();
        }
        row.marks = marks;
    }
}

/// Mirrors `heiko_codemode::ui::counts` and `heiko_codemode::ui::subject`.
fn subject_for_rows(rows: &[NormalizedRow], ended: bool) -> String {
    let mut counts: Vec<(&str, usize)> = Vec::new();
    for row in rows {
        match counts.iter_mut().find(|(name, _)| *name == row.name) {
            Some((_, n)) => *n += 1,
            None => counts.push((&row.name, 1)),
        }
    }
    let mut parts = Vec::new();
    for (name, count) in counts {
        parts.push(match count {
            1 => name.to_owned(),
            n => format!("{name} ×{n}"),
        });
    }
    if rows.is_empty() && ended {
        parts.push("no calls".into());
    }
    parts.join(", ")
}

fn counted_calls(n: usize) -> String {
    if n == 1 {
        "1 call".into()
    } else {
        format!("{n} calls")
    }
}

/// Mirrors `heiko_codemode::ui::receipt`.
fn receipt_for_rows(
    rows: &[NormalizedRow],
    failed: Option<&str>,
) -> (Vec<String>, Option<String>) {
    let n = rows.len();
    let count = (n > 0).then(|| counted_calls(n));
    let mut parts = Vec::new();
    let line_failed = match failed {
        Some(error) => {
            parts.extend(count);
            Some(display(
                error.lines().next().unwrap_or_default(),
                MAX_ERROR_BYTES,
            ))
        }
        None => match rows.iter().filter(|row| row.is_bad()).count() {
            0 => {
                parts.extend(count);
                None
            }
            bad => Some(format!("{bad} of {n} failed")),
        },
    };
    if rows.iter().any(|row| row.usage_uncertain) {
        parts.push("final usage unknown".into());
    }
    (parts, line_failed)
}

fn human_size(bytes: usize) -> String {
    match bytes {
        0..1024 => format!("{bytes} B"),
        1024..1_048_576 => format!("{:.1} KB", bytes as f64 / 1024.0),
        _ => format!("{:.1} MB", bytes as f64 / 1_048_576.0),
    }
}

fn extract_printed_lines(details: Option<&Value>) -> Vec<String> {
    let Some(output) = details
        .and_then(|d| d.get("output"))
        .and_then(Value::as_array)
    else {
        return Vec::new();
    };
    let mut lines = Vec::new();
    for item in output {
        if lines.len() >= MAX_PRINTED_LINES {
            break;
        }
        let text = item.get("text").and_then(Value::as_str);
        let bytes = item.get("bytes").and_then(Value::as_u64).unwrap_or(0);
        match item.get("kind").and_then(Value::as_str) {
            _ if item.get("cut").and_then(Value::as_bool) == Some(true) => {
                for line in text.unwrap_or_default().lines() {
                    if lines.len() >= MAX_PRINTED_LINES {
                        break;
                    }
                    lines.push(display(line, MAX_PRINTED_LINE_BYTES));
                }
                if lines.len() < MAX_PRINTED_LINES {
                    lines.push(format!(
                        "[the card keeps the head of {}]",
                        human_size(bytes as usize)
                    ));
                }
            }
            Some("text") => {
                let Some(text) = text else { continue };
                for line in text.lines() {
                    if lines.len() >= MAX_PRINTED_LINES {
                        break;
                    }
                    lines.push(display(line, MAX_PRINTED_LINE_BYTES));
                }
            }
            Some("json") => {
                let Some(value) = item.get("value") else {
                    continue;
                };
                lines.push(display(&value.to_string(), MAX_PRINTED_LINE_BYTES));
            }
            Some("image") => {
                let mime =
                    item.get("mime").and_then(Value::as_str).unwrap_or("image");
                lines.push(format!(
                    "[image · {mime} · {}]",
                    human_size(bytes as usize)
                ));
            }
            _ => {}
        }
    }
    lines
}

fn extract_store_summary(details: Option<&Value>) -> Option<String> {
    let store = details?.get("store")?;
    let writes: StoreWritesMirror =
        serde_json::from_value(store.clone()).ok()?;
    if writes.set.is_empty() && writes.delete.is_empty() {
        return None;
    }
    let mut parts = Vec::new();
    if !writes.set.is_empty() {
        let keys: Vec<&str> = writes.set.keys().map(String::as_str).collect();
        parts.push(format!("stored {}", keys.join(", ")));
    }
    if !writes.delete.is_empty() {
        parts.push(format!("deleted {}", writes.delete.join(", ")));
    }
    Some(display(&parts.join(" · "), 256))
}

fn project_card(
    state: &RuneShellState,
    run: &RunView,
    card: &ToolCard,
) -> CodemodeCallCard {
    let run_id = run.id.0.as_ref();
    let call_id = card.call_id.as_str();
    let details = card
        .data
        .result
        .as_ref()
        .and_then(|result| result.details.as_ref());

    let (source_kind, mut norm_rows, complete, malformed_reason) =
        match (&card.data.result, &card.state) {
            (Some(result), _) => match details {
                Some(details_val) => match stored_rows(call_id, details_val) {
                    StoredParse::Rows { rows, complete } => {
                        (SourceKind::Stored, rows, complete, None)
                    }
                    StoredParse::Absent => {
                        if result.error {
                            (SourceKind::Stored, Vec::new(), true, None)
                        } else {
                            (
                                SourceKind::Malformed,
                                Vec::new(),
                                false,
                                Some(
                                    "Malformed codemode call details"
                                        .to_owned(),
                                ),
                            )
                        }
                    }
                    StoredParse::Malformed => (
                        SourceKind::Malformed,
                        Vec::new(),
                        false,
                        Some("Malformed codemode call details".to_owned()),
                    ),
                },
                None => {
                    if result.error {
                        (SourceKind::Stored, Vec::new(), true, None)
                    } else {
                        (
                            SourceKind::Malformed,
                            Vec::new(),
                            false,
                            Some("Missing codemode call details".to_owned()),
                        )
                    }
                }
            },
            (None, ToolState::Running) => {
                (SourceKind::Live, live_rows(call_id, card), true, None)
            }
            // Never infer success when the tool is no longer running yet has no result.
            (None, ToolState::Failed(err)) => (
                SourceKind::Malformed,
                live_rows(call_id, card),
                false,
                Some(if err.trim().is_empty() {
                    "Codemode call failed without result".to_owned()
                } else {
                    display(err, MAX_ERROR_BYTES)
                }),
            ),
            (None, ToolState::Blocked { reason, .. }) => (
                SourceKind::Malformed,
                live_rows(call_id, card),
                false,
                Some(if reason.trim().is_empty() {
                    "Codemode call was blocked".to_owned()
                } else {
                    display(reason, MAX_ERROR_BYTES)
                }),
            ),
            (None, ToolState::Done { .. } | ToolState::Flagged { .. }) => (
                SourceKind::Malformed,
                live_rows(call_id, card),
                false,
                Some("Missing codemode result".to_owned()),
            ),
        };

    attach_marks(&mut norm_rows, &card.data);

    let script_failure = card
        .data
        .result
        .as_ref()
        .and_then(|result| failure(&result.text, result.error));
    let raw_failed = script_failure.or(malformed_reason);

    let ended =
        card.data.result.is_some() || !matches!(card.state, ToolState::Running);
    let subject =
        if source_kind == SourceKind::Malformed && norm_rows.is_empty() {
            "malformed details".to_owned()
        } else {
            subject_for_rows(&norm_rows, ended)
        };
    let (mut receipt, failed) =
        receipt_for_rows(&norm_rows, raw_failed.as_deref());
    if source_kind == SourceKind::Malformed
        && !receipt.iter().any(|part| part == "malformed")
    {
        receipt.push("malformed".into());
    }

    let calls_open = is_open(state, run_id, &calls_key(call_id));
    let code_open = is_open(state, run_id, &code_key(call_id));
    let printed_open = is_open(state, run_id, &printed_key(call_id));

    let raw_script = card
        .data
        .args
        .get("code")
        .and_then(Value::as_str)
        .unwrap_or_default();
    let has_script = !raw_script.is_empty();
    let script_text = (code_open && has_script)
        .then(|| display_multiline_capped(raw_script, MAX_SCRIPT_BYTES));

    let all_printed = extract_printed_lines(details);
    let has_printed = !all_printed.is_empty();
    let printed_lines = if printed_open {
        all_printed
    } else {
        Vec::new()
    };

    let elapsed_label = details
        .and_then(|d| d.get("wall_ms"))
        .and_then(Value::as_u64)
        .map(wall);
    let store_summary = extract_store_summary(details);

    let rows = norm_rows
        .into_iter()
        .map(|row| {
            let expanded =
                is_open(state, run_id, &nested_key(call_id, &row.inner_id));
            let marks = format_marks(&row.marks);
            NestedCallRow {
                inner_id: row.inner_id,
                scoped_key: row.scoped_key,
                name: row.name,
                args_preview: row.args_preview,
                status: row.status,
                ms: row.ms,
                error: row.error,
                cost_label: row.cost_label,
                usage_uncertain: row.usage_uncertain,
                progress: row.progress,
                marks,
                expanded,
                body_slot: None,
            }
        })
        .collect();

    CodemodeCallCard {
        call_id: card.call_id.clone(),
        owner: OWNER.to_owned(),
        source_kind,
        subject,
        receipt,
        failed,
        elapsed_label,
        rows,
        complete,
        calls_open,
        code_open,
        printed_open,
        script_text,
        printed_lines,
        store_summary,
        has_script,
        has_printed,
    }
}

#[derive(PartialEq)]
pub(crate) struct CodemodeCard {
    pub(crate) view: View,
    pub(crate) run_id: RunId,
}

impl CodemodeCard {
    pub(crate) fn capture(state: &RuneShellState) -> Option<Self> {
        state.with_workspace(|workspace| {
            let Route::Run(run_id) = workspace.route() else {
                return None;
            };
            let run = workspace.synced.runs.iter().find(|r| r.id == *run_id)?;
            let mut seen_calls = BTreeSet::new();
            let mut cards = Vec::new();
            for item in &run.items {
                if cards.len() >= MAX_CARDS {
                    break;
                }
                let Item::Tool(card) = item else {
                    continue;
                };
                if card.tool != TOOL_NAME {
                    continue;
                }
                if !seen_calls.insert(card.call_id.clone()) {
                    continue;
                }
                cards.push(project_card(state, run, card));
            }
            if cards.is_empty() {
                return None;
            }
            let run_str = run.id.0.to_string();
            let revision = digest((&run_str, &cards));
            Some(Self {
                view: View {
                    run: run_str,
                    revision,
                    cards,
                },
                run_id: run.id.clone(),
            })
        })
    }
}

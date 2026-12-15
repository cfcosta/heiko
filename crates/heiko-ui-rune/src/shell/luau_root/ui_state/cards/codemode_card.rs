//! Bounded host projection and expansion state for `heiko-codemode` call cards
//! from streaming and stored data (#379).

use heiko_agent::tool::RunId;
use heiko_ui_plugin::{
    CallData,
    CardMark,
    NestedMark,
    wire_dto::codemode::StoreWritesMirror,
};
use heiko_ui_state::view::{RunView, ToolCard, ToolState};
use serde::Serialize;
use serde_json::Value;

use super::{
    active_run,
    bool_field,
    str_field,
    trim_non_empty,
    u64_field,
    unique_tool_cards,
};
use crate::{
    shell::luau_root::{
        display_capped as display,
        plugin_helpers::local_ui_bool,
    },
    state::RuneShellState,
};

const OWNER: &str = "heiko-codemode";
const TOOL_NAME: &str = "codemode";
pub(crate) const UI_NAMESPACE: &str = "heiko-codemode-card";

const MAX_CARDS: usize = 64;
const MAX_ROWS_PER_CARD: usize = 256;
const MAX_ARGS_BYTES: usize = 512;
const MAX_ERROR_BYTES: usize = 512;
const MAX_PROGRESS_BYTES: usize = 256;
const MAX_SCRIPT_BYTES: usize = 8192;
const MAX_PRINTED_LINES: usize = 128;
const MAX_PRINTED_LINE_BYTES: usize = 512;
const MAX_MARKS_PER_ROW: usize = 8;

heiko_ui_client::define_str_enum! {
    pub(crate) enum SourceKind {
        Live => "live",
        Stored => "stored",
        Malformed => "malformed",
    }
}

heiko_ui_client::define_str_enum! {
    pub(crate) enum NestedStatus {
        Running => "running",
        Ok => "ok",
        Error => "error",
        Unknown => "unknown",
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub(crate) struct NestedCallRow {
    pub(crate) inner_id: String,
    pub(crate) scoped_key: String,
    pub(crate) name: String,
    pub(crate) args_preview: String,
    pub(crate) status: NestedStatus,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) ms: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) error: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) cost_label: Option<String>,
    pub(crate) usage_uncertain: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) progress: Option<String>,
    pub(crate) marks: Vec<String>,
    pub(crate) expanded: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) body_slot: Option<String>,
}

impl NestedCallRow {
    fn is_terminal(&self) -> bool {
        matches!(self.status, NestedStatus::Ok | NestedStatus::Error)
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub(crate) struct CodemodeCallCard {
    pub(crate) call_id: String,
    pub(crate) owner: String,
    pub(crate) source_kind: SourceKind,
    pub(crate) subject: String,
    pub(crate) receipt: Vec<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) failed: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) elapsed_label: Option<String>,
    pub(crate) rows: Vec<NestedCallRow>,
    pub(crate) complete: bool,
    pub(crate) calls_open: bool,
    pub(crate) code_open: bool,
    pub(crate) printed_open: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) script_text: Option<String>,
    pub(crate) printed_lines: Vec<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) store_summary: Option<String>,
    pub(crate) has_script: bool,
    pub(crate) has_printed: bool,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub(crate) struct View {
    pub(crate) run: String,
    pub(crate) cards: Vec<CodemodeCallCard>,
}

pub(crate) fn calls_key(call_id: &str) -> String {
    format!("codemode-calls-{call_id}")
}

pub(crate) fn code_key(call_id: &str) -> String {
    format!("codemode-code-{call_id}")
}

pub(crate) fn printed_key(call_id: &str) -> String {
    format!("codemode-printed-{call_id}")
}

pub(crate) fn nested_key(call_id: &str, inner_id: &str) -> String {
    format!("codemode-nested-{call_id}/{inner_id}")
}

fn is_open(state: &RuneShellState, run_id: &str, key: &str) -> bool {
    local_ui_bool(state, UI_NAMESPACE, &format!("{run_id}\u{1f}{key}"))
}

pub(crate) fn wall(ms: u64) -> String {
    if ms < 1000 {
        format!("{ms} ms")
    } else {
        format!("{:.1} s", ms as f64 / 1000.0)
    }
}

pub(crate) fn failure(text: &str, failed: bool) -> Option<String> {
    if !failed {
        return None;
    }
    let Some((_, rest)) = text.split_once("\nOutput:\n") else {
        return trim_non_empty(text).map(str::to_owned);
    };
    let (_, error) = rest.rsplit_once("Script error:\n")?;
    trim_non_empty(error.split("\n\n").next().unwrap_or(error))
        .map(str::to_owned)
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
    if let Some(rest) = raw_id.strip_prefix(&format!("{call_id}/")) {
        return (!rest.is_empty()).then_some(rest);
    }
    (!raw_id.contains('/') && !raw_id.is_empty()).then_some(raw_id)
}

fn format_mark(mark: &NestedMark) -> String {
    match &mark.mark {
        CardMark::Blocked { reason, by } => {
            let actor = by.as_deref().unwrap_or(mark.plugin.as_str());
            display(&format!("blocked by {actor}: {reason}"), 160)
        }
        CardMark::Flagged => {
            display(&format!("flagged by {}", mark.plugin), 120)
        }
    }
}

enum RowParse {
    Row(Box<NestedCallRow>),
    Skip,
    Malformed,
}

fn parse_json_row(call_id: &str, row: &Value, card_running: bool) -> RowParse {
    let Some(obj) = row.as_object() else {
        return RowParse::Malformed;
    };
    let (Some(raw_id), Some(name), Some(status_str)) = (
        obj.get("id").and_then(Value::as_str),
        obj.get("name").and_then(Value::as_str),
        obj.get("status").and_then(Value::as_str),
    ) else {
        return RowParse::Malformed;
    };
    let status = match status_str {
        "running" if card_running => NestedStatus::Running,
        "running" | "cancelled" => NestedStatus::Unknown,
        "ok" => NestedStatus::Ok,
        "error" => NestedStatus::Error,
        _ => return RowParse::Malformed,
    };
    let Some(inner_id) = strip_inner_id(call_id, raw_id) else {
        return RowParse::Skip;
    };
    let cost_label = obj
        .get("cost")
        .and_then(Value::as_f64)
        .filter(|v| v.is_finite() && *v >= 0.0)
        .map(|v| format!("${v:.4}"));
    RowParse::Row(Box::new(NestedCallRow {
        scoped_key: format!("{call_id}/{inner_id}"),
        inner_id: inner_id.to_owned(),
        name: display(name, 128),
        args_preview: display(
            obj.get("args").and_then(Value::as_str).unwrap_or_default(),
            MAX_ARGS_BYTES,
        ),
        ms: (status != NestedStatus::Running)
            .then(|| obj.get("ms").and_then(Value::as_u64))
            .flatten(),
        status,
        error: obj
            .get("error")
            .and_then(Value::as_str)
            .filter(|err| !err.is_empty())
            .map(|err| display(err, MAX_ERROR_BYTES)),
        cost_label,
        usage_uncertain: obj
            .get("usage_uncertain")
            .and_then(Value::as_bool)
            .unwrap_or(false),
        progress: None,
        marks: Vec::new(),
        expanded: false,
        body_slot: None,
    }))
}

fn upsert_keyed_row(
    list: &mut Vec<((usize, u8, usize), NestedCallRow)>,
    sort_key: (usize, u8, usize),
    row: NestedCallRow,
    update_key: bool,
) {
    if let Some((existing_key, existing)) =
        list.iter_mut().find(|(_, e)| e.inner_id == row.inner_id)
    {
        if !existing.is_terminal() || row.is_terminal() {
            if update_key {
                *existing_key = sort_key;
            }
            *existing = row;
        }
    } else {
        list.push((sort_key, row));
    }
}

fn live_rows(call_id: &str, card: &ToolCard) -> Vec<NestedCallRow> {
    let running = matches!(card.state, ToolState::Running);
    let data = &card.data;
    let mut keyed = Vec::new();

    for call in data.nested.iter().filter(|c| c.parent == call_id) {
        let Some(inner_id) = strip_inner_id(call_id, &call.id) else {
            continue;
        };
        let (status, error) = match &call.result {
            None if running => (NestedStatus::Running, None),
            None => (NestedStatus::Unknown, None),
            Some(r) if r.error => {
                (NestedStatus::Error, Some(display(&r.text, MAX_ERROR_BYTES)))
            }
            Some(_) => (NestedStatus::Ok, None),
        };
        let n = inner_id.parse::<usize>().unwrap_or(usize::MAX);
        upsert_keyed_row(
            &mut keyed,
            (n, 0, 0),
            NestedCallRow {
                inner_id: inner_id.to_owned(),
                scoped_key: format!("{call_id}/{inner_id}"),
                name: display(&call.tool, 128),
                args_preview: display(&call.args.to_string(), MAX_ARGS_BYTES),
                status,
                ms: None,
                error,
                cost_label: None,
                usage_uncertain: false,
                progress: (status == NestedStatus::Running)
                    .then_some(call.partial.as_deref())
                    .flatten()
                    .map(|p| display(p, MAX_PROGRESS_BYTES)),
                marks: Vec::new(),
                expanded: false,
                body_slot: None,
            },
            false,
        );
    }

    let mut decide = Vec::new();
    for details in &data.updates {
        if let Some(row_val) = details.get("decide")
            && let Some(after) = u64_field(details, "after")
                .and_then(|v| usize::try_from(v).ok())
            && let RowParse::Row(row) =
                parse_json_row(call_id, row_val, running)
        {
            let n = row
                .inner_id
                .strip_prefix("decide/")
                .and_then(|num| num.parse::<usize>().ok())
                .unwrap_or(usize::MAX);
            upsert_keyed_row(&mut decide, (after, 1, n), *row, true);
        }
    }
    keyed.extend(decide);

    for details in &data.updates {
        if let Some(row_val) = details.get("infer")
            && let RowParse::Row(mut latest) =
                parse_json_row(call_id, row_val, running)
            && let Some((_, row)) = keyed
                .iter_mut()
                .find(|(_, r)| r.inner_id == latest.inner_id)
            && (!row.is_terminal() || latest.is_terminal())
        {
            latest.progress = (latest.status == NestedStatus::Running)
                .then(|| row.progress.take())
                .flatten();
            *row = *latest;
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
        rows: Vec<NestedCallRow>,
        complete: bool,
    },
    Absent,
    Malformed,
}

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
    let mut rows: Vec<NestedCallRow> = Vec::new();
    for entry in arr.iter().take(MAX_ROWS_PER_CARD) {
        match parse_json_row(call_id, entry, false) {
            RowParse::Row(row) => {
                if let Some(existing) =
                    rows.iter_mut().find(|e| e.inner_id == row.inner_id)
                {
                    *existing = *row;
                } else {
                    rows.push(*row);
                }
            }
            RowParse::Skip => {}
            RowParse::Malformed => return StoredParse::Malformed,
        }
    }
    let complete = obj.get("complete").and_then(Value::as_bool).unwrap_or(true);
    StoredParse::Rows { rows, complete }
}

fn attach_marks_and_count_bad(
    rows: &mut [NestedCallRow],
    data: &CallData,
) -> usize {
    let mut bad = 0;
    for row in rows {
        let mut raw: Vec<&NestedMark> =
            data.marks_of(&row.scoped_key).collect();
        if raw.is_empty() && row.inner_id != row.scoped_key {
            raw = data.marks_of(&row.inner_id).collect();
        }
        let blocked = raw
            .iter()
            .any(|m| matches!(m.mark, CardMark::Blocked { .. }));
        if matches!(row.status, NestedStatus::Error) || blocked {
            bad += 1;
        }
        row.marks = raw
            .into_iter()
            .take(MAX_MARKS_PER_ROW)
            .map(format_mark)
            .collect();
    }
    bad
}

fn subject_for_rows(rows: &[NestedCallRow], ended: bool) -> String {
    let mut counts: Vec<(&str, usize)> = Vec::new();
    for row in rows {
        match counts.iter_mut().find(|(name, _)| *name == row.name) {
            Some((_, n)) => *n += 1,
            None => counts.push((&row.name, 1)),
        }
    }
    let mut parts: Vec<String> = counts
        .into_iter()
        .map(|(name, n)| match n {
            1 => name.to_owned(),
            n => format!("{name} ×{n}"),
        })
        .collect();
    if rows.is_empty() && ended {
        parts.push("no calls".into());
    }
    parts.join(", ")
}

fn human_size(bytes: usize) -> String {
    match bytes {
        0..1024 => format!("{bytes} B"),
        1024..1_048_576 => format!("{:.1} KB", bytes as f64 / 1024.0),
        _ => format!("{:.1} MB", bytes as f64 / 1_048_576.0),
    }
}

fn push_capped_lines(lines: &mut Vec<String>, text: &str) {
    for line in text.lines() {
        if lines.len() >= MAX_PRINTED_LINES {
            break;
        }
        lines.push(display(line, MAX_PRINTED_LINE_BYTES));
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
        let text = str_field(item, "text");
        let bytes = u64_field(item, "bytes").unwrap_or(0) as usize;
        match str_field(item, "kind") {
            _ if bool_field(item, "cut") => {
                push_capped_lines(&mut lines, text.unwrap_or_default());
                if lines.len() < MAX_PRINTED_LINES {
                    lines.push(format!(
                        "[the card keeps the head of {}]",
                        human_size(bytes)
                    ));
                }
            }
            Some("text") => {
                if let Some(t) = text {
                    push_capped_lines(&mut lines, t);
                }
            }
            Some("json") => {
                if let Some(v) = item.get("value") {
                    lines.push(display(&v.to_string(), MAX_PRINTED_LINE_BYTES));
                }
            }
            Some("image") => {
                let mime = str_field(item, "mime").unwrap_or("image");
                lines.push(format!("[image · {mime} · {}]", human_size(bytes)));
            }
            _ => {}
        }
    }
    lines
}

fn extract_store_summary(details: Option<&Value>) -> Option<String> {
    let writes: StoreWritesMirror =
        serde_json::from_value(details?.get("store")?.clone()).ok()?;
    let mut parts = Vec::new();
    if !writes.set.is_empty() {
        let keys: Vec<&str> = writes.set.keys().map(String::as_str).collect();
        parts.push(format!("stored {}", keys.join(", ")));
    }
    if !writes.delete.is_empty() {
        parts.push(format!("deleted {}", writes.delete.join(", ")));
    }
    (!parts.is_empty()).then(|| display(&parts.join(" · "), 256))
}

fn project_card(
    state: &RuneShellState,
    run: &RunView,
    card: &ToolCard,
) -> CodemodeCallCard {
    let run_id = run.id.0.as_ref();
    let call_id = card.call_id.as_str();
    let details = card.data.result.as_ref().and_then(|r| r.details.as_ref());

    let malformed =
        |rows, msg: String| (SourceKind::Malformed, rows, false, Some(msg));
    let (source_kind, mut rows, complete, malformed_reason) =
        match (&card.data.result, &card.state) {
            (Some(res), _) => match details.map(|d| stored_rows(call_id, d)) {
                Some(StoredParse::Rows { rows, complete }) => {
                    (SourceKind::Stored, rows, complete, None)
                }
                Some(StoredParse::Absent) | None if res.error => {
                    (SourceKind::Stored, Vec::new(), true, None)
                }
                Some(StoredParse::Absent | StoredParse::Malformed) => {
                    malformed(
                        Vec::new(),
                        "Malformed codemode call details".to_owned(),
                    )
                }
                None => malformed(
                    Vec::new(),
                    "Missing codemode call details".to_owned(),
                ),
            },
            (None, ToolState::Running) => {
                (SourceKind::Live, live_rows(call_id, card), true, None)
            }
            (None, ToolState::Failed(err)) => malformed(
                live_rows(call_id, card),
                trim_non_empty(err).map_or_else(
                    || "Codemode call failed without result".to_owned(),
                    |e| display(e, MAX_ERROR_BYTES),
                ),
            ),
            (None, ToolState::Blocked { reason, .. }) => malformed(
                live_rows(call_id, card),
                trim_non_empty(reason).map_or_else(
                    || "Codemode call was blocked".to_owned(),
                    |r| display(r, MAX_ERROR_BYTES),
                ),
            ),
            (None, ToolState::Done { .. } | ToolState::Flagged { .. }) => {
                malformed(
                    live_rows(call_id, card),
                    "Missing codemode result".to_owned(),
                )
            }
        };

    let bad_count = attach_marks_and_count_bad(&mut rows, &card.data);
    for row in &mut rows {
        row.expanded =
            is_open(state, run_id, &nested_key(call_id, &row.inner_id));
    }

    let raw_failed = card
        .data
        .result
        .as_ref()
        .and_then(|res| failure(&res.text, res.error))
        .or(malformed_reason);

    let ended =
        card.data.result.is_some() || !matches!(card.state, ToolState::Running);
    let subject = if source_kind == SourceKind::Malformed && rows.is_empty() {
        "malformed details".to_owned()
    } else {
        subject_for_rows(&rows, ended)
    };

    let n = rows.len();
    let count = (n > 0).then(|| match n {
        1 => "1 call".into(),
        n => format!("{n} calls"),
    });
    let mut receipt = Vec::new();
    let failed = match raw_failed.as_deref() {
        Some(error) => {
            receipt.extend(count);
            Some(display(
                error.lines().next().unwrap_or_default(),
                MAX_ERROR_BYTES,
            ))
        }
        None if bad_count == 0 => {
            receipt.extend(count);
            None
        }
        None => Some(format!("{bad_count} of {n} failed")),
    };
    if rows.iter().any(|r| r.usage_uncertain) {
        receipt.push("final usage unknown".into());
    }
    if source_kind == SourceKind::Malformed
        && !receipt.iter().any(|p| p == "malformed")
    {
        receipt.push("malformed".into());
    }

    let code_open = is_open(state, run_id, &code_key(call_id));
    let printed_open = is_open(state, run_id, &printed_key(call_id));
    let raw_script = str_field(&card.data.args, "code").unwrap_or_default();
    let has_script = !raw_script.is_empty();
    let all_printed = extract_printed_lines(details);
    let has_printed = !all_printed.is_empty();

    CodemodeCallCard {
        call_id: card.call_id.clone(),
        owner: OWNER.to_owned(),
        source_kind,
        subject,
        receipt,
        failed,
        elapsed_label: details.and_then(|d| u64_field(d, "wall_ms")).map(wall),
        rows,
        complete,
        calls_open: is_open(state, run_id, &calls_key(call_id)),
        code_open,
        printed_open,
        script_text: (code_open && has_script)
            .then(|| display_multiline_capped(raw_script, MAX_SCRIPT_BYTES)),
        printed_lines: if printed_open {
            all_printed
        } else {
            Vec::new()
        },
        store_summary: extract_store_summary(details),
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
            let run = active_run(workspace)?;
            let cards: Vec<CodemodeCallCard> =
                unique_tool_cards(run, MAX_CARDS, |c| c.tool == TOOL_NAME)
                    .into_iter()
                    .map(|card| project_card(state, run, card))
                    .collect();
            (!cards.is_empty()).then(|| Self {
                view: View {
                    run: run.id.0.to_string(),
                    cards,
                },
                run_id: run.id.clone(),
            })
        })
    }
}

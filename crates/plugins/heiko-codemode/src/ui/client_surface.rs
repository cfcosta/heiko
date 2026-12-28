//! Plugin-owned `ClientSurface` (`codemode_card`) for `heiko-codemode`
//! (ADR 0089).

use heiko_agent::tool::RunId;
use heiko_ui_plugin::{
    CallData,
    CardMark,
    NestedMark,
    client_surface::{
        ClientActionHost,
        ClientSurface,
        ClientSurfaceHost,
        ClientSurfaceOutput,
        MAX_LABEL_BYTES,
        MAX_LINE_BYTES,
        SurfaceRun,
        ToolCard,
        ToolState,
        display_capped as display,
        display_multiline_capped,
        trim_non_empty,
        unique_tool_cards,
    },
};
use serde::{Deserialize, Deserializer, Serialize, de::DeserializeOwned};
use serde_json::Value;

use super::model::{calls_key, code_key, printed_key, script, wall};
use crate::{
    CallStatus,
    PLUGIN as OWNER,
    description::NAME as TOOL_NAME,
    live::{DecideUpdate, InferUpdate},
    printed::size as human_size,
    store::Writes,
};

const UI_NAMESPACE: &str = "heiko-codemode-card";

const MAX_CARDS: usize = 64;
const MAX_ROWS_PER_CARD: usize = 256;
const MAX_ARGS_BYTES: usize = MAX_LINE_BYTES;
const MAX_ERROR_BYTES: usize = MAX_LINE_BYTES;
const MAX_SCRIPT_BYTES: usize = 8192;
const MAX_PRINTED_LINES: usize = 128;
const MAX_MARKS_PER_ROW: usize = 8;

/// Plugin-owned `codemode_card` client surface (ADR 0089).
pub struct CodemodeCardSurface;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
enum SourceKind {
    Live,
    Stored,
    Malformed,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
enum NestedStatus {
    Running,
    Ok,
    Error,
    Unknown,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
struct NestedCallRow {
    inner_id: String,
    scoped_key: String,
    name: String,
    args_preview: String,
    status: NestedStatus,
    #[serde(skip_serializing_if = "Option::is_none")]
    ms: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    error: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    cost_label: Option<String>,
    usage_uncertain: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    progress: Option<String>,
    marks: Vec<String>,
    expanded: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    body_slot: Option<String>,
}

impl NestedCallRow {
    fn is_terminal(&self) -> bool {
        matches!(self.status, NestedStatus::Ok | NestedStatus::Error)
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
struct CodemodeCallCard {
    call_id: String,
    owner: String,
    source_kind: SourceKind,
    subject: String,
    receipt: Vec<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    failed: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    elapsed_label: Option<String>,
    rows: Vec<NestedCallRow>,
    complete: bool,
    calls_open: bool,
    code_open: bool,
    printed_open: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    script_text: Option<String>,
    printed_lines: Vec<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    store_summary: Option<String>,
    has_script: bool,
    has_printed: bool,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
struct View {
    run: String,
    cards: Vec<CodemodeCallCard>,
}

#[allow(
    clippy::enum_variant_names,
    reason = "variant names mirror the snake_case Luau dispatch kind tags"
)]
#[derive(Debug, Clone, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
enum CodemodeDispatchEvent {
    CodemodeToggleCalls { call_id: String },
    CodemodeToggleScript { call_id: String },
    CodemodeTogglePrinted { call_id: String },
    CodemodeToggleNested { call_id: String, inner_id: String },
}

fn nested_key(call_id: &str, inner_id: &str) -> String {
    format!("codemode-nested-{call_id}/{inner_id}")
}

fn scoped_key(run_id: &str, key: &str) -> String {
    format!("{run_id}\u{1f}{key}")
}

fn is_open(host: &dyn ClientSurfaceHost, run_id: &str, key: &str) -> bool {
    host.local_ui_bool(UI_NAMESPACE, &scoped_key(run_id, key))
}

fn toggle_codemode(host: &mut dyn ClientActionHost, run_id: &str, key: &str) {
    let scoped = scoped_key(run_id, key);
    let next = !host.local_ui_bool(UI_NAMESPACE, &scoped);
    host.local_ui_set_raw(UI_NAMESPACE, &scoped, Value::Bool(next));
}

fn failure(text: &str, failed: bool) -> Option<String> {
    super::model::failure(text, failed).filter(|err| !err.is_empty())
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

fn lossy_opt<'de, D, T>(deserializer: D) -> Result<Option<T>, D::Error>
where
    D: Deserializer<'de>,
    T: DeserializeOwned,
{
    let value = Value::deserialize(deserializer)?;
    Ok(serde_json::from_value(value).ok())
}

fn some_value<'de, D>(deserializer: D) -> Result<Option<Value>, D::Error>
where
    D: Deserializer<'de>,
{
    Value::deserialize(deserializer).map(Some)
}

#[derive(Deserialize)]
struct RawNestedRow {
    id: String,
    name: String,
    status: String,
    #[serde(default, deserialize_with = "lossy_opt")]
    args: Option<String>,
    #[serde(default, deserialize_with = "lossy_opt")]
    ms: Option<u64>,
    #[serde(default, deserialize_with = "lossy_opt")]
    error: Option<String>,
    #[serde(default, deserialize_with = "lossy_opt")]
    cost: Option<f64>,
    #[serde(default, deserialize_with = "lossy_opt")]
    usage_uncertain: Option<bool>,
}

#[derive(Default)]
enum RawCalls {
    #[default]
    Absent,
    List(Vec<Value>),
    Malformed,
}

fn deserialize_raw_calls<'de, D>(deserializer: D) -> Result<RawCalls, D::Error>
where
    D: Deserializer<'de>,
{
    let value = Value::deserialize(deserializer)?;
    Ok(match serde_json::from_value::<Vec<Value>>(value) {
        Ok(list) => RawCalls::List(list),
        Err(_) => RawCalls::Malformed,
    })
}

#[derive(Deserialize)]
struct StoredDetails {
    #[serde(default, deserialize_with = "deserialize_raw_calls")]
    calls: RawCalls,
    #[serde(default, deserialize_with = "lossy_opt")]
    complete: Option<bool>,
}

#[derive(Default, Deserialize)]
struct PrintedItem {
    #[serde(default, deserialize_with = "lossy_opt")]
    kind: Option<String>,
    #[serde(default, deserialize_with = "lossy_opt")]
    text: Option<String>,
    #[serde(default, deserialize_with = "lossy_opt")]
    bytes: Option<u64>,
    #[serde(default, deserialize_with = "lossy_opt")]
    cut: Option<bool>,
    #[serde(default, deserialize_with = "some_value")]
    value: Option<Value>,
    #[serde(default, deserialize_with = "lossy_opt")]
    mime: Option<String>,
}

#[derive(Default, Deserialize)]
struct CodemodeDetails {
    #[serde(default, deserialize_with = "lossy_opt")]
    wall_ms: Option<u64>,
    #[serde(default, deserialize_with = "lossy_opt")]
    output: Option<Vec<PrintedItem>>,
    #[serde(default, deserialize_with = "lossy_opt")]
    store: Option<Writes>,
}

enum RowParse {
    Row(Box<NestedCallRow>),
    Skip,
    Malformed,
}

fn parse_json_row(call_id: &str, row: &Value, card_running: bool) -> RowParse {
    let Ok(raw) = serde_json::from_value::<RawNestedRow>(row.clone()) else {
        return RowParse::Malformed;
    };
    let status = match CallStatus::parse(&raw.status) {
        Some(CallStatus::Running) if card_running => NestedStatus::Running,
        Some(CallStatus::Running | CallStatus::Cancelled) => {
            NestedStatus::Unknown
        }
        Some(CallStatus::Ok) => NestedStatus::Ok,
        Some(CallStatus::Error) => NestedStatus::Error,
        None => return RowParse::Malformed,
    };
    let Some(inner_id) = strip_inner_id(call_id, &raw.id) else {
        return RowParse::Skip;
    };
    let cost_label = raw
        .cost
        .filter(|v| v.is_finite() && *v >= 0.0)
        .map(|v| format!("${v:.4}"));
    RowParse::Row(Box::new(NestedCallRow {
        scoped_key: format!("{call_id}/{inner_id}"),
        inner_id: inner_id.to_owned(),
        name: display(&raw.name, 128),
        args_preview: display(
            raw.args.as_deref().unwrap_or_default(),
            MAX_ARGS_BYTES,
        ),
        ms: (status != NestedStatus::Running)
            .then_some(raw.ms)
            .flatten(),
        status,
        error: raw
            .error
            .as_deref()
            .filter(|err| !err.is_empty())
            .map(|err| display(err, MAX_ERROR_BYTES)),
        cost_label,
        usage_uncertain: raw.usage_uncertain.unwrap_or(false),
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
                    .map(|p| display(p, MAX_LABEL_BYTES)),
                marks: Vec::new(),
                expanded: false,
                body_slot: None,
            },
            false,
        );
    }

    let mut decide = Vec::new();
    for update in data.updates.iter().filter_map(DecideUpdate::from_details) {
        if let RowParse::Row(row) =
            parse_json_row(call_id, &update.row, running)
        {
            let n = row
                .inner_id
                .strip_prefix("decide/")
                .and_then(|num| num.parse::<usize>().ok())
                .unwrap_or(usize::MAX);
            upsert_keyed_row(&mut decide, (update.after, 1, n), *row, true);
        }
    }
    keyed.extend(decide);

    for update in data.updates.iter().filter_map(InferUpdate::from_details) {
        if let RowParse::Row(mut latest) =
            parse_json_row(call_id, &update.row, running)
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
    let Ok(parsed) = serde_json::from_value::<StoredDetails>(details.clone())
    else {
        return StoredParse::Malformed;
    };
    let arr = match parsed.calls {
        RawCalls::Absent => return StoredParse::Absent,
        RawCalls::Malformed => return StoredParse::Malformed,
        RawCalls::List(arr) => arr,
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
    let complete = parsed.complete.unwrap_or(true);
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

fn push_capped_lines(lines: &mut Vec<String>, text: &str) {
    for line in text.lines() {
        if lines.len() >= MAX_PRINTED_LINES {
            break;
        }
        lines.push(display(line, MAX_LINE_BYTES));
    }
}

fn extract_printed_lines(details: &CodemodeDetails) -> Vec<String> {
    let Some(output) = details.output.as_deref() else {
        return Vec::new();
    };
    let mut lines = Vec::new();
    for item in output {
        if lines.len() >= MAX_PRINTED_LINES {
            break;
        }
        let text = item.text.as_deref();
        let bytes = item.bytes.unwrap_or(0) as usize;
        match item.kind.as_deref() {
            _ if item.cut.unwrap_or(false) => {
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
                if let Some(v) = item.value.as_ref() {
                    lines.push(display(&v.to_string(), MAX_LINE_BYTES));
                }
            }
            Some("image") => {
                let mime = item.mime.as_deref().unwrap_or("image");
                lines.push(format!("[image · {mime} · {}]", human_size(bytes)));
            }
            _ => {}
        }
    }
    lines
}

fn extract_store_summary(writes: Option<&Writes>) -> Option<String> {
    let writes = writes?;
    let mut parts = Vec::new();
    let (mut stored, mut deleted) = (Vec::new(), Vec::new());
    for (key, change) in &writes.changes {
        if change.is_some() {
            stored.push(key.as_str())
        } else {
            deleted.push(key.as_str())
        }
    }
    if !stored.is_empty() {
        parts.push(format!("stored {}", stored.join(", ")));
    }
    if !deleted.is_empty() {
        parts.push(format!("deleted {}", deleted.join(", ")));
    }
    (!parts.is_empty()).then(|| display(&parts.join(" · "), MAX_LABEL_BYTES))
}

fn project_card(
    host: &dyn ClientSurfaceHost,
    run: &SurfaceRun,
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
            is_open(host, run_id, &nested_key(call_id, &row.inner_id));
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

    let code_open = is_open(host, run_id, &code_key(call_id));
    let printed_open = is_open(host, run_id, &printed_key(call_id));
    let raw_script = script(&card.data);
    let has_script = !raw_script.is_empty();
    let parsed_details: CodemodeDetails = details
        .and_then(|d| serde_json::from_value(d.clone()).ok())
        .unwrap_or_default();
    let all_printed = extract_printed_lines(&parsed_details);
    let has_printed = !all_printed.is_empty();

    CodemodeCallCard {
        call_id: card.call_id.clone(),
        owner: OWNER.to_owned(),
        source_kind,
        subject,
        receipt,
        failed,
        elapsed_label: parsed_details.wall_ms.map(wall),
        rows,
        complete,
        calls_open: is_open(host, run_id, &calls_key(call_id)),
        code_open,
        printed_open,
        script_text: (code_open && has_script)
            .then(|| display_multiline_capped(raw_script, MAX_SCRIPT_BYTES)),
        printed_lines: if printed_open {
            all_printed
        } else {
            Vec::new()
        },
        store_summary: extract_store_summary(parsed_details.store.as_ref()),
        has_script,
        has_printed,
    }
}

fn capture_view(host: &dyn ClientSurfaceHost) -> Option<(RunId, View)> {
    let run = host.active_run()?;
    let cards: Vec<CodemodeCallCard> =
        unique_tool_cards(&run, MAX_CARDS, |c| c.tool == TOOL_NAME)
            .into_iter()
            .map(|card| project_card(host, &run, card))
            .collect();
    (!cards.is_empty()).then(|| {
        let view = View {
            run: run.id.0.to_string(),
            cards,
        };
        (run.id, view)
    })
}

impl ClientSurface for CodemodeCardSurface {
    fn key(&self) -> &'static str {
        "codemode_card"
    }

    fn capture(
        &self,
        host: &dyn ClientSurfaceHost,
    ) -> Option<ClientSurfaceOutput> {
        let (_, view) = capture_view(host)?;
        Some(ClientSurfaceOutput::view_only(
            serde_json::to_value(view).ok()?,
        ))
    }

    fn dispatch(
        &self,
        kind: &str,
        payload: &Value,
        host: &mut dyn ClientActionHost,
    ) -> bool {
        if !matches!(
            kind,
            "codemode_toggle_calls"
                | "codemode_toggle_script"
                | "codemode_toggle_printed"
                | "codemode_toggle_nested"
        ) {
            return false;
        }
        let Ok(event) =
            serde_json::from_value::<CodemodeDispatchEvent>(payload.clone())
        else {
            return false;
        };

        match event {
            CodemodeDispatchEvent::CodemodeToggleCalls { ref call_id }
            | CodemodeDispatchEvent::CodemodeToggleScript { ref call_id }
            | CodemodeDispatchEvent::CodemodeTogglePrinted { ref call_id } => {
                if !call_id.is_empty()
                    && let Some((run_id, view)) = capture_view(host)
                    && let Some(card) =
                        view.cards.iter().find(|c| c.call_id == *call_id)
                {
                    let (allowed, key) = match &event {
                        CodemodeDispatchEvent::CodemodeToggleCalls {
                            ..
                        } => (true, calls_key(call_id)),
                        CodemodeDispatchEvent::CodemodeToggleScript {
                            ..
                        } => (card.has_script, code_key(call_id)),
                        CodemodeDispatchEvent::CodemodeTogglePrinted {
                            ..
                        } => (card.has_printed, printed_key(call_id)),
                        CodemodeDispatchEvent::CodemodeToggleNested {
                            ..
                        } => {
                            unreachable!()
                        }
                    };
                    if allowed {
                        toggle_codemode(host, run_id.0.as_ref(), &key);
                    }
                }
            }
            CodemodeDispatchEvent::CodemodeToggleNested {
                call_id,
                inner_id,
            } => {
                if !call_id.is_empty()
                    && !inner_id.is_empty()
                    && let Some((run_id, view)) = capture_view(host)
                    && view.cards.iter().any(|c| {
                        c.call_id == call_id
                            && c.calls_open
                            && c.rows.iter().any(|r| r.inner_id == inner_id)
                    })
                {
                    toggle_codemode(
                        host,
                        run_id.0.as_ref(),
                        &nested_key(&call_id, &inner_id),
                    );
                }
            }
        }

        true
    }
}

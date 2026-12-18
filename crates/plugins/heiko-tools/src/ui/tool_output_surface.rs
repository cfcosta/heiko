//! Plugin-owned `tool_output` client surface for `heiko-tools` (ADR 0089).
//!
//! Projects bounded output/search cards, pagination state, and native
//! mark/receipt slot descriptors into `window.state.tool_output`.

use std::collections::BTreeSet;

use heiko_agent::tool::RunId;
use heiko_ui_data::theme::ToolKind;
use heiko_ui_plugin::{
    CallData,
    Later,
    client_surface::{
        ClientActionHost,
        ClientSurface,
        ClientSurfaceHost,
        ClientSurfaceOutput,
        MAX_LABEL_BYTES,
        MountedNativeSlot,
        NativeSlot,
        SurfaceRoute,
        SurfaceRun,
        SurfaceToolCard,
        SurfaceToolState,
        bool_field,
        display_capped as capped,
        first_line_or,
        paginate,
        str_field,
        u64_field,
        unique_tool_cards,
    },
    step::{Body, Match as StepMatch, Name as StepName, Receipt, Step},
    tree::Tone as TreeTone,
    wire_dto::tools::{
        DirListingFallback,
        Needles,
        ReadView,
        artifact_range,
        format_bytes,
        found,
        grep_lines,
        output_lines as fallback_output_lines,
    },
};
use serde::{Deserialize, Serialize};
use serde_json::Value;

const OWNER: &str = "heiko-tools";
const UI_NAMESPACE: &str = "heiko-tool-output";
const PAGE_PREFIX: &str = "page:";

const MAX_CARDS: usize = 128;
const PAGE_SIZE: usize = 64;
const MAX_LINE_BYTES: usize = 512;
const MAX_SPANS_PER_MATCH: usize = 32;
const MAX_RECEIPT_PARTS: usize = 8;
const MAX_FOOT_ITEMS: usize = 8;

const TOOL_NAMES: &[&str] = &[
    "exec_command",
    "write_stdin",
    "read",
    "ls",
    "find",
    "grep",
    "artifact_read",
];

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
enum CardFamily {
    Command,
    Read,
    Listing,
    Find,
    Grep,
    ArtifactRead,
    #[default]
    Unavailable,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
enum ReceiptTone {
    #[default]
    Neutral,
    Good,
    Warn,
    Bad,
    Info,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
struct ReceiptPart {
    text: String,
    tone: ReceiptTone,
}

impl ReceiptPart {
    fn toned(text: impl Into<String>, tone: ReceiptTone) -> Self {
        Self {
            text: text.into(),
            tone,
        }
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize)]
struct OutputLine {
    #[serde(skip_serializing_if = "Option::is_none")]
    number: Option<u32>,
    text: String,
    bad: bool,
    quiet: bool,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
struct SearchMatch {
    path: String,
    number: usize,
    text: String,
    matched: bool,
    spans: Vec<(usize, usize)>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize)]
struct ToolOutputCard {
    call_id: String,
    tool: String,
    subject: String,
    owner: String,
    family: CardFamily,
    mark: String,
    going: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    process_id: Option<u64>,
    receipt: Vec<ReceiptPart>,
    #[serde(skip_serializing_if = "Option::is_none")]
    failed: Option<String>,
    lines: Vec<OutputLine>,
    matches: Vec<SearchMatch>,
    names: Vec<String>,
    foot: Vec<String>,
    clipped: bool,
    total_lines: usize,
    page: usize,
    expanded: bool,
    copy_allowed: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    unavailable_reason: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    mark_slot: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    receipt_slot: Option<String>,
}

impl ToolOutputCard {
    fn page_count(&self) -> usize {
        self.total_lines.div_ceil(PAGE_SIZE).max(1)
    }

    fn has_body(&self) -> bool {
        !self.lines.is_empty()
            || !self.matches.is_empty()
            || !self.names.is_empty()
            || !self.foot.is_empty()
            || self.total_lines > 0
            || self.unavailable_reason.is_some()
            || self.family == CardFamily::Unavailable
    }

    fn receipt_text(&self) -> String {
        self.receipt
            .iter()
            .map(|p| p.text.as_str())
            .collect::<Vec<_>>()
            .join(" · ")
    }

    fn paginate_field<T: Clone>(
        &mut self,
        items: &[T],
        requested_page: usize,
    ) -> Vec<T> {
        self.total_lines = items.len();
        self.clipped = self.total_lines > PAGE_SIZE;
        let (paged, page, _) = paginate(items, PAGE_SIZE, requested_page);
        self.page = page;
        paged
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
struct View {
    run: String,
    page_size: usize,
    supported_tools: Vec<String>,
    cards: Vec<ToolOutputCard>,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
enum ToolOutputAction {
    ToolOutputToggleExpand { call_id: String },
    ToolOutputSetPage { call_id: String, page: usize },
}

/// Plugin-owned `tool_output` client surface.
pub struct ToolOutputSurface;

impl ClientSurface for ToolOutputSurface {
    fn key(&self) -> &'static str {
        "tool_output"
    }

    fn capture(
        &self,
        host: &dyn ClientSurfaceHost,
    ) -> Option<ClientSurfaceOutput> {
        let (_, view, slots) = capture_view(host)?;
        let value = serde_json::to_value(view).ok()?;
        Some(ClientSurfaceOutput::with_slots(value, slots))
    }

    fn dispatch(
        &self,
        kind: &str,
        payload: &Value,
        host: &mut dyn ClientActionHost,
    ) -> bool {
        match kind {
            "tool_output_toggle_expand" | "tool_output_set_page" => {}
            _ => return false,
        }
        let Ok(action) =
            serde_json::from_value::<ToolOutputAction>(payload.clone())
        else {
            return false;
        };

        match action {
            ToolOutputAction::ToolOutputToggleExpand { call_id } => {
                if !call_id.is_empty()
                    && let Some((run_id, view, _)) = capture_view(host)
                    && view
                        .cards
                        .iter()
                        .any(|c| c.call_id == call_id && c.has_body())
                {
                    host.toggle_card(&run_id, &call_id);
                }
            }
            ToolOutputAction::ToolOutputSetPage { call_id, page } => {
                if !call_id.is_empty()
                    && let Some((run_id, view, _)) = capture_view(host)
                    && view.cards.iter().any(|c| {
                        c.call_id == call_id
                            && c.expanded
                            && c.page_count() > 1
                            && page < c.page_count()
                    })
                {
                    host.local_ui_set_raw(
                        UI_NAMESPACE,
                        &format!("{PAGE_PREFIX}{}\u{1f}{call_id}", run_id.0),
                        Value::from(page as u64),
                    );
                }
            }
        }

        true
    }
}

fn capture_view(
    host: &dyn ClientSurfaceHost,
) -> Option<(RunId, View, Vec<MountedNativeSlot>)> {
    let SurfaceRoute::Run(run_id) = host.route() else {
        return None;
    };
    let run = host.run(&run_id)?;
    let mut slots = Vec::new();
    let cards = unique_tool_cards(&run, MAX_CARDS, |card| {
        card.dropped.is_none() && TOOL_NAMES.contains(&card.tool.as_str())
    })
    .into_iter()
    .map(|card| project_card(host, &run, card, &mut slots))
    .collect();

    let view = View {
        run: run.id.0.to_string(),
        page_size: PAGE_SIZE,
        supported_tools: TOOL_NAMES
            .iter()
            .map(|&name| name.to_owned())
            .collect(),
        cards,
    };
    Some((run.id, view, slots))
}

fn family_for_tool(tool: &str) -> CardFamily {
    match tool {
        "exec_command" | "write_stdin" => CardFamily::Command,
        "read" => CardFamily::Read,
        "ls" => CardFamily::Listing,
        "find" => CardFamily::Find,
        "grep" => CardFamily::Grep,
        "artifact_read" => CardFamily::ArtifactRead,
        _ => CardFamily::Unavailable,
    }
}

fn receipt_parts_from_step(receipt: &[Receipt]) -> Vec<ReceiptPart> {
    receipt
        .iter()
        .take(MAX_RECEIPT_PARTS)
        .map(|part| match part {
            Receipt::Stamp { text, tone } => ReceiptPart::toned(
                capped(text, MAX_LABEL_BYTES),
                match tone {
                    TreeTone::Good => ReceiptTone::Good,
                    TreeTone::Warn => ReceiptTone::Warn,
                    TreeTone::Bad => ReceiptTone::Bad,
                    TreeTone::Info => ReceiptTone::Info,
                    TreeTone::Neutral => ReceiptTone::Neutral,
                },
            ),
            other => ReceiptPart::toned(
                capped(&other.text(), MAX_LABEL_BYTES),
                ReceiptTone::Neutral,
            ),
        })
        .collect()
}

fn term_of(details: Option<&Value>) -> Option<&Value> {
    details.and_then(|d| d.get("term"))
}

fn process_id_of(data: &CallData) -> Option<u64> {
    term_of(data.result.as_ref().and_then(|r| r.details.as_ref()))
        .and_then(|t| u64_field(t, "process"))
        .or_else(|| {
            term_of(data.later.as_ref().and_then(Later::ended))
                .and_then(|t| u64_field(t, "process"))
        })
        .or_else(|| u64_field(&data.args, "process_id"))
}

fn validate_term_object(term: &Value) -> Result<(), &'static str> {
    let Some(obj) = term.as_object() else {
        return Err("Command terminal details are malformed");
    };
    if let Some(status) = obj.get("status") {
        let Some(s) = status.as_str() else {
            return Err("Command terminal status is malformed");
        };
        if !matches!(s, "running" | "exited") {
            return Err("Command terminal status is unknown");
        }
    }
    let bad = |k: &str, ok: fn(&Value) -> bool| {
        obj.get(k).is_some_and(|v| !v.is_null() && !ok(v))
    };
    if bad("exitCode", Value::is_i64) {
        return Err("Command exit code is malformed");
    }
    if bad("process", Value::is_u64) {
        return Err("Command process id is malformed");
    }
    if bad("elapsedMs", Value::is_u64) {
        return Err("Command elapsed duration is malformed");
    }
    Ok(())
}

fn malformed_details_reason(card: &SurfaceToolCard) -> Option<&'static str> {
    let data = &card.data;
    if let Some(later_details) = data.later.as_ref().and_then(Later::ended)
        && matches!(card.tool.as_str(), "exec_command" | "write_stdin")
    {
        match later_details.get("term") {
            Some(term) => {
                if let Err(reason) = validate_term_object(term) {
                    return Some(reason);
                }
            }
            None => return Some("Background command end details are missing"),
        }
    }

    let result = data.result.as_ref()?;
    if result.error {
        return None;
    }

    match card.tool.as_str() {
        "exec_command" | "write_stdin" => {
            let details = result.details.as_ref()?;
            if !details.is_object() {
                return Some("Command details are malformed");
            }
            details
                .get("term")
                .and_then(|t| validate_term_object(t).err())
        }
        "ls" => match result.details.as_ref() {
            None => Some("Directory listing details are missing"),
            Some(d) if DirListingFallback::parse(d).is_none() => {
                Some("Directory listing details are malformed")
            }
            Some(_) => None,
        },
        "read" => {
            let Some(obj) = result.details.as_ref()?.as_object() else {
                return Some("File read details are malformed");
            };
            if ["offset", "total_lines", "returned_lines"].iter().any(|k| {
                obj.get(*k)
                    .is_some_and(|v| !v.is_null() && v.as_u64().is_none())
            }) {
                return Some("File read line metadata is malformed");
            }
            obj.get("kind")
                .is_some_and(|k| k.as_str() != Some("text"))
                .then_some("Unsupported file read payload kind")
        }
        "find" => result
            .details
            .as_ref()
            .is_some_and(|d| !d.is_object())
            .then_some("Find result details are malformed"),
        "grep" => {
            let trimmed = result.text.trim();
            (!trimmed.is_empty()
                && trimmed != "No matches found"
                && grep_lines(data).unwrap_or_default().is_empty())
            .then_some("Search match output is malformed")
        }
        "artifact_read" => artifact_range(data)
            .is_none()
            .then_some("Artifact range details are malformed"),
        _ => None,
    }
}

fn sanitize_spans(
    text: &str,
    raw_spans: &[(usize, usize)],
) -> Vec<(usize, usize)> {
    raw_spans
        .iter()
        .copied()
        .filter(|&(s, e)| {
            s >= 1
                && s <= e
                && e <= text.len()
                && text.is_char_boundary(s - 1)
                && text.is_char_boundary(e)
        })
        .take(MAX_SPANS_PER_MATCH)
        .collect()
}

fn project_card(
    host: &dyn ClientSurfaceHost,
    run: &SurfaceRun,
    card: &SurfaceToolCard,
    slots: &mut Vec<MountedNativeSlot>,
) -> ToolOutputCard {
    let expanded = host.is_card_expanded(&run.id, &card.call_id);
    let requested_page = host
        .local_ui_raw(
            UI_NAMESPACE,
            &format!("{PAGE_PREFIX}{}\u{1f}{}", run.id.0, card.call_id),
        )
        .and_then(|v| v.as_u64())
        .map_or(0, |n| n as usize);
    let process_id = process_id_of(&card.data);
    let mark_slot = Some(format!("native/tool-output-mark/{}", card.call_id));
    let receipt_slot_name =
        format!("native/tool-output-receipt/{}", card.call_id);

    if let Some(reason) = malformed_details_reason(card) {
        let out = ToolOutputCard {
            call_id: card.call_id.clone(),
            tool: card.tool.clone(),
            subject: capped(
                fallback_subject(&card.tool, &card.data.args)
                    .as_deref()
                    .unwrap_or(card.summary.as_str()),
                MAX_LABEL_BYTES,
            ),
            owner: OWNER.to_owned(),
            family: CardFamily::Unavailable,
            mark: "failing".to_owned(),
            process_id,
            receipt: vec![ReceiptPart::toned("unavailable", ReceiptTone::Bad)],
            failed: Some(reason.to_owned()),
            expanded,
            unavailable_reason: Some(reason.to_owned()),
            mark_slot,
            receipt_slot: Some(receipt_slot_name),
            ..ToolOutputCard::default()
        };
        register_slots(&out, None, slots);
        return out;
    }

    let (step, step_kind) = match host.step_contribution(&run.id, &card.call_id)
    {
        Some(step) => {
            let kind = step.kind;
            (step, kind)
        }
        None => (
            fallback_step(&card.tool, &card.data, card.cut.is_some()),
            None,
        ),
    };

    let mut receipt = receipt_parts_from_step(&step.receipt);
    if receipt.is_empty() {
        let (fb, tone) = match &card.state {
            SurfaceToolState::Done { summary } => (
                summary
                    .as_deref()
                    .map(|s| capped(s, MAX_LABEL_BYTES))
                    .unwrap_or_default(),
                ReceiptTone::Neutral,
            ),
            SurfaceToolState::Failed(err) => {
                (first_line_or(err, MAX_LABEL_BYTES), ReceiptTone::Bad)
            }
            SurfaceToolState::Blocked { reason, .. } => {
                (first_line_or(reason, MAX_LABEL_BYTES), ReceiptTone::Bad)
            }
            SurfaceToolState::Running | SurfaceToolState::Flagged { .. } => {
                (String::new(), ReceiptTone::Neutral)
            }
        };
        if !fb.is_empty() {
            receipt.push(ReceiptPart::toned(fb, tone));
        }
    }

    let failed = step.failed.clone().or_else(|| match &card.state {
        SurfaceToolState::Failed(e) => Some(first_line_or(e, MAX_LABEL_BYTES)),
        SurfaceToolState::Blocked { reason, .. } => {
            Some(first_line_or(reason, MAX_LABEL_BYTES))
        }
        _ => card.data.result.as_ref().filter(|r| r.error).map(|r| {
            capped(r.text.lines().next().unwrap_or("failed"), MAX_LABEL_BYTES)
        }),
    });

    let mark = if failed.is_some() {
        "failing"
    } else if step.going || matches!(card.state, SurfaceToolState::Running) {
        "working"
    } else {
        "none"
    }
    .to_owned();

    let has_receipt = !receipt.is_empty();
    let mut out = ToolOutputCard {
        call_id: card.call_id.clone(),
        tool: card.tool.clone(),
        subject: capped(
            step.subject.as_deref().unwrap_or(card.summary.as_str()),
            MAX_LABEL_BYTES,
        ),
        owner: OWNER.to_owned(),
        family: family_for_tool(&card.tool),
        mark,
        going: step.going,
        process_id,
        receipt,
        failed,
        expanded,
        mark_slot,
        ..ToolOutputCard::default()
    };

    match step.body {
        Some(Body::Output {
            lines: raw_lines,
            bad,
            quiet,
            foot: raw_foot,
            copy,
        }) => {
            let bad_all = bad.is_none() && out.failed.is_some();
            let bad_set: BTreeSet<usize> =
                bad.unwrap_or_default().into_iter().collect();
            let quiet_set: BTreeSet<usize> = quiet.into_iter().collect();
            let all: Vec<OutputLine> = raw_lines
                .into_iter()
                .enumerate()
                .map(|(idx, line)| OutputLine {
                    text: capped(&line, MAX_LINE_BYTES),
                    bad: bad_all || bad_set.contains(&idx),
                    quiet: quiet_set.contains(&idx),
                    ..OutputLine::default()
                })
                .collect();
            out.lines = out.paginate_field(&all, requested_page);
            out.foot = raw_foot
                .into_iter()
                .take(MAX_FOOT_ITEMS)
                .map(|f| capped(&f, MAX_LABEL_BYTES))
                .collect();
            out.copy_allowed = copy;
        }
        Some(Body::Code {
            text: code_text,
            first_line,
            ..
        }) => {
            let start = first_line.unwrap_or(1);
            let all: Vec<OutputLine> = code_text
                .lines()
                .enumerate()
                .map(|(idx, line)| OutputLine {
                    number: Some(start.saturating_add(idx as u32)),
                    text: capped(line, MAX_LINE_BYTES),
                    ..OutputLine::default()
                })
                .collect();
            out.lines = out.paginate_field(&all, requested_page);
            out.copy_allowed = true;
        }
        Some(Body::Matches { lines: raw_matches }) => {
            let all: Vec<SearchMatch> = raw_matches
                .into_iter()
                .map(|m| {
                    let text = capped(&m.text, MAX_LINE_BYTES);
                    let raw: Vec<(usize, usize)> = m
                        .spans
                        .into_iter()
                        .map(|(s, e)| (s as usize, e as usize))
                        .collect();
                    SearchMatch {
                        path: capped(&m.path, MAX_LABEL_BYTES),
                        number: m.number,
                        spans: sanitize_spans(&text, &raw),
                        text,
                        matched: m.matched,
                    }
                })
                .collect();
            out.matches = out.paginate_field(&all, requested_page);
        }
        Some(Body::Names {
            names: raw_names, ..
        }) => {
            let all: Vec<String> = raw_names
                .into_iter()
                .map(|n| capped(&n.text, MAX_LABEL_BYTES))
                .collect();
            out.names = out.paginate_field(&all, requested_page);
        }
        Some(Body::Tree { node, .. }) => {
            let mut extracted = Vec::new();
            if let Some((root, _, _)) = node.plan_parts()
                && let Ok(root_json) = serde_json::to_value(root)
            {
                collect_plan_lines_json(&root_json, false, &mut extracted);
            }
            let all: Vec<OutputLine> = extracted
                .into_iter()
                .map(|(text, bad)| OutputLine {
                    text: capped(&text, MAX_LINE_BYTES),
                    bad,
                    ..OutputLine::default()
                })
                .collect();
            out.lines = out.paginate_field(&all, requested_page);
        }
        _ => {}
    }

    if has_receipt || out.has_body() {
        out.receipt_slot = Some(receipt_slot_name);
    }
    register_slots(&out, step_kind, slots);
    out
}

fn register_slots(
    card: &ToolOutputCard,
    kind: Option<ToolKind>,
    slots: &mut Vec<MountedNativeSlot>,
) {
    if let Some(slot) = &card.mark_slot {
        slots.push(MountedNativeSlot::keyed(
            slot.clone(),
            NativeSlot::Mark {
                call_id: card.call_id.clone(),
                tool: card.tool.clone(),
                mark_text: card.mark.clone(),
                kind,
            },
        ));
    }
    if let Some(slot) = &card.receipt_slot {
        slots.push(MountedNativeSlot::keyed(
            slot.clone(),
            NativeSlot::Receipt {
                call_id: card.call_id.clone(),
                text: card.receipt_text(),
                has_body: card.has_body(),
                expanded: card.expanded,
            },
        ));
    }
}

fn collect_plan_lines_json(
    node: &Value,
    bad: bool,
    out: &mut Vec<(String, bool)>,
) {
    let Some(piece) = str_field(node, "piece") else {
        return;
    };
    match piece {
        "styled" => {
            let is_bad = bad
                || node.get("style").and_then(|s| str_field(s, "tone"))
                    == Some("bad");
            if let Some(content) = node.get("content") {
                collect_plan_lines_json(content, is_bad, out);
            }
        }
        "text" => {
            if let Some(text) = str_field(node, "text") {
                out.extend(text.lines().map(|l| (l.to_owned(), bad)));
            }
        }
        "prose" => {
            if let Some(markdown) = str_field(node, "markdown") {
                out.extend(markdown.lines().map(|l| (l.to_owned(), bad)));
            }
        }
        "code" => {
            if let Some(text) = str_field(node, "text") {
                out.extend(text.lines().map(|l| (l.to_owned(), false)));
            }
        }
        "stack" | "row" => {
            if let Some(children) =
                node.get("children").and_then(Value::as_array)
            {
                for child in children {
                    collect_plan_lines_json(child, bad, out);
                }
            }
        }
        _ => {}
    }
}

// ---------------------------------------------------------------------------
// Provider-compatible fallback parsing (used when `ToolsUi` step is absent)
// ---------------------------------------------------------------------------

fn fallback_subject(tool: &str, args: &Value) -> Option<String> {
    match tool {
        "exec_command" => str_field(args, "cmd").map(str::to_owned),
        "write_stdin" => {
            let p = args.get("process_id").and_then(Value::as_i64)?;
            Some(match str_field(args, "chars").filter(|c| !c.is_empty()) {
                Some(chars) => format!("#{p} ← {}", chars.escape_debug()),
                None => format!("#{p}"),
            })
        }
        "grep" | "find" => {
            match (str_field(args, "pattern"), str_field(args, "path")) {
                (Some(pat), Some(path)) => Some(format!("\"{pat}\" {path}")),
                (Some(pat), None) => Some(format!("\"{pat}\"")),
                (None, path) => path.map(str::to_owned),
            }
        }
        "artifact_read" => str_field(args, "id").map(str::to_owned),
        _ => str_field(args, "path").map(str::to_owned),
    }
}

fn took(ms: u64) -> String {
    match ms / 1000 {
        0..10 => format!("{:.1} s", ms as f64 / 1000.0),
        s @ 10..60 => format!("{s} s"),
        s => format!("{} m {:02} s", s / 60, s % 60),
    }
}

fn fallback_command_step(tool: &str, data: &CallData, cut: bool) -> Step {
    let base = Step {
        subject: fallback_subject(tool, &data.args),
        ..Step::default()
    };

    if let Some(term) = term_of(data.later.as_ref().and_then(Later::ended))
        && str_field(term, "status") == Some("exited")
        && let Some(code) = term.get("exitCode").and_then(Value::as_i64)
    {
        let failed = (code != 0).then(|| format!("exit {code}"));
        let tone = if failed.is_some() {
            TreeTone::Bad
        } else {
            TreeTone::Good
        };
        let mut receipt = vec![Receipt::stamp(format!("exit {code}"), tone)];
        if let Some(ms) = u64_field(term, "elapsedMs") {
            receipt.push(Receipt::measure(took(ms)));
        }
        return Step {
            receipt,
            failed,
            ..base
        };
    }

    let term = term_of(data.result.as_ref().and_then(|r| r.details.as_ref()));
    let status = term.and_then(|t| str_field(t, "status"));
    let mut lines = fallback_output_lines(data);

    if data.result.is_none() || status == Some("running") {
        let mut receipt = Vec::new();
        if tool == "write_stdin" {
            if let Some(res) = data.result.as_ref() {
                let out = res
                    .text
                    .split_once("\n\n[process")
                    .map_or(res.text.as_str(), |(o, _)| o);
                let n = match out {
                    "(no new output)" | "(no output)" => 0,
                    o => o.lines().count(),
                };
                receipt.push(Receipt::count(n, "new line"));
            }
        } else if status == Some("running")
            && let Some(pid) = term.and_then(|t| u64_field(t, "process"))
        {
            receipt.push(Receipt::measure(format!("process {pid}")));
        }
        return Step {
            receipt,
            body: (!lines.is_empty()).then(|| Body::output(lines)),
            going: tool == "exec_command"
                && data.result.is_some()
                && data.later.is_none()
                && (bool_field(&data.args, "notify")
                    || status == Some("running")),
            ..base
        };
    }

    while lines.last().is_some_and(|l| {
        l.trim().is_empty()
            || l.starts_with("Command exited with code ")
            || (l.starts_with("[process ") && l.contains(" exited "))
    }) {
        lines.pop();
    }

    let code = term
        .and_then(|t| t.get("exitCode"))
        .and_then(Value::as_i64)
        .or_else(|| {
            data.result.as_ref()?.text.lines().rev().find_map(|l| {
                l.strip_prefix("Command exited with code ")?
                    .trim()
                    .parse()
                    .ok()
            })
        });
    let failed = code.filter(|c| *c != 0).map(|c| format!("exit {c}"));
    let receipt = match &failed {
        Some(f) => vec![Receipt::stamp(f.clone(), TreeTone::Bad)],
        None => vec![Receipt::count(lines.len(), "line")],
    };
    let mut foot = Vec::new();
    if let Some(c) = code {
        foot.push(format!("exit {c}"));
    }
    if let Some(ms) = term.and_then(|t| u64_field(t, "elapsedMs")) {
        foot.push(format!("{:.1} s", ms as f64 / 1000.0));
    }

    Step {
        receipt,
        body: (!lines.is_empty()).then(|| Body::Output {
            lines,
            bad: None,
            quiet: Vec::new(),
            foot,
            copy: !cut,
        }),
        failed,
        ..base
    }
}

fn fallback_step(tool: &str, data: &CallData, cut: bool) -> Step {
    let base = Step {
        subject: fallback_subject(tool, &data.args),
        ..Step::default()
    };
    match tool {
        "exec_command" | "write_stdin" => {
            fallback_command_step(tool, data, cut)
        }
        "read" => ReadView::of(data).map_or(base.clone(), |v| Step {
            receipt: vec![Receipt::measure(v.label())],
            body: (!v.lines.is_empty()).then(|| Body::Code {
                lang: None,
                text: v.lines.join("\n"),
                first_line: Some(v.first as u32),
            }),
            ..base
        }),
        "ls" => {
            let Some(listing) = data
                .result
                .as_ref()
                .filter(|r| !r.error)
                .and_then(|r| r.details.as_ref())
                .and_then(DirListingFallback::parse)
            else {
                return base;
            };
            let names: Vec<StepName> = listing
                .entries
                .iter()
                .map(|e| {
                    StepName::plain(if e.kind == "dir" {
                        format!("{}/", e.name)
                    } else {
                        e.name.clone()
                    })
                })
                .collect();
            Step {
                receipt: vec![Receipt::measure(listing.summary())],
                body: (!names.is_empty()).then(|| Body::Names {
                    names,
                    noun: "entry".into(),
                }),
                ..base
            }
        }
        "find" => found(data).map_or(base.clone(), |paths| Step {
            receipt: vec![if paths.is_empty() {
                Receipt::measure("no files")
            } else {
                Receipt::count(paths.len(), "file")
            }],
            body: (!paths.is_empty()).then(|| Body::Names {
                names: paths.into_iter().map(StepName::plain).collect(),
                noun: "file".into(),
            }),
            ..base
        }),
        "grep" => {
            let Some(lines) = grep_lines(data) else {
                return base;
            };
            let needles = Needles::of(&data.args);
            let matched = lines.iter().filter(|l| l.matched).count();
            let receipt = if matched == 0 {
                vec![Receipt::measure("no matches")]
            } else {
                let mut files: Vec<&str> =
                    lines.iter().map(|l| l.path.as_str()).collect();
                files.sort_unstable();
                files.dedup();
                vec![
                    Receipt::count(matched, "match"),
                    Receipt::count(files.len(), "file"),
                ]
            };
            Step {
                receipt,
                body: (!lines.is_empty()).then(|| Body::Matches {
                    lines: lines
                        .into_iter()
                        .map(|l| {
                            let text = l.text.replace('\t', "    ");
                            let spans = needles
                                .as_ref()
                                .filter(|_| l.matched)
                                .map(|n| n.spans(&text))
                                .unwrap_or_default();
                            StepMatch {
                                path: l.path,
                                number: l.number,
                                text,
                                matched: l.matched,
                                spans,
                            }
                        })
                        .collect(),
                }),
                ..base
            }
        }
        "artifact_read" => {
            artifact_range(data).map_or(base.clone(), |(_, s, e)| Step {
                receipt: vec![Receipt::measure(format_bytes(
                    e.saturating_sub(s),
                ))],
                ..base
            })
        }
        _ => base,
    }
}

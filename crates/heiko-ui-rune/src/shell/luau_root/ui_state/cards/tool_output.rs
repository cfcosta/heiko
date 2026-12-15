#![allow(dead_code, unused_imports)]
pub(crate) mod types {
    // Bounded read model and actions for `heiko-tools` output and search rows (#375).
    //
    // Covers `exec_command`, `write_stdin`, `read`, `ls`, `find`, `grep`, and
    // `artifact_read` cards with bounded pagination, Unicode-safe search match
    // highlight spans, explicit `Unavailable` fallback for malformed details, and
    // strictly read-only UI actions (zero command-execution actions).

    use heiko_ui_client::common::bind_revision;
    use serde::{Deserialize, Serialize};

    /// Plugin owner name for all `heiko-tools` output cards.
    pub const OWNER: &str = "heiko-tools";

    /// Maximum number of tool output cards projected per run snapshot.
    pub const MAX_CARDS: usize = 128;

    /// Maximum number of lines, search matches, or directory/find names materialized
    /// per page in a single card.
    pub const PAGE_SIZE: usize = 64;

    /// Maximum UTF-8 byte length of a single projected output/match line.
    pub const MAX_LINE_BYTES: usize = 512;

    /// Maximum number of highlight spans attached to a single search match.
    pub const MAX_SPANS_PER_MATCH: usize = 32;

    /// Maximum number of receipt parts projected per card.
    pub const MAX_RECEIPT_PARTS: usize = 8;

    /// Maximum number of footer items projected per card.
    pub const MAX_FOOT_ITEMS: usize = 8;

    /// Tools handled by the `tool_output` slice.
    pub const TOOL_NAMES: &[&str] = &[
        "exec_command",
        "write_stdin",
        "read",
        "ls",
        "find",
        "grep",
        "artifact_read",
    ];

    /// Returns true when `tool` belongs to the `tool_output` slice.
    pub fn is_supported_tool(tool: &str) -> bool {
        TOOL_NAMES.contains(&tool)
    }

    heiko_ui_client::define_slot_prefix!(
        /// Reserved native slot name for a card's status mark (`mark-{call_id}`).
        mark_slot(call_id) = "native/tool-output-mark/"
    );

    heiko_ui_client::define_slot_prefix!(
        /// Reserved native slot name for a card's receipt (`receipt-{call_id}`).
        receipt_slot(call_id) = "native/tool-output-receipt/"
    );

    heiko_ui_client::define_str_enum! {
        pub enum CardFamily {
            Command => "command",
            Read => "read",
            Listing => "listing",
            Find => "find",
            Grep => "grep",
            ArtifactRead => "artifact_read",
            Unavailable => "unavailable",
        }
    }

    heiko_ui_client::define_str_enum! {
        #[derive(Default)]
        pub enum ReceiptTone {
            #[default]
            Neutral => "neutral",
            Good => "good",
            Warn => "warn",
            Bad => "bad",
            Info => "info",
        }
    }

    #[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
    #[serde(deny_unknown_fields)]
    pub struct ReceiptPart {
        pub text: String,
        #[serde(default)]
        pub tone: ReceiptTone,
    }

    impl ReceiptPart {
        pub fn neutral(text: impl Into<String>) -> Self {
            Self {
                text: text.into(),
                tone: ReceiptTone::Neutral,
            }
        }

        pub fn toned(text: impl Into<String>, tone: ReceiptTone) -> Self {
            Self {
                text: text.into(),
                tone,
            }
        }
    }

    #[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
    #[serde(deny_unknown_fields)]
    pub struct OutputLine {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        pub number: Option<u32>,
        pub text: String,
        #[serde(default)]
        pub bad: bool,
        #[serde(default)]
        pub quiet: bool,
    }

    #[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
    #[serde(deny_unknown_fields)]
    pub struct SearchMatch {
        pub path: String,
        pub number: usize,
        pub text: String,
        #[serde(default)]
        pub matched: bool,
        /// 1-based inclusive UTF-8 byte spans `(start, end)` within `text`.
        #[serde(default)]
        pub spans: Vec<(usize, usize)>,
    }

    #[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
    #[serde(deny_unknown_fields)]
    pub struct ToolOutputCard {
        pub call_id: String,
        pub tool: String,
        pub subject: String,
        pub owner: String,
        pub family: CardFamily,
        pub mark: String,
        #[serde(default)]
        pub going: bool,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        pub process_id: Option<u64>,
        #[serde(default)]
        pub receipt: Vec<ReceiptPart>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        pub failed: Option<String>,
        #[serde(default)]
        pub lines: Vec<OutputLine>,
        #[serde(default)]
        pub matches: Vec<SearchMatch>,
        #[serde(default)]
        pub names: Vec<String>,
        #[serde(default)]
        pub foot: Vec<String>,
        #[serde(default)]
        pub clipped: bool,
        #[serde(default)]
        pub total_lines: usize,
        #[serde(default)]
        pub page: usize,
        #[serde(default)]
        pub expanded: bool,
        #[serde(default)]
        pub copy_allowed: bool,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        pub unavailable_reason: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        pub mark_slot: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        pub receipt_slot: Option<String>,
    }

    impl ToolOutputCard {
        /// Total number of pages available for this card (always at least 1).
        pub fn page_count(&self) -> usize {
            if self.total_lines == 0 {
                1
            } else {
                self.total_lines.div_ceil(PAGE_SIZE)
            }
        }

        /// Returns true when the card carries an expandable body, footer, or
        /// unavailable diagnostic.
        pub fn has_body(&self) -> bool {
            !self.lines.is_empty()
                || !self.matches.is_empty()
                || !self.names.is_empty()
                || !self.foot.is_empty()
                || self.total_lines > 0
                || self.unavailable_reason.is_some()
                || self.family == CardFamily::Unavailable
        }

        /// Joins all receipt parts with ` · ` to match spine receipt formatting.
        pub fn receipt_text(&self) -> String {
            self.receipt
                .iter()
                .map(|part| part.text.as_str())
                .collect::<Vec<_>>()
                .join(" · ")
        }
    }

    #[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
    #[serde(deny_unknown_fields)]
    pub struct View {
        pub run: String,
        pub revision: String,
        pub cards: Vec<ToolOutputCard>,
    }
}
// Bounded host projection, pagination state, and native mark/receipt slots for
// `heiko-tools` output and search rows (#375).
//
// Keeps provider-side parsing (`heiko-tools` `points::CARD` when registered,
// with an exact provider-compatible fallback when running in isolated unit
// tests), enforces [`PAGE_SIZE`] bounds on all materialized lines/matches/names,
// maps malformed details to [`CardFamily::Unavailable`], and preserves
// `mark-{call_id}` / `receipt-{call_id}` native slots for
// `screen_background_commands.luau` parity.
use std::{
    collections::{BTreeMap, BTreeSet},
    panic::{AssertUnwindSafe, catch_unwind},
};

use heiko_agent::tool::RunId;
use heiko_ui_client::binding::MountId;
use heiko_ui_data::theme::ToolKind;
use heiko_ui_kit_rune::theme::Theme;
use heiko_ui_plugin::{
    CallData,
    Later,
    points::{self, AtCard},
    step::{Body, Receipt, Step},
    tree::{Node, Tone as TreeTone},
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
use heiko_ui_state::{
    route::Route,
    view::{Item, RunView, ToolCard, ToolState},
};
use rune::El;
use serde_json::Value;
pub(crate) use types::*;

use crate::{
    RuneShellState,
    plugins::contributions_by,
    shell::luau_root::{
        ContentFrame,
        canonical_digest as digest,
        display_capped as capped,
        native_slots::transcript_tools::{draw_mark_slot, draw_receipt_slot},
        plugin_helpers::{local_ui_get_raw, local_ui_set_raw},
    },
};

const UI_NAMESPACE: &str = "heiko-tool-output";
const PAGE_PREFIX: &str = "page:";
const MAX_LABEL_BYTES: usize = 256;

#[derive(PartialEq)]
enum OutputSlot {
    Mark {
        call_id: String,
        tool: String,
        mark_text: String,
        kind: Option<ToolKind>,
    },
    Receipt {
        call_id: String,
        text: String,
        has_body: bool,
        expanded: bool,
    },
}

#[derive(Default)]
pub(crate) struct Mounts {
    slot_ids: crate::shell::luau_root::slot_mounts::SlotIds,
}

impl Mounts {
    pub(crate) fn clear(&mut self) {
        self.slot_ids.clear();
    }

    pub(crate) fn sync_slots(&mut self, output: Option<&ToolOutput>) {
        match output {
            Some(output) => {
                self.slot_ids.sync(output.slots.keys().map(String::as_str))
            }
            None => self.slot_ids.clear(),
        }
    }

    pub(crate) fn slot_mounts(
        &self,
    ) -> impl Iterator<Item = (String, MountId)> + '_ {
        self.slot_ids.iter()
    }

    fn slot_for_mount(&self, mount: MountId) -> Option<&str> {
        self.slot_ids.slot_for_mount(mount)
    }
}

#[derive(PartialEq)]
pub(crate) struct ToolOutput {
    pub(crate) run_id: RunId,
    pub(crate) view: View,
    slots: BTreeMap<String, OutputSlot>,
}

fn page_key(run_id: &str, call_id: &str) -> String {
    format!("{PAGE_PREFIX}{run_id}\u{1f}{call_id}")
}

fn read_page(state: &RuneShellState, run_id: &str, call_id: &str) -> usize {
    local_ui_get_raw(state, UI_NAMESPACE, &page_key(run_id, call_id))
        .and_then(Value::as_u64)
        .map(|n| n as usize)
        .unwrap_or(0)
}

fn write_page(
    state: &mut RuneShellState,
    run_id: &str,
    call_id: &str,
    page: usize,
) {
    local_ui_set_raw(
        state,
        UI_NAMESPACE,
        page_key(run_id, call_id),
        Value::from(page as u64),
    );
}

impl ToolOutput {
    pub(crate) fn capture(state: &RuneShellState) -> Option<Self> {
        let (run, project) = state.with_workspace(|workspace| {
            let Route::Run(run_id) = workspace.route() else {
                return None;
            };
            let run = workspace
                .synced
                .runs
                .iter()
                .find(|r| r.id == *run_id)?
                .clone();
            Some((run, workspace.active_project_id()))
        })?;

        let mut cards = Vec::new();
        let mut slots = BTreeMap::new();
        let mut seen_calls = BTreeSet::new();

        for item in &run.items {
            if cards.len() >= MAX_CARDS {
                break;
            }
            let Item::Tool(card) = item else {
                continue;
            };
            if card.dropped.is_some() || !is_supported_tool(&card.tool) {
                continue;
            }
            if !seen_calls.insert(card.call_id.clone()) {
                continue;
            }
            let projected = project_card(state, &run, card, &mut slots);
            cards.push(projected);
        }

        let run_str = run.id.0.to_string();
        let revision =
            digest((project.as_ref().map(|id| id.as_str()), &run_str, &cards));
        Some(Self {
            run_id: run.id.clone(),
            view: View {
                run: run_str,
                revision,
                cards,
            },
            slots,
        })
    }

    pub(crate) fn draw_mount(
        &self,
        _frame: &ContentFrame<'_>,
        mounts: &Mounts,
        mount: MountId,
    ) -> Option<El> {
        let slot_name = mounts.slot_for_mount(mount)?;
        let slot = self.slots.get(slot_name)?;
        let t = Theme::heiko();

        match slot {
            OutputSlot::Mark {
                call_id,
                tool,
                mark_text,
                kind,
            } => Some(draw_mark_slot(call_id, tool, mark_text, *kind, &t)),
            OutputSlot::Receipt {
                call_id,
                text: receipt_text,
                has_body,
                expanded,
            } => Some(draw_receipt_slot(
                call_id,
                receipt_text,
                *has_body,
                *expanded,
                &t,
            )),
        }
    }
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

fn safe_tools_step(state: &RuneShellState, at: &AtCard) -> Option<Step> {
    let found = catch_unwind(AssertUnwindSafe(|| {
        contributions_by(state, points::CARD, at)
    }))
    .unwrap_or_default();
    found
        .into_iter()
        .find_map(|(owner, step)| (owner == OWNER).then_some(step))
}

fn tone_from_tree(tone: TreeTone) -> ReceiptTone {
    match tone {
        TreeTone::Good => ReceiptTone::Good,
        TreeTone::Warn => ReceiptTone::Warn,
        TreeTone::Bad => ReceiptTone::Bad,
        TreeTone::Info => ReceiptTone::Info,
        TreeTone::Neutral => ReceiptTone::Neutral,
    }
}

fn receipt_parts_from_step(receipt: &[Receipt]) -> Vec<ReceiptPart> {
    receipt
        .iter()
        .take(MAX_RECEIPT_PARTS)
        .map(|part| match part {
            Receipt::Stamp { text, tone } => ReceiptPart {
                text: capped(text, MAX_LABEL_BYTES),
                tone: tone_from_tree(*tone),
            },
            other => ReceiptPart {
                text: capped(&other.text(), MAX_LABEL_BYTES),
                tone: ReceiptTone::Neutral,
            },
        })
        .collect()
}

fn process_id_of(data: &CallData) -> Option<u64> {
    data.result
        .as_ref()
        .and_then(|res| res.details.as_ref())
        .and_then(|details| details.get("term"))
        .and_then(|term| term.get("process"))
        .and_then(Value::as_u64)
        .or_else(|| {
            data.later
                .as_ref()
                .and_then(Later::ended)
                .and_then(|details| details.get("term"))
                .and_then(|term| term.get("process"))
                .and_then(Value::as_u64)
        })
        .or_else(|| data.args.get("process_id").and_then(Value::as_u64))
}

fn validate_term_object(term: &Value) -> Result<(), &'static str> {
    let Some(obj) = term.as_object() else {
        return Err("Command terminal details are malformed");
    };
    if let Some(status) = obj.get("status") {
        let Some(status_str) = status.as_str() else {
            return Err("Command terminal status is malformed");
        };
        if !matches!(status_str, "running" | "exited") {
            return Err("Command terminal status is unknown");
        }
    }
    if let Some(code) = obj.get("exitCode")
        && !code.is_null()
        && code.as_i64().is_none()
    {
        return Err("Command exit code is malformed");
    }
    if let Some(proc_id) = obj.get("process")
        && !proc_id.is_null()
        && proc_id.as_u64().is_none()
    {
        return Err("Command process id is malformed");
    }
    if let Some(elapsed) = obj.get("elapsedMs")
        && !elapsed.is_null()
        && elapsed.as_u64().is_none()
    {
        return Err("Command elapsed duration is malformed");
    }
    Ok(())
}

/// Detects malformed tool payloads that must map to [`CardFamily::Unavailable`]
/// rather than silently pretending to be an empty successful result.
fn malformed_details_reason(card: &ToolCard) -> Option<&'static str> {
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
            if let Some(details) = result.details.as_ref() {
                if !details.is_object() {
                    return Some("Command details are malformed");
                }
                if let Some(term) = details.get("term")
                    && let Err(reason) = validate_term_object(term)
                {
                    return Some(reason);
                }
            }
            None
        }
        "ls" => {
            let Some(details) = result.details.as_ref() else {
                return Some("Directory listing details are missing");
            };
            if DirListingFallback::parse(details).is_none() {
                return Some("Directory listing details are malformed");
            }
            None
        }
        "read" => {
            if let Some(details) = result.details.as_ref() {
                let Some(obj) = details.as_object() else {
                    return Some("File read details are malformed");
                };
                for key in ["offset", "total_lines", "returned_lines"] {
                    if let Some(val) = obj.get(key)
                        && !val.is_null()
                        && val.as_u64().is_none()
                    {
                        return Some("File read line metadata is malformed");
                    }
                }
                if let Some(kind) = obj.get("kind")
                    && kind.as_str() != Some("text")
                {
                    return Some("Unsupported file read payload kind");
                }
            }
            None
        }
        "find" => {
            if let Some(details) = result.details.as_ref()
                && !details.is_object()
            {
                return Some("Find result details are malformed");
            }
            None
        }
        "grep" => {
            let trimmed = result.text.trim();
            if !trimmed.is_empty() && trimmed != "No matches found" {
                let parsed = grep_lines(data).unwrap_or_default();
                if parsed.is_empty() {
                    return Some("Search match output is malformed");
                }
            }
            None
        }
        "artifact_read" => {
            if artifact_range(data).is_none() {
                return Some("Artifact range details are malformed");
            }
            None
        }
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
        .filter(|&(start, end)| {
            start >= 1
                && start <= end
                && end <= text.len()
                && text.is_char_boundary(start - 1)
                && text.is_char_boundary(end)
        })
        .take(MAX_SPANS_PER_MATCH)
        .collect()
}

fn paginate_slice<T: Clone>(
    items: &[T],
    requested_page: usize,
) -> (Vec<T>, usize, usize, bool) {
    let total = items.len();
    let page_count = if total == 0 {
        1
    } else {
        total.div_ceil(PAGE_SIZE)
    };
    let page = requested_page.min(page_count.saturating_sub(1));
    let start = page.saturating_mul(PAGE_SIZE);
    let end = start.saturating_add(PAGE_SIZE).min(total);
    let slice = if start < total {
        items[start..end].to_vec()
    } else {
        Vec::new()
    };
    (slice, total, page, total > PAGE_SIZE)
}

fn project_card(
    state: &RuneShellState,
    run: &RunView,
    card: &ToolCard,
    slots: &mut BTreeMap<String, OutputSlot>,
) -> ToolOutputCard {
    let expanded = state
        .expanded_cards
        .contains(&(run.id.0.to_string(), card.call_id.clone()));
    let requested_page = read_page(state, run.id.0.as_ref(), &card.call_id);
    let process_id = process_id_of(&card.data);

    if let Some(reason) = malformed_details_reason(card) {
        let subject = capped(
            fallback_subject(&card.tool, &card.data.args)
                .as_deref()
                .unwrap_or(card.summary.as_str()),
            MAX_LABEL_BYTES,
        );
        let receipt = vec![ReceiptPart::toned("unavailable", ReceiptTone::Bad)];
        let mark = "failing".to_owned();
        let out = ToolOutputCard {
            call_id: card.call_id.clone(),
            tool: card.tool.clone(),
            subject,
            owner: OWNER.to_owned(),
            family: CardFamily::Unavailable,
            mark: mark.clone(),
            going: false,
            process_id,
            receipt,
            failed: Some(reason.to_owned()),
            lines: Vec::new(),
            matches: Vec::new(),
            names: Vec::new(),
            foot: Vec::new(),
            clipped: false,
            total_lines: 0,
            page: 0,
            expanded,
            copy_allowed: false,
            unavailable_reason: Some(reason.to_owned()),
            mark_slot: Some(mark_slot(&card.call_id)),
            receipt_slot: Some(receipt_slot(&card.call_id)),
        };
        register_slots(&out, None, slots);
        return out;
    }

    let at = AtCard {
        run: run.info(),
        call_id: card.call_id.clone(),
        tool: card.tool.clone(),
        keys: card.anchors.iter().map(|(_, k)| k.clone()).collect(),
        data: card.data.clone(),
        summary: card.summary.clone(),
        cut: card.cut.as_deref().cloned(),
    };

    let (step, step_kind) = match safe_tools_step(state, &at) {
        Some(step) => {
            let kind = step.kind;
            (step, kind)
        }
        None => {
            let step =
                fallback_step(&card.tool, &card.data, card.cut.is_some());
            (step, None)
        }
    };

    let subject = capped(
        step.subject.as_deref().unwrap_or(card.summary.as_str()),
        MAX_LABEL_BYTES,
    );
    let mut receipt = receipt_parts_from_step(&step.receipt);
    if receipt.is_empty() {
        let fallback_text = match &card.state {
            ToolState::Done { summary } => summary.clone().unwrap_or_default(),
            ToolState::Failed(err) => {
                err.lines().next().unwrap_or(err.as_str()).to_owned()
            }
            ToolState::Blocked { reason, .. } => {
                reason.lines().next().unwrap_or(reason.as_str()).to_owned()
            }
            ToolState::Running | ToolState::Flagged { .. } => String::new(),
        };
        if !fallback_text.is_empty() {
            let tone = match &card.state {
                ToolState::Failed(_) | ToolState::Blocked { .. } => {
                    ReceiptTone::Bad
                }
                _ => ReceiptTone::Neutral,
            };
            receipt.push(ReceiptPart::toned(
                capped(&fallback_text, MAX_LABEL_BYTES),
                tone,
            ));
        }
    }

    let failed = step.failed.clone().or_else(|| match &card.state {
        ToolState::Failed(err) => {
            Some(capped(err.lines().next().unwrap_or(err), MAX_LABEL_BYTES))
        }
        ToolState::Blocked { reason, .. } => Some(capped(
            reason.lines().next().unwrap_or(reason),
            MAX_LABEL_BYTES,
        )),
        _ => card
            .data
            .result
            .as_ref()
            .filter(|res| res.error)
            .map(|res| {
                capped(
                    res.text.lines().next().unwrap_or("failed"),
                    MAX_LABEL_BYTES,
                )
            }),
    });

    let going = step.going;
    let mark = if failed.is_some() {
        "failing"
    } else if going || matches!(card.state, ToolState::Running) {
        "working"
    } else {
        "none"
    }
    .to_owned();

    let family = family_for_tool(&card.tool);
    let mut lines = Vec::new();
    let mut matches = Vec::new();
    let mut names = Vec::new();
    let mut foot = Vec::new();
    let mut copy_allowed = false;
    let mut total_lines = 0usize;
    let mut page = 0usize;
    let mut clipped = false;

    match step.body {
        Some(Body::Output {
            lines: raw_lines,
            bad,
            quiet,
            foot: raw_foot,
            copy,
        }) => {
            let bad_all = bad.is_none() && failed.is_some();
            let bad_set: BTreeSet<usize> =
                bad.unwrap_or_default().into_iter().collect();
            let quiet_set: BTreeSet<usize> = quiet.into_iter().collect();
            let all_lines: Vec<OutputLine> = raw_lines
                .into_iter()
                .enumerate()
                .map(|(idx, line)| OutputLine {
                    number: None,
                    text: capped(&line, MAX_LINE_BYTES),
                    bad: bad_all || bad_set.contains(&idx),
                    quiet: quiet_set.contains(&idx),
                })
                .collect();
            let (paged, total, pg, is_clipped) =
                paginate_slice(&all_lines, requested_page);
            lines = paged;
            total_lines = total;
            page = pg;
            clipped = is_clipped;
            foot = raw_foot
                .into_iter()
                .take(MAX_FOOT_ITEMS)
                .map(|f| capped(&f, MAX_LABEL_BYTES))
                .collect();
            copy_allowed = copy;
        }
        Some(Body::Code {
            text: code_text,
            first_line,
            ..
        }) => {
            let start_num = first_line.unwrap_or(1);
            let all_lines: Vec<OutputLine> = code_text
                .lines()
                .enumerate()
                .map(|(idx, line)| OutputLine {
                    number: Some(start_num.saturating_add(idx as u32)),
                    text: capped(line, MAX_LINE_BYTES),
                    bad: false,
                    quiet: false,
                })
                .collect();
            let (paged, total, pg, is_clipped) =
                paginate_slice(&all_lines, requested_page);
            lines = paged;
            total_lines = total;
            page = pg;
            clipped = is_clipped;
            copy_allowed = true;
        }
        Some(Body::Matches { lines: raw_matches }) => {
            let all_matches: Vec<SearchMatch> = raw_matches
                .into_iter()
                .map(|m| {
                    let clean_text = capped(&m.text, MAX_LINE_BYTES);
                    let raw_spans: Vec<(usize, usize)> = m
                        .spans
                        .into_iter()
                        .map(|(s, e)| (s as usize, e as usize))
                        .collect();
                    let spans = sanitize_spans(&clean_text, &raw_spans);
                    SearchMatch {
                        path: capped(&m.path, MAX_LABEL_BYTES),
                        number: m.number,
                        text: clean_text,
                        matched: m.matched,
                        spans,
                    }
                })
                .collect();
            let (paged, total, pg, is_clipped) =
                paginate_slice(&all_matches, requested_page);
            matches = paged;
            total_lines = total;
            page = pg;
            clipped = is_clipped;
        }
        Some(Body::Names {
            names: raw_names, ..
        }) => {
            let all_names: Vec<String> = raw_names
                .into_iter()
                .map(|n| capped(&n.text, MAX_LABEL_BYTES))
                .collect();
            let (paged, total, pg, is_clipped) =
                paginate_slice(&all_names, requested_page);
            names = paged;
            total_lines = total;
            page = pg;
            clipped = is_clipped;
        }
        Some(Body::Tree { node, .. }) => {
            let mut extracted = Vec::new();
            collect_tree_lines(&node, &mut extracted);
            let all_lines: Vec<OutputLine> = extracted
                .into_iter()
                .map(|(text, bad)| OutputLine {
                    number: None,
                    text: capped(&text, MAX_LINE_BYTES),
                    bad,
                    quiet: false,
                })
                .collect();
            let (paged, total, pg, is_clipped) =
                paginate_slice(&all_lines, requested_page);
            lines = paged;
            total_lines = total;
            page = pg;
            clipped = is_clipped;
        }
        _ => {}
    }

    let has_receipt = !receipt.is_empty();
    let mut out = ToolOutputCard {
        call_id: card.call_id.clone(),
        tool: card.tool.clone(),
        subject,
        owner: OWNER.to_owned(),
        family,
        mark,
        going,
        process_id,
        receipt,
        failed,
        lines,
        matches,
        names,
        foot,
        clipped,
        total_lines,
        page,
        expanded,
        copy_allowed,
        unavailable_reason: None,
        mark_slot: Some(mark_slot(&card.call_id)),
        receipt_slot: None,
    };
    if has_receipt || out.has_body() {
        out.receipt_slot = Some(receipt_slot(&card.call_id));
    }
    register_slots(&out, step_kind, slots);
    out
}

fn register_slots(
    card: &ToolOutputCard,
    kind: Option<ToolKind>,
    slots: &mut BTreeMap<String, OutputSlot>,
) {
    if let Some(slot_name) = &card.mark_slot {
        slots.insert(
            slot_name.clone(),
            OutputSlot::Mark {
                call_id: card.call_id.clone(),
                tool: card.tool.clone(),
                mark_text: card.mark.clone(),
                kind,
            },
        );
    }
    if let Some(slot_name) = &card.receipt_slot {
        slots.insert(
            slot_name.clone(),
            OutputSlot::Receipt {
                call_id: card.call_id.clone(),
                text: card.receipt_text(),
                has_body: card.has_body(),
                expanded: card.expanded,
            },
        );
    }
}

fn collect_tree_lines(node: &Node, out: &mut Vec<(String, bool)>) {
    match node {
        Node::Text { text } | Node::Mono { text } | Node::Rich { text } => {
            for line in text.lines() {
                out.push((line.to_owned(), false));
            }
        }
        Node::Toned { text, tone, .. } => {
            let bad = matches!(tone, TreeTone::Bad);
            for line in text.lines() {
                out.push((line.to_owned(), bad));
            }
        }
        Node::Code { text, .. } => {
            for line in text.lines() {
                out.push((line.to_owned(), false));
            }
        }
        Node::Stack { children }
        | Node::Row { children }
        | Node::Line { children }
        | Node::Card { children }
        | Node::Scroll { children, .. } => {
            for child in children {
                collect_tree_lines(child, out);
            }
        }
        _ => {}
    }
}

// ---------------------------------------------------------------------------
// Provider-compatible fallback parsing (used when `ToolsUi` plugin is not
// registered, e.g. in isolated `heiko-ui-rune` unit tests).
// ---------------------------------------------------------------------------

fn fallback_subject(tool: &str, args: &Value) -> Option<String> {
    let text = |key: &str| args.get(key).and_then(Value::as_str);
    match tool {
        "exec_command" => text("cmd").map(str::to_owned),
        "write_stdin" => {
            let process = args.get("process_id").and_then(Value::as_i64)?;
            Some(match text("chars").filter(|chars| !chars.is_empty()) {
                Some(chars) => format!("#{process} ← {}", chars.escape_debug()),
                None => format!("#{process}"),
            })
        }
        "grep" | "find" => match (text("pattern"), text("path")) {
            (Some(pattern), Some(path)) => {
                Some(format!("\"{pattern}\" {path}"))
            }
            (Some(pattern), None) => Some(format!("\"{pattern}\"")),
            (None, path) => path.map(str::to_owned),
        },
        "artifact_read" => text("id").map(str::to_owned),
        _ => text("path").map(str::to_owned),
    }
}

fn took(ms: u64) -> String {
    match ms / 1000 {
        0..10 => format!("{:.1} s", ms as f64 / 1000.0),
        secs @ 10..60 => format!("{secs} s"),
        secs => format!("{} m {:02} s", secs / 60, secs % 60),
    }
}

fn fallback_command_step(tool: &str, data: &CallData, cut: bool) -> Step {
    let base = Step {
        subject: fallback_subject(tool, &data.args),
        ..Step::default()
    };

    if let Some(term) = data
        .later
        .as_ref()
        .and_then(Later::ended)
        .and_then(|details| details.get("term"))
        && term.get("status").and_then(Value::as_str) == Some("exited")
        && let Some(code) = term.get("exitCode").and_then(Value::as_i64)
    {
        let failed = (code != 0).then(|| format!("exit {code}"));
        let tone = if failed.is_some() {
            TreeTone::Bad
        } else {
            TreeTone::Good
        };
        let mut receipt = vec![Receipt::stamp(format!("exit {code}"), tone)];
        if let Some(ms) = term.get("elapsedMs").and_then(Value::as_u64) {
            receipt.push(Receipt::measure(took(ms)));
        }
        return Step {
            receipt,
            failed,
            body: None,
            going: false,
            ..base
        };
    }

    let term = data
        .result
        .as_ref()
        .and_then(|res| res.details.as_ref())
        .and_then(|d| d.get("term"));
    let status = term.and_then(|t| t.get("status")).and_then(Value::as_str);
    let lines = fallback_output_lines(data);

    let ended = data.result.is_some() && status != Some("running");
    if !ended {
        let mut receipt = Vec::new();
        if tool == "write_stdin" {
            if let Some(res) = data.result.as_ref() {
                let output = res
                    .text
                    .split_once("\n\n[process")
                    .map_or(res.text.as_str(), |(o, _)| o);
                let count = match output {
                    "(no new output)" | "(no output)" => 0,
                    o => o.lines().count(),
                };
                receipt.push(Receipt::count(count, "new line"));
            }
        } else if status == Some("running")
            && let Some(proc_id) =
                term.and_then(|t| t.get("process")).and_then(Value::as_u64)
        {
            receipt.push(Receipt::measure(format!("process {proc_id}")));
        }
        let going = tool == "exec_command"
            && data.result.is_some()
            && data.later.is_none()
            && (data.args.get("notify").and_then(Value::as_bool) == Some(true)
                || status == Some("running"));
        return Step {
            receipt,
            body: (!lines.is_empty()).then(|| Body::output(lines)),
            failed: None,
            going,
            ..base
        };
    }

    let mut shown = lines;
    while shown.last().is_some_and(|line| {
        line.trim().is_empty()
            || line.starts_with("Command exited with code ")
            || (line.starts_with("[process ") && line.contains(" exited "))
    }) {
        shown.pop();
    }

    let code = term
        .and_then(|t| t.get("exitCode"))
        .and_then(Value::as_i64)
        .or_else(|| {
            data.result.as_ref()?.text.lines().rev().find_map(|line| {
                line.strip_prefix("Command exited with code ")?
                    .trim()
                    .parse()
                    .ok()
            })
        });
    let elapsed_ms = term
        .and_then(|t| t.get("elapsedMs"))
        .and_then(Value::as_u64);
    let failed = code.filter(|c| *c != 0).map(|c| format!("exit {c}"));

    let receipt = match &failed {
        Some(f) => vec![Receipt::stamp(f.clone(), TreeTone::Bad)],
        None => vec![Receipt::count(shown.len(), "line")],
    };
    let mut foot = Vec::new();
    if let Some(c) = code {
        foot.push(format!("exit {c}"));
    }
    if let Some(ms) = elapsed_ms {
        foot.push(format!("{:.1} s", ms as f64 / 1000.0));
    }

    let body = (!shown.is_empty()).then(|| Body::Output {
        lines: shown,
        bad: None,
        quiet: Vec::new(),
        foot,
        copy: !cut,
    });
    Step {
        receipt,
        body,
        failed,
        going: false,
        ..base
    }
}

fn fallback_read_step(data: &CallData, base: Step) -> Step {
    let Some(view) = ReadView::of(data) else {
        return base;
    };
    let receipt = Receipt::measure(view.label());
    let body = (!view.lines.is_empty()).then(|| Body::Code {
        lang: None,
        text: view.lines.join("\n"),
        first_line: Some(view.first as u32),
    });
    Step {
        receipt: vec![receipt],
        body,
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
        "read" => fallback_read_step(data, base),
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
            let names: Vec<heiko_ui_plugin::step::Name> = listing
                .entries
                .iter()
                .map(|entry| {
                    let label = if entry.kind == "dir" {
                        format!("{}/", entry.name)
                    } else {
                        entry.name.clone()
                    };
                    heiko_ui_plugin::step::Name::plain(label)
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
        "find" => {
            let Some(paths) = found(data) else {
                return base;
            };
            let receipt = if paths.is_empty() {
                Receipt::measure("no files")
            } else {
                Receipt::count(paths.len(), "file")
            };
            Step {
                receipt: vec![receipt],
                body: (!paths.is_empty()).then(|| Body::Names {
                    names: paths
                        .into_iter()
                        .map(heiko_ui_plugin::step::Name::plain)
                        .collect(),
                    noun: "file".into(),
                }),
                ..base
            }
        }
        "grep" => {
            let Some(lines) = grep_lines(data) else {
                return base;
            };
            let needles = Needles::of(&data.args);
            let matched_count = lines.iter().filter(|l| l.matched).count();
            let receipt = if matched_count == 0 {
                vec![Receipt::measure("no matches")]
            } else {
                let mut files: Vec<&str> =
                    lines.iter().map(|l| l.path.as_str()).collect();
                files.sort_unstable();
                files.dedup();
                vec![
                    Receipt::count(matched_count, "match"),
                    Receipt::count(files.len(), "file"),
                ]
            };
            let body = (!lines.is_empty()).then(|| Body::Matches {
                lines: lines
                    .into_iter()
                    .map(|line| {
                        let text = line.text.replace('\t', "    ");
                        let spans = match &needles {
                            Some(needles) if line.matched => {
                                needles.spans(&text)
                            }
                            _ => Vec::new(),
                        };
                        heiko_ui_plugin::step::Match {
                            path: line.path,
                            number: line.number,
                            text,
                            matched: line.matched,
                            spans,
                        }
                    })
                    .collect(),
            });
            Step {
                receipt,
                body,
                ..base
            }
        }
        "artifact_read" => {
            let Some((_, start, end)) = artifact_range(data) else {
                return base;
            };
            Step {
                receipt: vec![Receipt::measure(format_bytes(
                    end.saturating_sub(start),
                ))],
                ..base
            }
        }
        _ => base,
    }
}

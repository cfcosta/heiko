//! Bounded host projection, pagination state, and native mark/receipt slots for
//! `heiko-tools` output and search rows (#375).
//!
//! Keeps provider-side parsing (`heiko-tools` `points::CARD` when registered,
//! with an exact provider-compatible fallback when running in isolated unit
//! tests), enforces [`PAGE_SIZE`] bounds on all materialized lines/matches/names,
//! maps malformed details to [`CardFamily::Unavailable`], and preserves
//! `mark-{call_id}` / `receipt-{call_id}` native slots for
//! `screen_background_commands.luau` parity.

use std::{
    collections::{BTreeMap, BTreeSet},
    panic::{AssertUnwindSafe, catch_unwind},
};

use heiko_agent::tool::RunId;
use heiko_ui_client::{
    binding::MountId,
    tool_output::{
        Action,
        Binding,
        CardFamily,
        MAX_CARDS,
        MAX_FOOT_ITEMS,
        MAX_LINE_BYTES,
        MAX_RECEIPT_PARTS,
        MAX_SPANS_PER_MATCH,
        OWNER,
        OutputLine,
        PAGE_SIZE,
        ReceiptPart,
        ReceiptTone,
        SearchMatch,
        ToolOutputCard,
        View,
        is_supported_tool,
        mark_slot,
        receipt_slot,
    },
};
use heiko_ui_data::{
    format::{counted, grouped},
    theme::ToolKind,
};
use heiko_ui_kit_rune::{
    assets::{Icon, State, icon},
    pieces,
    theme::{IconSize, Theme, Type, sp, text_style},
};
use heiko_ui_plugin::{
    CallData,
    Later,
    points::{self, AtCard},
    step::{Body, Receipt, Step},
    tree::{Node, Tone as TreeTone},
};
use heiko_ui_state::{
    route::Route,
    view::{Item, RunView, ToolCard, ToolState},
};
use rune::{El, row, text};
use serde::Deserialize;
use serde_json::Value;

use super::{
    ContentFrame,
    canonical_digest as digest,
    display_capped as capped,
};
use crate::{RuneShellState, plugins::contributions_by};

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
pub(super) struct Mounts {
    slot_ids: BTreeMap<String, MountId>,
}

impl Mounts {
    pub(super) fn clear(&mut self) {
        self.slot_ids.clear();
    }

    pub(super) fn sync_slots(&mut self, output: Option<&ToolOutput>) {
        let Some(output) = output else {
            self.slot_ids.clear();
            return;
        };
        self.slot_ids
            .retain(|slot, _| output.slots.contains_key(slot));
        for slot in output.slots.keys() {
            if !self.slot_ids.contains_key(slot)
                && let Ok(id) = MountId::allocate()
            {
                self.slot_ids.insert(slot.clone(), id);
            }
        }
    }

    pub(super) fn slot_mounts(
        &self,
    ) -> impl Iterator<Item = (String, MountId)> + '_ {
        self.slot_ids.iter().map(|(slot, id)| (slot.clone(), *id))
    }

    fn slot_for_mount(&self, mount: MountId) -> Option<&str> {
        self.slot_ids
            .iter()
            .find_map(|(slot, id)| (*id == mount).then_some(slot.as_str()))
    }
}

#[derive(PartialEq)]
pub(super) struct ToolOutput {
    pub(super) run_id: RunId,
    pub(super) view: View,
    slots: BTreeMap<String, OutputSlot>,
}

fn page_key(run_id: &str, call_id: &str) -> String {
    format!("{PAGE_PREFIX}{run_id}\u{1f}{call_id}")
}

fn read_page(state: &RuneShellState, run_id: &str, call_id: &str) -> usize {
    state
        .local_plugin_ui
        .get(UI_NAMESPACE)
        .and_then(|map| map.get(&page_key(run_id, call_id)))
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
    state
        .local_plugin_ui
        .entry(UI_NAMESPACE)
        .or_default()
        .insert(page_key(run_id, call_id), Value::from(page as u64));
}

impl ToolOutput {
    pub(super) fn capture(state: &RuneShellState) -> Option<Self> {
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

    pub(super) fn admits(&self, binding: &Binding) -> bool {
        self.view.admits(binding)
    }

    pub(super) fn apply(self, state: &mut RuneShellState, binding: &Binding) {
        let Some(live) = Self::capture(state) else {
            return;
        };
        if live.run_id != self.run_id || !live.admits(binding) {
            return;
        }
        match &binding.action {
            Action::ToggleExpand { call_id } => {
                state.toggle_card(live.run_id.0.as_ref(), call_id);
            }
            Action::SetPage { call_id, page } => {
                write_page(state, live.run_id.0.as_ref(), call_id, *page);
            }
        }
    }

    pub(super) fn draw_mount(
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
            } => {
                let lead_glyph = match parse_mark_state(mark_text) {
                    Some(st) => pieces::status_icon(st, &t),
                    None => {
                        pieces::feed_icon(pieces::tool_icon(tool, *kind), &t)
                    }
                };
                Some(
                    row()
                        .key(format!("mark-{call_id}"))
                        .role("mark")
                        .label(mark_text.clone())
                        .center_y()
                        .shrink_by(0.0)
                        .child(lead_glyph),
                )
            }
            OutputSlot::Receipt {
                call_id,
                text: receipt_text,
                has_body,
                expanded,
            } => {
                let mut r = row()
                    .key(format!("receipt-{call_id}"))
                    .role("receipt")
                    .label(receipt_text.clone())
                    .center_y()
                    .gap(sp(1.5))
                    .shrink()
                    .min_w(0.0);
                if !receipt_text.is_empty() {
                    r = r.child(
                        text(receipt_text)
                            .font(text_style(Type::CAPTION))
                            .color(t.dim)
                            .shrink()
                            .min_w(0.0)
                            .truncate(),
                    );
                }
                if *has_body {
                    r = r.child(icon(
                        if *expanded { Icon::Down } else { Icon::Chevron },
                        IconSize::SMALL,
                        t.dim,
                    ));
                }
                Some(r)
            }
        }
    }
}

fn parse_mark_state(mark: &str) -> Option<State> {
    match mark {
        "working" => Some(State::Working),
        "failing" => Some(State::Failing),
        "asks" => Some(State::Asks),
        _ => None,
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
                let parsed = parse_grep_lines(data).unwrap_or_default();
                if parsed.is_empty() {
                    return Some("Search match output is malformed");
                }
            }
            None
        }
        "artifact_read" => {
            if parse_artifact_range(data).is_none() {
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

fn format_bytes(bytes: u64) -> String {
    const KB: f64 = 1024.0;
    if bytes < 1024 {
        return format!("{bytes} B");
    }
    let kb = bytes as f64 / KB;
    let mb = kb / KB;
    if (kb * 10.0).round() < 100.0 {
        format!("{kb:.1} KB")
    } else if kb.round() < KB {
        format!("{kb:.0} KB")
    } else if (mb * 10.0).round() < KB * 10.0 {
        format!("{mb:.1} MB")
    } else {
        format!("{:.1} GB", mb / KB)
    }
}

fn fallback_output_lines(data: &CallData) -> Vec<String> {
    let text = match &data.result {
        Some(result) => result.text.as_str(),
        None => data.partial.as_deref().unwrap_or_default(),
    };
    text.lines().map(str::to_owned).collect()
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
    let Some(result) = data.result.as_ref().filter(|r| !r.error) else {
        return base;
    };
    let details = result.details.as_ref();
    let count = |key: &str| {
        details
            .and_then(|d| d.get(key))
            .and_then(Value::as_u64)
            .map(|n| n as usize)
    };
    let lines: Vec<String> = result
        .text
        .lines()
        .take(count("returned_lines").unwrap_or(usize::MAX))
        .map(|line| line.replace('\t', "    "))
        .collect();
    let first = count("offset").unwrap_or(1).max(1);
    let total = count("total_lines").unwrap_or(lines.len());
    let receipt = if first == 1 && lines.len() >= total {
        Receipt::count(total, "line")
    } else {
        Receipt::measure(format!(
            "{} of {}",
            grouped(lines.len()),
            counted(total, "line")
        ))
    };
    let body = (!lines.is_empty()).then(|| Body::Code {
        lang: None,
        text: lines.join("\n"),
        first_line: Some(first as u32),
    });
    Step {
        receipt: vec![receipt],
        body,
        ..base
    }
}

#[derive(Deserialize)]
struct DirEntryFallback {
    name: String,
    kind: String,
    #[serde(default)]
    size: Option<u64>,
    #[serde(default)]
    ignored: bool,
}

#[derive(Deserialize)]
struct DirListingFallback {
    entries: Vec<DirEntryFallback>,
    truncated: bool,
}

impl DirListingFallback {
    fn parse(details: &Value) -> Option<Self> {
        let parsed: Self = serde_json::from_value(details.clone()).ok()?;
        let (mut dirs, files): (Vec<_>, Vec<_>) =
            parsed.entries.into_iter().partition(|e| e.kind == "dir");
        dirs.extend(files);
        Some(Self {
            entries: dirs,
            truncated: parsed.truncated,
        })
    }

    fn summary(&self) -> String {
        let dirs = self.entries.iter().filter(|e| e.kind == "dir").count();
        let files = self.entries.iter().filter(|e| e.kind != "dir").count();
        let bytes: u64 = self
            .entries
            .iter()
            .filter(|e| e.kind != "dir" && !e.ignored)
            .filter_map(|e| e.size)
            .sum();
        let mut parts = Vec::new();
        if dirs > 0 {
            parts.push(counted(dirs, "folder"));
        }
        if files > 0 {
            parts.push(counted(files, "file"));
            parts.push(format_bytes(bytes));
        }
        if parts.is_empty() {
            return "empty".into();
        }
        parts.join(" · ")
    }
}

struct ParsedGrepLine {
    path: String,
    number: usize,
    text: String,
    matched: bool,
}

fn parse_grep_line(line: &str) -> Option<ParsedGrepLine> {
    line.char_indices().find_map(|(at, sep)| {
        let matched = match sep {
            ':' => true,
            '-' => false,
            _ => return None,
        };
        let rest = &line[at + 1..];
        let digits = rest.chars().take_while(char::is_ascii_digit).count();
        if digits == 0 {
            return None;
        }
        let text = rest[digits..].strip_prefix(sep)?.strip_prefix(' ')?;
        Some(ParsedGrepLine {
            path: line[..at].to_owned(),
            number: rest[..digits].parse().ok()?,
            text: text.to_owned(),
            matched,
        })
    })
}

fn parse_grep_lines(data: &CallData) -> Option<Vec<ParsedGrepLine>> {
    let result = data.result.as_ref().filter(|r| !r.error)?;
    if result.text == "No matches found" {
        return Some(Vec::new());
    }
    let body = result
        .text
        .split_once("\n\n[")
        .map_or(result.text.as_str(), |(lines, _)| lines);
    Some(body.lines().filter_map(parse_grep_line).collect())
}

fn literal_needles(args: &Value) -> Option<(Vec<String>, bool)> {
    const META: &str = r"\.^$*+?()[]{}";
    let pattern = args.get("pattern")?.as_str()?;
    let flag =
        |key: &str| args.get(key).and_then(Value::as_bool).unwrap_or(false);
    let literal = flag("literal");
    let literals: Vec<String> = if literal {
        vec![pattern.to_owned()]
    } else {
        pattern.split('|').map(str::to_owned).collect()
    };
    let plain = literal || !pattern.chars().any(|c| META.contains(c));
    (plain && literals.iter().all(|l| !l.is_empty()))
        .then_some((literals, flag("ignoreCase")))
}

fn needle_spans(
    text: &str,
    literals: &[String],
    ignore_case: bool,
) -> Vec<(u32, u32)> {
    let bytes = text.as_bytes();
    let mut spans = Vec::new();
    let mut at = 0;
    while at < bytes.len() {
        let matched = literals.iter().map(String::as_bytes).find(|lit| {
            bytes[at..].get(..lit.len()).is_some_and(|win| {
                if ignore_case {
                    win.eq_ignore_ascii_case(lit)
                } else {
                    win == *lit
                }
            })
        });
        match matched {
            Some(lit) => {
                spans.push((at as u32 + 1, (at + lit.len()) as u32));
                at += lit.len();
            }
            None => at += 1,
        }
    }
    spans
}

fn parse_artifact_range(data: &CallData) -> Option<(String, u64, u64)> {
    let result = data.result.as_ref().filter(|r| !r.error)?;
    let rest = result.text.strip_prefix("Read artifact ")?;
    let (id, range) = rest.split_once(" at bytes ")?;
    let (start, end) = range.trim().split_once("..")?;
    Some((id.to_owned(), start.parse().ok()?, end.parse().ok()?))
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
            let Some(result) = data.result.as_ref().filter(|r| !r.error) else {
                return base;
            };
            let paths: Vec<String> =
                if result.text == "No files found matching pattern" {
                    Vec::new()
                } else {
                    let body = result
                        .text
                        .split_once("\n\n[")
                        .map_or(result.text.as_str(), |(p, _)| p);
                    body.lines().map(str::to_owned).collect()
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
            let Some(lines) = parse_grep_lines(data) else {
                return base;
            };
            let needles = literal_needles(&data.args);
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
                            Some((lits, ic)) if line.matched => {
                                needle_spans(&text, lits, *ic)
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
            let Some((_, start, end)) = parse_artifact_range(data) else {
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

//! Bounded windowed transcript reader keyed by run, stream revision, and
//! logical item identity, backed by `RunView` and `ClassBMerkle` leaves.

use std::{borrow::Cow, cell::Cell, collections::BTreeSet};

use heiko_agent::tool::RunId;
use heiko_crdt::canonical;
use heiko_ui_client::{
    plan::{MAX_VIRTUAL_ROWS, VirtualViewport, virtual_window},
    transcript_page::{Action, Binding, Page, Row, RowKind},
};
use heiko_ui_state::{
    class_b::{ClassBMerkle, run_item_key, run_meta_key},
    client_workspace::SelectedRun,
    route::Route,
    view::{Item, RunView},
    workspace::headless::HeadlessWorkspace,
};

use super::{canonical_digest as digest, display_capped as capped};
use crate::{
    RuneShellState,
    ShellAction,
    bridge::{format_retry_label, format_stop_notice, project_tool_card},
    state::SpineStepState,
};

pub(super) const LIST: &str = heiko_ui_client::transcript_page::LIST;
pub(super) const FOOTER: &str = "native/run-footer";

const MAX_TEXT_BYTES: usize = 4096;
const MAX_LABEL_BYTES: usize = 256;
const ANCHOR_SEARCH_RADIUS: usize = 256;
const DEFAULT_VISIBLE_ROWS: usize = 24;

#[derive(Debug, Clone, PartialEq)]
pub(super) struct ScrollState {
    pub(super) run: Option<String>,
    pub(super) offset: f32,
    pub(super) follow_tail: bool,
    pub(super) pending_jump_tail: bool,
}

impl Default for ScrollState {
    fn default() -> Self {
        Self {
            run: None,
            offset: 0.0,
            follow_tail: true,
            pending_jump_tail: false,
        }
    }
}

#[derive(PartialEq)]
pub(super) struct TranscriptPage {
    pub(super) page: Page,
    pub(super) run_id: RunId,
    pub(super) items_read: usize,
}

struct ItemSource<'a> {
    run: &'a RunView,
    merkle: Option<&'a ClassBMerkle>,
    reads: Cell<usize>,
}

impl<'a> ItemSource<'a> {
    fn new(run: &'a RunView, merkle: Option<&'a ClassBMerkle>) -> Self {
        let merkle =
            merkle.filter(|m| m.runs.get(&run_meta_key(&run.id)).is_some());
        Self {
            run,
            merkle,
            reads: Cell::new(0),
        }
    }

    fn count(&self) -> usize {
        self.run.items.len()
    }

    fn read_item(&self, index: usize) -> Option<Cow<'a, Item>> {
        if index >= self.count() {
            return None;
        }
        self.reads.set(self.reads.get() + 1);
        if let Some(merkle) = self.merkle {
            let key = run_item_key(&self.run.id, index);
            let bytes = merkle.runs.get(&key)?;
            let item: Item = canonical::decode(bytes).ok()?;
            return Some(Cow::Owned(item));
        }
        self.run.items.get(index).map(Cow::Borrowed)
    }

    fn item_id(&self, index: usize) -> String {
        match self.read_item(index) {
            Some(item) => logical_item_id(&self.run.id, item.as_ref()),
            None => pending_item_id(&self.run.id, index),
        }
    }

    fn merkle_runs_root(&self) -> Option<[u8; 32]> {
        self.merkle.map(|m| m.runs.root())
    }

    fn reads(&self) -> usize {
        self.reads.get()
    }
}

pub(super) fn logical_item_id(run_id: &RunId, item: &Item) -> String {
    let encoded =
        canonical::encode(item).expect("transcript Item encodes to CBOR");
    let mut payload = Vec::with_capacity(run_id.0.len() + 1 + encoded.len());
    payload.extend_from_slice(run_id.0.as_bytes());
    payload.push(0);
    payload.extend_from_slice(&encoded);
    let hash = canonical::blake3_hash(&payload);
    let hex = canonical::hex_encode(&hash);
    format!("item:{}", &hex[..16])
}

pub(super) fn unique_item_id(
    base: String,
    seen: &mut BTreeSet<String>,
) -> String {
    if seen.insert(base.clone()) {
        return base;
    }
    let mut suffix = 1usize;
    loop {
        let candidate = format!("{base}:dup{suffix}");
        if seen.insert(candidate.clone()) {
            return candidate;
        }
        suffix += 1;
    }
}

fn pending_item_id(run_id: &RunId, index: usize) -> String {
    format!("pending:{}:{index}", run_id.0)
}

fn locate_outward(
    source: &ItemSource<'_>,
    origin: usize,
    anchor: &str,
) -> Option<usize> {
    let count = source.count();
    if count == 0 || anchor.starts_with("pending:") {
        return None;
    }
    let origin = origin.min(count.saturating_sub(1));
    if source.item_id(origin) == anchor {
        return Some(origin);
    }
    for step in 1..=ANCHOR_SEARCH_RADIUS {
        let right = origin.checked_add(step).filter(|&i| i < count);
        if let Some(idx) = right
            && source.item_id(idx) == anchor
        {
            return Some(idx);
        }
        let left = origin.checked_sub(step);
        if let Some(idx) = left
            && source.item_id(idx) == anchor
        {
            return Some(idx);
        }
        if right.is_none() && left.is_none() {
            break;
        }
    }
    None
}

fn project_row_kind(
    item: &Item,
    index: usize,
    ended: bool,
    fork_status: Option<&str>,
) -> RowKind {
    match item {
        Item::User(body) => RowKind::User {
            text: capped(body, MAX_TEXT_BYTES),
        },
        Item::Text(body) | Item::Heiko(body) => RowKind::Assistant {
            text: capped(body, MAX_TEXT_BYTES),
        },
        Item::Plugin(note) => RowKind::Assistant {
            text: capped(&note.text, MAX_TEXT_BYTES),
        },
        Item::Tool(card) => {
            let step = project_tool_card(index + 1, card);
            let status = match step.state {
                SpineStepState::Running => "running",
                SpineStepState::Done => "done",
                SpineStepState::Failed => "failed",
                SpineStepState::Refused => "refused",
                SpineStepState::Stopped => "stopped",
                SpineStepState::WaitsOnYou => "waits_on_you",
            };
            RowKind::Tool {
                verb: capped(&step.verb, MAX_LABEL_BYTES),
                subject: capped(&step.subject, MAX_LABEL_BYTES),
                receipt: capped(&step.receipt, MAX_LABEL_BYTES),
                status: status.to_owned(),
            }
        }
        Item::Retry {
            attempt,
            delay,
            error,
        } => RowKind::Notice {
            label: capped(
                &format_retry_label(*attempt, *delay),
                MAX_LABEL_BYTES,
            ),
            detail: (!error.trim().is_empty())
                .then(|| capped(error, MAX_TEXT_BYTES)),
            error: false,
        },
        Item::Stop { stop, .. } => {
            if let Some((label, detail, is_error)) = format_stop_notice(stop) {
                let detail = detail
                    .filter(|_| is_error || !ended)
                    .map(|d| capped(&d, MAX_TEXT_BYTES));
                RowKind::Notice {
                    label: capped(&label, MAX_LABEL_BYTES),
                    detail,
                    error: is_error,
                }
            } else {
                RowKind::Other {
                    label: "Stopped".to_owned(),
                }
            }
        }
        Item::TurnEnd { turn } => RowKind::TurnEnd {
            turn: *turn,
            can_fork: fork_status.is_none(),
            fork_label: fork_status.unwrap_or("Fork here").to_owned(),
        },
        Item::Pictures(pictures) => RowKind::Pictures {
            count: pictures.len(),
        },
        Item::Anchor { plugin, key, .. } => RowKind::Anchor {
            plugin: capped(plugin, MAX_LABEL_BYTES),
            key: capped(key, MAX_LABEL_BYTES),
        },
        Item::Thinking { secs, .. } => RowKind::Other {
            label: secs.map_or_else(
                || "Thinking".to_owned(),
                |s| format!("Thought for {s}s"),
            ),
        },
        Item::Landed(card) => RowKind::Other {
            label: capped(
                &format!("Landed {} changes", card.changes.len()),
                MAX_LABEL_BYTES,
            ),
        },
        Item::ForkReady { fork } => RowKind::Other {
            label: capped(&format!("Fork ready: {}", fork.0), MAX_LABEL_BYTES),
        },
        Item::Rewrite {
            tokens,
            idle,
            model_edited,
            ..
        } => {
            let head = if *model_edited {
                "Context edited"
            } else if *idle {
                "Context compacted while idle"
            } else {
                "Context compacted"
            };
            let label = match tokens {
                Some((before, after)) if *before > *after => {
                    let saved = before - after;
                    if saved >= 1_000 {
                        format!("{head} · −{:.1}K tok", saved as f64 / 1_000.0)
                    } else {
                        format!("{head} · −{saved} tok")
                    }
                }
                _ => head.to_owned(),
            };
            RowKind::Other {
                label: capped(&label, MAX_LABEL_BYTES),
            }
        }
    }
}

impl TranscriptPage {
    pub(super) fn capture(
        state: &RuneShellState,
        workspace: &HeadlessWorkspace,
        selected: &SelectedRun<'_>,
        viewport: Option<&VirtualViewport>,
        follow_tail: bool,
        selected_item: Option<&str>,
    ) -> Option<Self> {
        let Route::Run(_) = workspace.route() else {
            return None;
        };
        let run = selected.run()?;
        let project = workspace.active_project_id();
        let project_id = project.as_ref().map(|id| id.as_str());
        let active_merkle = state
            .transcript_merkle
            .as_ref()
            .filter(|(generation, _)| {
                *generation >= workspace.confirmed_generation()
            })
            .map(|(_, merkle)| merkle);
        let source = ItemSource::new(run, active_merkle);
        let count = source.count();
        let fork_status = state.fork_action_status(run.id.0.as_ref());
        let ended = run.ending.is_some();

        // Compute a cheap stream tag from boundary leaves (at most 2 reads)
        // plus the viewport start leaf (at most 1 read) so in-place edits at
        // the same numeric index are detected without scanning all items.
        let first_id = (count > 0).then(|| source.item_id(0));
        let last_id = (count > 1).then(|| source.item_id(count - 1));
        let start_probe_id = viewport
            .filter(|vp| count > 0 && vp.start < count)
            .map(|vp| source.item_id(vp.start));
        let merkle_root = source.merkle_runs_root();

        let provisional_revision = digest((
            project_id,
            run.id.0.as_ref(),
            count,
            &first_id,
            &last_id,
            &start_probe_id,
            merkle_root.as_ref().map(canonical::hex_encode),
            fork_status,
            ended,
        ));

        let (range, anchor_index) = if count == 0 {
            (0..0, None)
        } else if follow_tail {
            let visible = viewport.map_or(DEFAULT_VISIBLE_ROWS, |vp| {
                vp.end_exclusive.saturating_sub(vp.start).max(1)
            });
            let overscan = visible.div_ceil(2).min(DEFAULT_VISIBLE_ROWS);
            let first = viewport.map_or_else(
                || count.saturating_sub(visible),
                |vp| vp.start.min(count.saturating_sub(1)),
            );
            let start = first.saturating_sub(overscan);
            let end = start
                .saturating_add(visible.saturating_add(2 * overscan))
                .min(start.saturating_add(MAX_VIRTUAL_ROWS))
                .min(count);
            (start..end, None)
        } else {
            let anchor_moved = viewport.is_some_and(|vp| {
                vp.anchor.as_ref().is_some_and(|anchor| {
                    start_probe_id.as_deref() != Some(anchor.0.as_str())
                })
            });
            let window_revision = if anchor_moved {
                provisional_revision.as_str()
            } else {
                viewport.map_or(provisional_revision.as_str(), |vp| {
                    vp.revision.as_str()
                })
            };
            let window =
                virtual_window(count, viewport, window_revision, |anchor| {
                    let origin = viewport.map_or(0, |vp| vp.start);
                    locate_outward(&source, origin, anchor)
                });
            (window.range, window.anchor_index)
        };

        let mut rows = Vec::with_capacity(range.len());
        let mut seen_ids = BTreeSet::new();
        let mut window_missing = 0usize;
        let mut row_digests = Vec::with_capacity(range.len());

        for idx in range.clone() {
            let (base_id, kind) = match source.read_item(idx) {
                Some(item) => (
                    logical_item_id(&run.id, item.as_ref()),
                    project_row_kind(item.as_ref(), idx, ended, fork_status),
                ),
                None => {
                    window_missing += 1;
                    (
                        pending_item_id(&run.id, idx),
                        RowKind::Pending { index: idx },
                    )
                }
            };
            let id = unique_item_id(base_id, &mut seen_ids);
            let is_pending = matches!(kind, RowKind::Pending { .. });
            let row_selected =
                !is_pending && selected_item == Some(id.as_str());
            row_digests.push(id.clone());
            rows.push(Row {
                id,
                revision: String::new(),
                selected: row_selected,
                item: kind,
            });
        }

        // Count missing leaves: if a partial ClassBMerkle is active and its
        // runs map has fewer leaves than expected, report incomplete history
        // even if the dropped leaf is outside the current window.
        let mut missing_count = window_missing;
        if let Some(merkle) = source.merkle {
            let expected_missing =
                count.saturating_sub(merkle.runs.len().saturating_sub(1));
            missing_count = missing_count.max(expected_missing);
        }
        let complete = missing_count == 0 && window_missing == 0;

        let revision = digest((
            &provisional_revision,
            range.start,
            &row_digests,
            complete,
            missing_count,
            follow_tail,
            selected_item,
        ));
        for row in &mut rows {
            row.revision.clone_from(&revision);
        }

        Some(Self {
            page: Page {
                run: run.id.0.to_string(),
                revision,
                count,
                start: range.start,
                anchor_index,
                follow_tail,
                complete,
                missing_count,
                rows,
            },
            run_id: run.id.clone(),
            items_read: source.reads(),
        })
    }

    pub(super) fn admits(&self, binding: &Binding) -> bool {
        self.page.admits(binding)
    }

    pub(super) fn apply(
        &self,
        state: &mut RuneShellState,
        binding: &Binding,
        selected_item: &mut Option<(RunId, String)>,
        scroll: &mut ScrollState,
    ) -> bool {
        match &binding.action {
            Action::Select { item } => {
                *selected_item = Some((self.run_id.clone(), item.clone()));
                false
            }
            Action::Fork { turn, .. } => {
                state.apply(ShellAction::ForkActiveRunAt(*turn));
                false
            }
            Action::JumpToLatest {} => {
                scroll.follow_tail = true;
                scroll.pending_jump_tail = true;
                true
            }
        }
    }
}

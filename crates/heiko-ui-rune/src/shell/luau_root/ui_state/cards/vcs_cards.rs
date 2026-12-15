#![allow(dead_code, unused_imports)]
pub(crate) mod types {
    // Bounded VCS tool cards (`vcs_status`, `vcs_diff`, `vcs_show`, `vcs_log`,
    // `vcs_commit`, confirming tools, and `spawn`) with keyed file selection and
    // full-ID change picking for a run's transcript (#377).

    pub use heiko_ui_client::common::ChangeKind;
    use serde::{Deserialize, Serialize};
    /// Canonical plugin owner for VCS tool cards.
    pub const OWNER: &str = "heiko-vcs";

    /// Maximum VCS cards projected per run snapshot.
    pub const MAX_CARDS: usize = 64;

    /// Maximum files listed before summarizing overflow (matches `heiko-vcs`).
    pub const FILES_PEEK: usize = 12;

    /// Maximum files projected per interactive diff card.
    pub const MAX_FILES_PER_CARD: usize = 64;

    /// Maximum log changes projected per `vcs_log` card.
    pub const MAX_CHANGES_PER_CARD: usize = 64;

    /// Exact file identifier matching `heiko_vcs::ui::file_id`.
    pub fn file_id(run: &str, call_id: &str, path: &str) -> String {
        format!("file:{run}:{call_id}:{path}")
    }

    /// Exact UI state key holding the change picked in a `vcs_log` card,
    /// matching `heiko_vcs::ui::pick_key`.
    pub fn pick_key(run: &str, call_id: &str) -> String {
        format!("pick:{run}:{call_id}")
    }

    /// Reserved native diff slot name for an expanded file inside a VCS tool card.
    pub fn file_diff_slot(run: &str, call_id: &str, file_id: &str) -> String {
        format!("native/vcs-card-diff/{run}/{call_id}/{file_id}")
    }

    heiko_ui_client::define_str_enum! {
        pub enum VcsCardKind {
            Status => "status",
            Diff => "diff",
            Show => "show",
            Log => "log",
            Commit => "commit",
            Confirm => "confirm",
            Spawn => "spawn",
            Fallback => "fallback",
        }
    }

    #[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
    #[serde(deny_unknown_fields)]
    pub struct TooLargeFile {
        pub path: String,
        pub size: u64,
        pub max_size: u64,
        pub summary: String,
    }

    #[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
    #[serde(deny_unknown_fields)]
    pub struct VcsFileRow {
        pub file_id: String,
        pub path: String,
        pub kind: ChangeKind,
        pub added: usize,
        pub removed: usize,
        pub conflicted: bool,
        pub binary: bool,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        pub metadata: Option<String>,
        pub expanded: bool,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        pub diff_slot: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        pub empty_note: Option<String>,
    }

    #[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
    #[serde(deny_unknown_fields)]
    pub struct VcsChangeRow {
        /// Full change ID (never an abbreviated prefix).
        pub change_id: String,
        pub short_id: String,
        pub commit_id: String,
        pub first_line: String,
        pub description: String,
        pub working_copy: bool,
        pub conflict: bool,
        pub divergent: bool,
        pub empty: bool,
        pub bookmarks: Vec<String>,
        pub state: Vec<String>,
        pub selected: bool,
    }

    #[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
    #[serde(deny_unknown_fields)]
    pub struct VcsCard {
        pub call_id: String,
        pub tool: String,
        pub owner: String,
        pub kind: VcsCardKind,
        pub subject: String,
        pub receipt: Vec<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        pub warning: Option<String>,
        pub files: Vec<VcsFileRow>,
        pub more_files: usize,
        pub truncated: bool,
        pub too_large: Vec<TooLargeFile>,
        pub changes: Vec<VcsChangeRow>,
        pub more_changes: bool,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        pub author: Option<String>,
        pub parents: Vec<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        pub fallback_note: Option<String>,
    }

    #[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
    #[serde(deny_unknown_fields)]
    pub struct View {
        pub run: String,
        pub revision: String,
        pub cards: Vec<VcsCard>,
    }
}
// Native host projection, keyed UI-state dispatch, and native diff slot
// mounting for VCS tool cards (`vcs_status`, `vcs_diff`, `vcs_show`,
// `vcs_log`, `vcs_commit`, confirming tools, and `spawn`) (#377).
//
// Mirrors `heiko_vcs::ui`'s parsing and key contracts (`file:{run}:{call}:{path}`,
// `pick:{run}:{call}`) without coupling `heiko-ui-rune` directly to `heiko-vcs`.
// Actions only write `heiko-vcs` UI state via `set_plugin_ui` — zero
// repository mutations are possible through this slice.
use std::collections::{BTreeMap, BTreeSet};

use heiko_agent::tool::RunId;
use heiko_ui_client::binding::MountId;
use heiko_ui_data::{
    diff::{FileDiff, parse_files},
    format::counted,
};
use heiko_ui_kit_rune::{
    diff::unified_diff,
    theme::{Theme, sp},
};
use heiko_ui_plugin::{
    CallData,
    tree::open_key,
    vcs::{ChangeInfo, FileChange, LAND, SPAWN, spawned},
    wire_dto::vcs::{CommitDetails, DiffDetails, LogDetails, StatusDetails},
};
use heiko_ui_state::{
    route::Route,
    view::{Item, ToolCard},
    workspace::headless::HeadlessWorkspace,
};
use rune::{El, col, text};
use serde::Deserialize;
use serde_json::Value;
pub(crate) use types::*;

use crate::{
    shell::luau_root::{
        canonical_digest as digest,
        display_capped as display,
        native_diff::file_diff_bounded,
        plugin_helpers::{map_change_kind, merged_plugin_ui, short_change_id},
    },
    state::RuneShellState,
};

const MAX_LABEL_BYTES: usize = 240;
const MAX_DESC_BYTES: usize = 4096;

const TOOL_STATUS: &str = "vcs_status";
const TOOL_DIFF: &str = "vcs_diff";
const TOOL_SHOW: &str = "vcs_show";
const TOOL_LOG: &str = "vcs_log";
const TOOL_COMMIT: &str = "vcs_commit";
const TOOL_DESCRIBE: &str = "vcs_describe";
const TOOL_NEW: &str = "vcs_new";
const TOOL_RESTORE: &str = "vcs_restore";
const TOOL_RESOLVE: &str = "vcs_resolve";
const TOOL_UNDO: &str = "vcs_undo";

pub(crate) fn is_vcs_tool(tool: &str) -> bool {
    matches!(
        tool,
        TOOL_STATUS
            | TOOL_DIFF
            | TOOL_SHOW
            | TOOL_LOG
            | TOOL_COMMIT
            | TOOL_DESCRIBE
            | TOOL_NEW
            | TOOL_RESTORE
            | TOOL_RESOLVE
            | TOOL_UNDO
            | LAND
            | SPAWN
    )
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct MountedDiff {
    run: String,
    call_id: String,
    file_id: String,
    path: String,
    content_digest: String,
    diff: FileDiff,
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct MountedSlotKey {
    slot: String,
    run: String,
    call_id: String,
    file_id: String,
    path: String,
}

/// Stable native mount table for expanded VCS card file diffs.
#[derive(Default)]
pub(crate) struct DiffMounts {
    table: crate::shell::luau_root::slot_mounts::SlotTable<MountedSlotKey>,
}

impl DiffMounts {
    pub(crate) fn clear(&mut self) {
        self.table.clear();
    }

    pub(crate) fn mounts_for(
        &mut self,
        vcs: Option<&VcsCards>,
    ) -> BTreeMap<String, MountId> {
        let Some(vcs) = vcs else {
            self.clear();
            return BTreeMap::new();
        };
        self.table.sync_entries(
            vcs.diffs.iter().map(|(slot, diff)| {
                (
                    slot.clone(),
                    MountedSlotKey {
                        slot: slot.clone(),
                        run: diff.run.clone(),
                        call_id: diff.call_id.clone(),
                        file_id: diff.file_id.clone(),
                        path: diff.path.clone(),
                    },
                )
            }),
            "vcs card diff mount",
        )
    }

    pub(crate) fn draw_mount(
        &self,
        mount: MountId,
        vcs: &VcsCards,
        theme: &Theme,
    ) -> Option<El> {
        let key = self.table.get(mount)?;
        if key.run != vcs.view.run {
            return Some(unavailable_diff("The selected diff is unavailable."));
        }
        let Some(mounted) = vcs.diffs.get(&key.slot) else {
            return Some(unavailable_diff("The selected diff is unavailable."));
        };
        if mounted.run != key.run
            || mounted.call_id != key.call_id
            || mounted.file_id != key.file_id
            || mounted.path != key.path
        {
            return Some(unavailable_diff("The selected diff is unavailable."));
        }
        if !file_diff_bounded(&mounted.diff) {
            return Some(unavailable_diff(
                "The selected diff is too large to show here.",
            ));
        }
        let dom_key = format!(
            "native-vcs-card-diff-{}-{}-{}",
            mounted.call_id,
            mounted.file_id,
            &mounted.content_digest[..mounted.content_digest.len().min(8)]
        );
        Some(
            col()
                .key(dom_key)
                .role("region")
                .label(format!("Diff for {}", mounted.path))
                .focusable(true)
                .selection_group(true)
                .w_full()
                .min_w(0.0)
                .max_h(sp(96.0))
                .scroll(Default::default())
                .child(unified_diff(
                    &mounted.diff.unified(),
                    Some(&mounted.path),
                    theme,
                )),
        )
    }
}

fn unavailable_diff(message: &str) -> El {
    text(message)
        .key("native-vcs-card-diff-unavailable")
        .wrap_anywhere()
}

#[derive(PartialEq)]
pub(crate) struct VcsCards {
    pub(crate) view: View,
    pub(crate) run_id: RunId,
    diffs: BTreeMap<String, MountedDiff>,
}

impl VcsCards {
    pub(crate) fn capture(state: &RuneShellState) -> Option<Self> {
        state.with_workspace(|ws| Self::capture_workspace(state, ws))
    }

    pub(crate) fn capture_workspace(
        state: &RuneShellState,
        ws: &HeadlessWorkspace,
    ) -> Option<Self> {
        let Route::Run(run_id) = ws.route() else {
            return None;
        };
        let run = ws.synced.runs.iter().find(|run| run.id == *run_id)?;
        let run_str = run.id.0.to_string();

        let ui_state = merged_plugin_ui(state, ws, OWNER);

        let mut cards = Vec::new();
        let mut diffs = BTreeMap::new();
        let mut seen_calls = BTreeSet::new();

        for item in &run.items {
            if cards.len() >= MAX_CARDS {
                break;
            }
            let Item::Tool(card) = item else {
                continue;
            };
            if !is_vcs_tool(&card.tool) {
                continue;
            }
            if !seen_calls.insert(card.call_id.clone()) {
                continue;
            }
            if let Some(projected) =
                project_card(&run_str, card, &ui_state, &mut diffs)
            {
                cards.push(projected);
            }
        }

        let revision = digest((&run_str, &cards));
        Some(Self {
            view: View {
                run: run_str,
                revision,
                cards,
            },
            run_id: run.id.clone(),
            diffs,
        })
    }
}

fn first_line_of(description: &str) -> String {
    match description.lines().next() {
        Some(line) if !line.trim().is_empty() => {
            display(line.trim(), MAX_LABEL_BYTES)
        }
        _ => "(no description set)".into(),
    }
}

fn change_state_words(info: &ChangeInfo) -> Vec<String> {
    let mut words = Vec::new();
    if info.working_copy {
        words.push("working copy".into());
    }
    if info.empty {
        words.push("empty".into());
    }
    if info.conflict {
        words.push("conflict".into());
    }
    if info.divergent {
        words.push("divergent".into());
    }
    words.push(if info.immutable {
        "immutable".into()
    } else {
        "mutable".into()
    });
    words
}

fn to_change_row(info: &ChangeInfo, selected: bool) -> VcsChangeRow {
    let description = display(info.description.trim(), MAX_DESC_BYTES);
    VcsChangeRow {
        change_id: info.change_id.clone(),
        short_id: short_change_id(&info.change_id),
        commit_id: info.commit_id.clone(),
        first_line: first_line_of(&info.description),
        description: if description.is_empty() {
            "(no description set)".into()
        } else {
            description
        },
        working_copy: info.working_copy,
        conflict: info.conflict,
        divergent: info.divergent,
        empty: info.empty,
        bookmarks: info
            .bookmarks
            .iter()
            .map(|b| display(b, MAX_LABEL_BYTES))
            .collect(),
        state: change_state_words(info),
        selected,
    }
}

fn byte_size(bytes: u64) -> String {
    const PREFIXES: [&str; 9] =
        ["", "Ki", "Mi", "Gi", "Ti", "Pi", "Ei", "Zi", "Yi"];
    let mut at = 0;
    let mut scaled = bytes as f32;
    while scaled.abs() >= 1000.0 && at < PREFIXES.len() - 1 {
        at += 1;
        scaled /= 1024.0;
    }
    format!("{scaled:.1}{}B", PREFIXES[at])
}

fn files_of(
    diff: &str,
    changes: &[FileChange],
    truncated: bool,
) -> Vec<FileDiff> {
    let mut files = parse_files(diff);
    for change in changes {
        match files.iter_mut().find(|file| file.path == change.path) {
            Some(file) => file.kind = change.kind,
            None if !truncated => files.push(FileDiff {
                path: change.path.clone(),
                kind: change.kind,
                hunks: Vec::new(),
                added: 0,
                removed: 0,
                binary: false,
                old_mode: None,
                new_mode: None,
                truncated: false,
            }),
            None => {}
        }
    }
    files
}

fn successful_details(data: &CallData) -> Option<&Value> {
    let result = data.result.as_ref().filter(|result| !result.error)?;
    result.details.as_ref()
}

fn base_card(card: &ToolCard, kind: VcsCardKind, subject: String) -> VcsCard {
    VcsCard {
        call_id: card.call_id.clone(),
        tool: card.tool.clone(),
        owner: OWNER.into(),
        kind,
        subject,
        receipt: Vec::new(),
        warning: None,
        files: Vec::new(),
        more_files: 0,
        truncated: false,
        too_large: Vec::new(),
        changes: Vec::new(),
        more_changes: false,
        author: None,
        parents: Vec::new(),
        fallback_note: None,
    }
}

fn fallback_card(card: &ToolCard, note: impl Into<String>) -> VcsCard {
    VcsCard {
        fallback_note: Some(display(&note.into(), MAX_LABEL_BYTES)),
        ..base_card(
            card,
            VcsCardKind::Fallback,
            display(&card.summary, MAX_LABEL_BYTES),
        )
    }
}

fn build_file_row(
    run: &str,
    call_id: &str,
    file: &FileDiff,
    conflicted: bool,
    interactive: bool,
    ui_state: &BTreeMap<String, Value>,
    diffs: &mut BTreeMap<String, MountedDiff>,
) -> VcsFileRow {
    let fid = file_id(run, call_id, &file.path);
    let expanded = interactive
        && ui_state
            .get(&open_key(&fid))
            .and_then(Value::as_bool)
            .unwrap_or(false);
    let metadata = file.metadata_summary();
    let mut diff_slot = None;
    let mut empty_note = None;

    if expanded {
        if file.binary {
            empty_note = Some("A binary file.".into());
        } else if file.hunks.is_empty() {
            empty_note = Some(
                metadata
                    .clone()
                    .unwrap_or_else(|| "No lines changed.".into()),
            );
        } else {
            let slot = file_diff_slot(run, call_id, &fid);
            let content_digest = digest((
                run,
                call_id,
                &fid,
                &file.path,
                file.added,
                file.removed,
                file.unified(),
            ));
            diffs.insert(
                slot.clone(),
                MountedDiff {
                    run: run.to_owned(),
                    call_id: call_id.to_owned(),
                    file_id: fid.clone(),
                    path: file.path.clone(),
                    content_digest,
                    diff: file.clone(),
                },
            );
            diff_slot = Some(slot);
        }
    }

    VcsFileRow {
        file_id: fid,
        path: file.path.clone(),
        kind: map_change_kind(
            file.kind,
            ChangeKind::Added,
            ChangeKind::Modified,
            ChangeKind::Removed,
        ),
        added: file.added,
        removed: file.removed,
        conflicted,
        binary: file.binary,
        metadata,
        expanded,
        diff_slot,
        empty_note,
    }
}

fn project_card(
    run: &str,
    card: &ToolCard,
    ui_state: &BTreeMap<String, Value>,
    diffs: &mut BTreeMap<String, MountedDiff>,
) -> Option<VcsCard> {
    if card.tool == SPAWN {
        spawned(&card.data)?;
        let task = card
            .data
            .args
            .get("title")
            .or_else(|| card.data.args.get("task"))
            .and_then(Value::as_str)
            .unwrap_or("");
        return Some(base_card(
            card,
            VcsCardKind::Spawn,
            display(task, MAX_LABEL_BYTES),
        ));
    }

    if let Some(result) = card.data.result.as_ref()
        && result.error
    {
        let msg = if result.text.trim().is_empty() {
            "VCS tool failed.".to_owned()
        } else {
            display(result.text.trim(), MAX_LABEL_BYTES)
        };
        return Some(fallback_card(card, msg));
    }

    let Some(details) = successful_details(&card.data) else {
        // Still running or missing details payload: bounded fallback when
        // completed without details, or omitted while still running.
        return card
            .data
            .result
            .as_ref()
            .map(|_| fallback_card(card, "VCS tool details are unavailable."));
    };

    match card.tool.as_str() {
        TOOL_STATUS => {
            let Ok(parsed) = StatusDetails::deserialize(details) else {
                return Some(fallback_card(
                    card,
                    "Malformed vcs_status details.",
                ));
            };
            let parsed_files =
                files_of(&parsed.diff, &parsed.changes, parsed.truncated);
            let total_files = parsed_files.len();
            let shown_files: Vec<VcsFileRow> = parsed_files
                .iter()
                .take(FILES_PEEK)
                .map(|file| {
                    let conflicted =
                        parsed.conflicts.iter().any(|c| c == &file.path);
                    build_file_row(
                        run,
                        &card.call_id,
                        file,
                        conflicted,
                        true,
                        ui_state,
                        diffs,
                    )
                })
                .collect();
            let more_files = total_files.saturating_sub(FILES_PEEK);
            let warning = if !parsed.conflicts.is_empty() {
                Some("conflicts".into())
            } else if !parsed.too_large.is_empty() {
                Some("files left out".into())
            } else {
                None
            };
            let too_large = parsed
                .too_large
                .iter()
                .take(FILES_PEEK)
                .map(|entry| TooLargeFile {
                    path: entry.path.clone(),
                    size: entry.size,
                    max_size: entry.max_size,
                    summary: format!(
                        "left out · {} over {}",
                        byte_size(entry.size),
                        byte_size(entry.max_size)
                    ),
                })
                .collect();
            let receipt = if total_files == 0 {
                vec!["clean".into()]
            } else {
                vec![format!("{} changed", counted(total_files, "file"))]
            };
            let parents =
                parsed.parents.iter().map(parent_line).collect::<Vec<_>>();
            Some(VcsCard {
                receipt,
                warning,
                files: shown_files,
                more_files,
                truncated: parsed.truncated,
                too_large,
                changes: vec![to_change_row(&parsed.working_copy, false)],
                parents,
                ..base_card(
                    card,
                    VcsCardKind::Status,
                    short_change_id(&parsed.working_copy.change_id),
                )
            })
        }
        TOOL_DIFF => {
            let Ok(parsed) = DiffDetails::deserialize(details) else {
                return Some(fallback_card(
                    card,
                    "Malformed vcs_diff details.",
                ));
            };
            let parsed_files =
                files_of(&parsed.diff, &parsed.files, parsed.truncated);
            let added: usize = parsed_files.iter().map(|f| f.added).sum();
            let removed: usize = parsed_files.iter().map(|f| f.removed).sum();
            let total_files = parsed_files.len();
            let shown_files: Vec<VcsFileRow> = parsed_files
                .iter()
                .take(MAX_FILES_PER_CARD)
                .map(|file| {
                    build_file_row(
                        run,
                        &card.call_id,
                        file,
                        false,
                        true,
                        ui_state,
                        diffs,
                    )
                })
                .collect();
            let more_files = total_files.saturating_sub(MAX_FILES_PER_CARD);
            Some(VcsCard {
                receipt: vec![format!("+{added} −{removed}")],
                files: shown_files,
                more_files,
                truncated: parsed.truncated,
                changes: vec![to_change_row(&parsed.change, false)],
                ..base_card(
                    card,
                    VcsCardKind::Diff,
                    format!(
                        "{} · {}",
                        short_change_id(&parsed.change.change_id),
                        counted(total_files, "file")
                    ),
                )
            })
        }
        TOOL_SHOW => {
            let Ok(parsed) = DiffDetails::deserialize(details) else {
                return Some(fallback_card(
                    card,
                    "Malformed vcs_show details.",
                ));
            };
            let parsed_files =
                files_of(&parsed.diff, &parsed.files, parsed.truncated);
            let added: usize = parsed_files.iter().map(|f| f.added).sum();
            let removed: usize = parsed_files.iter().map(|f| f.removed).sum();
            let total_files = parsed_files.len();
            let shown_files: Vec<VcsFileRow> = parsed_files
                .iter()
                .take(FILES_PEEK)
                .map(|file| {
                    build_file_row(
                        run,
                        &card.call_id,
                        file,
                        false,
                        false,
                        ui_state,
                        diffs,
                    )
                })
                .collect();
            let more_files = total_files.saturating_sub(FILES_PEEK);
            let parents = parsed.parents.iter().map(parent_line).collect();
            Some(VcsCard {
                receipt: vec![format!("+{added} −{removed}")],
                files: shown_files,
                more_files,
                truncated: parsed.truncated,
                changes: vec![to_change_row(&parsed.change, false)],
                author: parsed
                    .author
                    .map(|a| display(&a.name, MAX_LABEL_BYTES)),
                parents,
                ..base_card(
                    card,
                    VcsCardKind::Show,
                    format!(
                        "{} {}",
                        short_change_id(&parsed.change.change_id),
                        first_line_of(&parsed.change.description)
                    ),
                )
            })
        }
        TOOL_LOG => {
            let Ok(parsed) = LogDetails::deserialize(details) else {
                return Some(fallback_card(card, "Malformed vcs_log details."));
            };
            let picked = ui_state
                .get(&pick_key(run, &card.call_id))
                .and_then(Value::as_str);
            let mut stack_count = 0usize;
            let mut trunk_count = 0usize;
            for info in &parsed.changes {
                if info.working_copy || !info.immutable {
                    stack_count += 1;
                } else {
                    trunk_count += 1;
                }
            }
            let summary = match (stack_count, trunk_count) {
                (0, 0) => "No changes yet".into(),
                (stack, 0) => format!("{stack} on the stack"),
                (0, trunk) => format!("{trunk} on trunk"),
                (stack, trunk) => {
                    format!("{stack} on the stack · {trunk} on trunk")
                }
            };
            let more_changes =
                parsed.more || parsed.changes.len() > MAX_CHANGES_PER_CARD;
            let changes = parsed
                .changes
                .iter()
                .take(MAX_CHANGES_PER_CARD)
                .map(|info| {
                    let selected =
                        picked.is_some_and(|id| id == info.change_id);
                    to_change_row(info, selected)
                })
                .collect();
            Some(VcsCard {
                receipt: vec![summary],
                changes,
                more_changes,
                ..base_card(card, VcsCardKind::Log, String::new())
            })
        }
        TOOL_COMMIT => {
            let Ok(parsed) = CommitDetails::deserialize(details) else {
                return Some(fallback_card(
                    card,
                    "Malformed vcs_commit details.",
                ));
            };
            let committed_files =
                files_of(&parsed.diff, &parsed.files, parsed.truncated);
            let left_files = files_of(
                &parsed.left_diff,
                &parsed.left_files,
                parsed.left_truncated,
            );
            let receipt_label = if left_files.is_empty() {
                counted(committed_files.len(), "file")
            } else {
                format!(
                    "{} of {} committed",
                    committed_files.len(),
                    counted(committed_files.len() + left_files.len(), "file")
                )
            };
            let total_files = committed_files.len();
            let shown_files = committed_files
                .iter()
                .take(FILES_PEEK)
                .map(|file| {
                    build_file_row(
                        run,
                        &card.call_id,
                        file,
                        false,
                        false,
                        ui_state,
                        diffs,
                    )
                })
                .collect();
            let more_files = total_files.saturating_sub(FILES_PEEK);
            let mut changes = vec![
                to_change_row(&parsed.working_copy, false),
                to_change_row(&parsed.committed, false),
            ];
            let mut parents = Vec::new();
            if let Some(parent) = &parsed.parent {
                parents.push(parent_line(parent));
                changes.push(to_change_row(parent, false));
            }
            Some(VcsCard {
                receipt: vec![receipt_label],
                files: shown_files,
                more_files,
                truncated: parsed.truncated,
                changes,
                parents,
                ..base_card(
                    card,
                    VcsCardKind::Commit,
                    first_line_of(&parsed.committed.description),
                )
            })
        }
        TOOL_DESCRIBE | TOOL_NEW => {
            let Some(wc) = details.get("working_copy").and_then(|v| {
                serde_json::from_value::<ChangeInfo>(v.clone()).ok()
            }) else {
                return Some(fallback_card(
                    card,
                    format!("Malformed {} details.", card.tool),
                ));
            };
            Some(confirm_card(card, vec![short_change_id(&wc.change_id)]))
        }
        TOOL_RESTORE => {
            let Some(restored) =
                details.get("restored").and_then(Value::as_array)
            else {
                return Some(fallback_card(
                    card,
                    "Malformed vcs_restore details.",
                ));
            };
            let label = match restored.len() {
                0 => "nothing to restore".into(),
                n => format!("{} restored", counted(n, "file")),
            };
            Some(confirm_card(card, vec![label]))
        }
        TOOL_RESOLVE => {
            let Some(resolved) =
                details.get("resolved").and_then(Value::as_array)
            else {
                return Some(fallback_card(
                    card,
                    "Malformed vcs_resolve details.",
                ));
            };
            let Some(wc) = details.get("working_copy").and_then(|v| {
                serde_json::from_value::<ChangeInfo>(v.clone()).ok()
            }) else {
                return Some(fallback_card(
                    card,
                    "Malformed vcs_resolve details.",
                ));
            };
            let label = if wc.conflict {
                format!("{} resolved · conflicts left", resolved.len())
            } else {
                "0 conflicts left".into()
            };
            Some(confirm_card(card, vec![label]))
        }
        TOOL_UNDO => {
            let Some(undid) = details.get("tool").and_then(Value::as_str)
            else {
                return Some(fallback_card(
                    card,
                    "Malformed vcs_undo details.",
                ));
            };
            Some(confirm_card(
                card,
                vec![format!("undid: {}", display(undid, MAX_LABEL_BYTES))],
            ))
        }
        LAND => {
            let proposed = details
                .get("proposed")
                .and_then(Value::as_bool)
                .unwrap_or(false);
            if !proposed {
                return Some(fallback_card(
                    card,
                    "Malformed vcs_land details.",
                ));
            }
            Some(confirm_card(card, vec!["proposed".into()]))
        }
        _ => None,
    }
}

fn confirm_card(card: &ToolCard, receipt: Vec<String>) -> VcsCard {
    VcsCard {
        receipt,
        ..base_card(
            card,
            VcsCardKind::Confirm,
            display(&card.summary, MAX_LABEL_BYTES),
        )
    }
}

fn parent_line(parent: &ChangeInfo) -> String {
    let mut parts = vec![short_change_id(&parent.change_id)];
    parts.extend(parent.bookmarks.iter().map(|b| display(b, MAX_LABEL_BYTES)));
    parts.push(first_line_of(&parent.description));
    parts.join(" · ")
}

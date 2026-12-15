//! Native host projection, keyed UI-state dispatch, and native diff slot
//! mounting for VCS tool cards (#377).

use std::collections::BTreeMap;

use heiko_agent::tool::RunId;
use heiko_ui_client::{binding::MountId, common::ChangeKind};
use heiko_ui_data::{
    diff::{FileDiff, parse_files},
    format::counted,
};
use heiko_ui_kit_rune::theme::Theme;
use heiko_ui_plugin::{
    tree::open_key,
    vcs::{ChangeInfo, FileChange, LAND, SPAWN, spawned},
    wire_dto::vcs::{CommitDetails, DiffDetails, LogDetails, StatusDetails},
};
use heiko_ui_state::{view::ToolCard, workspace::headless::HeadlessWorkspace};
use rune::{El, text};
use serde::{Deserialize, Serialize};
use serde_json::Value;

use super::{
    active_run,
    bool_field,
    diff_scroll_box,
    first_line_or,
    str_field,
    trim_non_empty,
    unique_tool_cards,
};
use crate::{
    shell::luau_root::{
        canonical_digest as digest,
        display_capped as display,
        native_diff::file_diff_bounded,
        plugin_helpers::{map_change_kind, merged_plugin_ui, short_change_id},
    },
    state::RuneShellState,
};

pub(crate) const OWNER: &str = "heiko-vcs";
const MAX_CARDS: usize = 64;
const FILES_PEEK: usize = 12;
const MAX_FILES_PER_CARD: usize = 64;
const MAX_CHANGES_PER_CARD: usize = 64;
const MAX_LABEL_BYTES: usize = 240;
const MAX_DESC_BYTES: usize = 4096;

pub(crate) fn file_id(run: &str, call_id: &str, path: &str) -> String {
    format!("file:{run}:{call_id}:{path}")
}

heiko_ui_client::define_str_enum! {
    #[derive(Default)]
    pub(crate) enum VcsCardKind {
        Status => "status",
        Diff => "diff",
        Show => "show",
        Log => "log",
        Commit => "commit",
        Confirm => "confirm",
        Spawn => "spawn",
        #[default]
        Fallback => "fallback",
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub(crate) struct TooLargeFile {
    pub(crate) path: String,
    pub(crate) size: u64,
    pub(crate) max_size: u64,
    pub(crate) summary: String,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub(crate) struct VcsFileRow {
    pub(crate) file_id: String,
    pub(crate) path: String,
    pub(crate) kind: ChangeKind,
    pub(crate) added: usize,
    pub(crate) removed: usize,
    pub(crate) conflicted: bool,
    pub(crate) binary: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) metadata: Option<String>,
    pub(crate) expanded: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) diff_slot: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) empty_note: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub(crate) struct VcsChangeRow {
    pub(crate) change_id: String,
    pub(crate) short_id: String,
    pub(crate) commit_id: String,
    pub(crate) first_line: String,
    pub(crate) description: String,
    pub(crate) working_copy: bool,
    pub(crate) conflict: bool,
    pub(crate) divergent: bool,
    pub(crate) empty: bool,
    pub(crate) bookmarks: Vec<String>,
    pub(crate) state: Vec<String>,
    pub(crate) selected: bool,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize)]
pub(crate) struct VcsCard {
    pub(crate) call_id: String,
    pub(crate) tool: String,
    pub(crate) owner: String,
    pub(crate) kind: VcsCardKind,
    pub(crate) subject: String,
    pub(crate) receipt: Vec<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) warning: Option<String>,
    pub(crate) files: Vec<VcsFileRow>,
    pub(crate) more_files: usize,
    pub(crate) truncated: bool,
    pub(crate) too_large: Vec<TooLargeFile>,
    pub(crate) changes: Vec<VcsChangeRow>,
    pub(crate) more_changes: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) author: Option<String>,
    pub(crate) parents: Vec<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) fallback_note: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub(crate) struct View {
    pub(crate) run: String,
    pub(crate) cards: Vec<VcsCard>,
}

pub(crate) fn is_vcs_tool(tool: &str) -> bool {
    matches!(
        tool,
        "vcs_status"
            | "vcs_diff"
            | "vcs_show"
            | "vcs_log"
            | "vcs_commit"
            | "vcs_describe"
            | "vcs_new"
            | "vcs_restore"
            | "vcs_resolve"
            | "vcs_undo"
            | LAND
            | SPAWN
    )
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct MountedSlotKey {
    slot: String,
    run: String,
    call_id: String,
    file_id: String,
    path: String,
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct MountedDiff {
    key: MountedSlotKey,
    content_digest: String,
    diff: FileDiff,
}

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
            vcs.diffs.iter().map(|(s, d)| (s.clone(), d.key.clone())),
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
        let Some(mounted) = (key.run == vcs.view.run)
            .then(|| vcs.diffs.get(&key.slot))
            .flatten()
            .filter(|m| m.key == *key)
        else {
            return Some(unavailable_diff("The selected diff is unavailable."));
        };
        if !file_diff_bounded(&mounted.diff) {
            return Some(unavailable_diff(
                "The selected diff is too large to show here.",
            ));
        }
        let dom_key = format!(
            "native-vcs-card-diff-{}-{}-{}",
            mounted.key.call_id,
            mounted.key.file_id,
            &mounted.content_digest[..mounted.content_digest.len().min(8)]
        );
        Some(diff_scroll_box(
            dom_key,
            format!("Diff for {}", mounted.key.path),
            true,
            &mounted.diff.unified(),
            &mounted.key.path,
            theme,
        ))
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
        let run = active_run(ws)?;
        let run_str = run.id.0.to_string();
        let ui_state = merged_plugin_ui(state, ws, OWNER);
        let mut diffs = BTreeMap::new();
        let cards = unique_tool_cards(run, MAX_CARDS, |c| is_vcs_tool(&c.tool))
            .into_iter()
            .filter_map(|card| {
                project_card(&run_str, card, &ui_state, &mut diffs)
            })
            .collect();

        Some(Self {
            view: View {
                run: run_str,
                cards,
            },
            run_id: run.id.clone(),
            diffs,
        })
    }
}

fn first_line_of(description: &str) -> String {
    first_line_or(description, MAX_LABEL_BYTES, "(no description set)")
}

fn to_change_row(info: &ChangeInfo, selected: bool) -> VcsChangeRow {
    let description = display(info.description.trim(), MAX_DESC_BYTES);
    let mut state: Vec<String> = [
        (info.working_copy, "working copy"),
        (info.empty, "empty"),
        (info.conflict, "conflict"),
        (info.divergent, "divergent"),
    ]
    .into_iter()
    .filter(|(f, _)| *f)
    .map(|(_, w)| w.into())
    .collect();
    state.push(
        if info.immutable {
            "immutable"
        } else {
            "mutable"
        }
        .into(),
    );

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
        state,
        selected,
    }
}

fn byte_size(bytes: u64) -> String {
    const PREFIXES: [&str; 9] =
        ["", "Ki", "Mi", "Gi", "Ti", "Pi", "Ei", "Zi", "Yi"];
    let (mut at, mut scaled) = (0, bytes as f32);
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
        match files.iter_mut().find(|f| f.path == change.path) {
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

fn base_card(card: &ToolCard, kind: VcsCardKind, subject: String) -> VcsCard {
    VcsCard {
        call_id: card.call_id.clone(),
        tool: card.tool.clone(),
        owner: OWNER.into(),
        kind,
        subject,
        ..VcsCard::default()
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

fn malformed(card: &ToolCard) -> VcsCard {
    fallback_card(card, format!("Malformed {} details.", card.tool))
}

fn parent_line(parent: &ChangeInfo) -> String {
    let mut parts = vec![short_change_id(&parent.change_id)];
    parts.extend(parent.bookmarks.iter().map(|b| display(b, MAX_LABEL_BYTES)));
    parts.push(first_line_of(&parent.description));
    parts.join(" · ")
}

#[allow(clippy::too_many_arguments)]
fn build_file_rows(
    run: &str,
    call_id: &str,
    parsed_files: &[FileDiff],
    limit: usize,
    conflicts: &[String],
    interactive: bool,
    ui_state: &BTreeMap<String, Value>,
    diffs: &mut BTreeMap<String, MountedDiff>,
) -> (Vec<VcsFileRow>, usize) {
    let shown = parsed_files
        .iter()
        .take(limit)
        .map(|file| {
            let fid = file_id(run, call_id, &file.path);
            let expanded = interactive
                && ui_state
                    .get(&open_key(&fid))
                    .and_then(Value::as_bool)
                    .unwrap_or(false);
            let metadata = file.metadata_summary();
            let (mut diff_slot, mut empty_note) = (None, None);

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
                    let slot =
                        format!("native/vcs-card-diff/{run}/{call_id}/{fid}");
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
                            key: MountedSlotKey {
                                slot: slot.clone(),
                                run: run.to_owned(),
                                call_id: call_id.to_owned(),
                                file_id: fid.clone(),
                                path: file.path.clone(),
                            },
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
                conflicted: conflicts.iter().any(|c| c == &file.path),
                binary: file.binary,
                metadata,
                expanded,
                diff_slot,
                empty_note,
            }
        })
        .collect();
    (shown, parsed_files.len().saturating_sub(limit))
}

fn parse_working_copy(details: &Value) -> Option<ChangeInfo> {
    details
        .get("working_copy")
        .and_then(|v| serde_json::from_value(v.clone()).ok())
}

fn project_card(
    run: &str,
    card: &ToolCard,
    ui_state: &BTreeMap<String, Value>,
    diffs: &mut BTreeMap<String, MountedDiff>,
) -> Option<VcsCard> {
    if card.tool == SPAWN {
        spawned(&card.data)?;
        let task = str_field(&card.data.args, "title")
            .or_else(|| str_field(&card.data.args, "task"))
            .unwrap_or("");
        return Some(base_card(
            card,
            VcsCardKind::Spawn,
            display(task, MAX_LABEL_BYTES),
        ));
    }

    let result = card.data.result.as_ref()?;
    if result.error {
        let msg = trim_non_empty(&result.text).map_or_else(
            || "VCS tool failed.".to_owned(),
            |t| display(t, MAX_LABEL_BYTES),
        );
        return Some(fallback_card(card, msg));
    }
    let Some(details) = result.details.as_ref() else {
        return Some(fallback_card(card, "VCS tool details are unavailable."));
    };

    match card.tool.as_str() {
        "vcs_status" => {
            let Ok(parsed) = StatusDetails::deserialize(details) else {
                return Some(malformed(card));
            };
            let parsed_files =
                files_of(&parsed.diff, &parsed.changes, parsed.truncated);
            let total = parsed_files.len();
            let (files, more_files) = build_file_rows(
                run,
                &card.call_id,
                &parsed_files,
                FILES_PEEK,
                &parsed.conflicts,
                true,
                ui_state,
                diffs,
            );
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
                .map(|e| TooLargeFile {
                    path: e.path.clone(),
                    size: e.size,
                    max_size: e.max_size,
                    summary: format!(
                        "left out · {} over {}",
                        byte_size(e.size),
                        byte_size(e.max_size)
                    ),
                })
                .collect();
            let receipt = vec![if total == 0 {
                "clean".into()
            } else {
                format!("{} changed", counted(total, "file"))
            }];
            Some(VcsCard {
                receipt,
                warning,
                files,
                more_files,
                truncated: parsed.truncated,
                too_large,
                changes: vec![to_change_row(&parsed.working_copy, false)],
                parents: parsed.parents.iter().map(parent_line).collect(),
                ..base_card(
                    card,
                    VcsCardKind::Status,
                    short_change_id(&parsed.working_copy.change_id),
                )
            })
        }
        "vcs_diff" | "vcs_show" => {
            let Ok(parsed) = DiffDetails::deserialize(details) else {
                return Some(malformed(card));
            };
            let is_diff = card.tool == "vcs_diff";
            let parsed_files =
                files_of(&parsed.diff, &parsed.files, parsed.truncated);
            let added: usize = parsed_files.iter().map(|f| f.added).sum();
            let removed: usize = parsed_files.iter().map(|f| f.removed).sum();
            let (files, more_files) = build_file_rows(
                run,
                &card.call_id,
                &parsed_files,
                if is_diff {
                    MAX_FILES_PER_CARD
                } else {
                    FILES_PEEK
                },
                &[],
                is_diff,
                ui_state,
                diffs,
            );
            let (kind, subject, author, parents) = if is_diff {
                (
                    VcsCardKind::Diff,
                    format!(
                        "{} · {}",
                        short_change_id(&parsed.change.change_id),
                        counted(parsed_files.len(), "file")
                    ),
                    None,
                    Vec::new(),
                )
            } else {
                (
                    VcsCardKind::Show,
                    format!(
                        "{} {}",
                        short_change_id(&parsed.change.change_id),
                        first_line_of(&parsed.change.description)
                    ),
                    parsed.author.map(|a| display(&a.name, MAX_LABEL_BYTES)),
                    parsed.parents.iter().map(parent_line).collect(),
                )
            };
            Some(VcsCard {
                receipt: vec![format!("+{added} −{removed}")],
                files,
                more_files,
                truncated: parsed.truncated,
                changes: vec![to_change_row(&parsed.change, false)],
                author,
                parents,
                ..base_card(card, kind, subject)
            })
        }
        "vcs_log" => {
            let Ok(parsed) = LogDetails::deserialize(details) else {
                return Some(malformed(card));
            };
            let picked = ui_state
                .get(&format!("pick:{run}:{}", card.call_id))
                .and_then(Value::as_str);
            let stack = parsed
                .changes
                .iter()
                .filter(|c| c.working_copy || !c.immutable)
                .count();
            let trunk = parsed.changes.len() - stack;
            let summary = match (stack, trunk) {
                (0, 0) => "No changes yet".into(),
                (s, 0) => format!("{s} on the stack"),
                (0, t) => format!("{t} on trunk"),
                (s, t) => format!("{s} on the stack · {t} on trunk"),
            };
            Some(VcsCard {
                receipt: vec![summary],
                changes: parsed
                    .changes
                    .iter()
                    .take(MAX_CHANGES_PER_CARD)
                    .map(|c| {
                        to_change_row(
                            c,
                            picked.is_some_and(|id| id == c.change_id),
                        )
                    })
                    .collect(),
                more_changes: parsed.more
                    || parsed.changes.len() > MAX_CHANGES_PER_CARD,
                ..base_card(card, VcsCardKind::Log, String::new())
            })
        }
        "vcs_commit" => {
            let Ok(parsed) = CommitDetails::deserialize(details) else {
                return Some(malformed(card));
            };
            let committed =
                files_of(&parsed.diff, &parsed.files, parsed.truncated);
            let left = files_of(
                &parsed.left_diff,
                &parsed.left_files,
                parsed.left_truncated,
            );
            let receipt_label = if left.is_empty() {
                counted(committed.len(), "file")
            } else {
                format!(
                    "{} of {} committed",
                    committed.len(),
                    counted(committed.len() + left.len(), "file")
                )
            };
            let (files, more_files) = build_file_rows(
                run,
                &card.call_id,
                &committed,
                FILES_PEEK,
                &[],
                false,
                ui_state,
                diffs,
            );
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
                files,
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
        "vcs_describe" | "vcs_new" => Some(match parse_working_copy(details) {
            Some(wc) => {
                confirm_card(card, vec![short_change_id(&wc.change_id)])
            }
            None => malformed(card),
        }),
        "vcs_restore" => {
            Some(match details.get("restored").and_then(Value::as_array) {
                Some(r) => confirm_card(
                    card,
                    vec![match r.len() {
                        0 => "nothing to restore".into(),
                        n => format!("{} restored", counted(n, "file")),
                    }],
                ),
                None => malformed(card),
            })
        }
        "vcs_resolve" => Some(
            match (
                details.get("resolved").and_then(Value::as_array),
                parse_working_copy(details),
            ) {
                (Some(r), Some(wc)) => confirm_card(
                    card,
                    vec![if wc.conflict {
                        format!("{} resolved · conflicts left", r.len())
                    } else {
                        "0 conflicts left".into()
                    }],
                ),
                _ => malformed(card),
            },
        ),
        "vcs_undo" => Some(match str_field(details, "tool") {
            Some(u) => confirm_card(
                card,
                vec![format!("undid: {}", display(u, MAX_LABEL_BYTES))],
            ),
            None => malformed(card),
        }),
        LAND => Some(if bool_field(details, "proposed") {
            confirm_card(card, vec!["proposed".into()])
        } else {
            malformed(card)
        }),
        _ => None,
    }
}

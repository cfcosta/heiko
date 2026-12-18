//! Plugin-owned `ClientSurface` for `vcs_cards` (ADR 0089).

use std::{
    collections::{BTreeMap, hash_map::DefaultHasher},
    hash::{Hash, Hasher},
};

use heiko_ui_data::{
    diff::{ChangeKind as DataChangeKind, FileDiff, parse_files},
    format::{byte_size, counted},
};
use heiko_ui_plugin::{
    client_surface::{
        ClientActionHost,
        ClientSurface,
        ClientSurfaceHost,
        ClientSurfaceOutput,
        MAX_LABEL_BYTES,
        MountedNativeSlot,
        NativeSlot,
        SurfaceRoute,
        SurfaceToolCard,
        bool_field,
        display_capped as display,
        first_line,
        str_field,
        trim_non_empty,
        unique_tool_cards,
    },
    tree::open_key,
    vcs::{ChangeInfo, FileChange, LAND, SPAWN, spawned},
    wire_dto::vcs::{
        CommitDetails,
        DiffDetails,
        FileKind,
        LogDetails,
        StatusDetails,
    },
};
use serde::{Deserialize, Serialize};
use serde_json::Value;

use super::NAME as OWNER;

const MAX_CARDS: usize = 64;
const FILES_PEEK: usize = 12;
const MAX_FILES_PER_CARD: usize = 64;
const MAX_CHANGES_PER_CARD: usize = 64;
const MAX_DESC_BYTES: usize = 4096;
const MAX_DIFF_BYTES: usize = 512 * 1024;
const MAX_DIFF_LINES: usize = 10_000;

/// Client surface projecting `window.state.vcs_cards` and its native diff slots.
#[derive(Debug, Clone, Copy, Default)]
pub struct VcsCardsSurface;

fn file_id(run: &str, call_id: &str, path: &str) -> String {
    format!("file:{run}:{call_id}:{path}")
}

fn short_change_id(id: &str) -> String {
    id.chars().take(8).collect()
}

fn first_line_or(raw: &str, max_bytes: usize, fallback: &str) -> String {
    first_line(raw, max_bytes).unwrap_or_else(|| fallback.to_owned())
}

fn hash_digest(value: impl Hash) -> String {
    let mut hasher = DefaultHasher::new();
    value.hash(&mut hasher);
    format!("{:016x}", hasher.finish())
}

fn map_change_kind(kind: DataChangeKind) -> FileKind {
    match kind {
        DataChangeKind::Added => FileKind::Added,
        DataChangeKind::Modified => FileKind::Modified,
        DataChangeKind::Removed => FileKind::Removed,
    }
}

fn file_diff_bounded(diff: &FileDiff) -> bool {
    if diff.truncated {
        return false;
    }
    let mut lines = 0_usize;
    let mut bytes = 0_usize;
    for hunk in &diff.hunks {
        lines += 1;
        bytes = bytes.saturating_add(hunk.header.len().saturating_add(1));
        for line in &hunk.lines {
            lines += 1;
            bytes = bytes.saturating_add(line.text.len().saturating_add(2));
            if lines > MAX_DIFF_LINES || bytes > MAX_DIFF_BYTES {
                return false;
            }
        }
        if lines > MAX_DIFF_LINES || bytes > MAX_DIFF_BYTES {
            return false;
        }
    }
    true
}

#[derive(
    Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize,
)]
#[serde(rename_all = "snake_case")]
enum VcsCardKind {
    Status,
    Diff,
    Show,
    Log,
    Commit,
    Confirm,
    Spawn,
    #[default]
    Fallback,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
struct TooLargeFile {
    path: String,
    size: u64,
    max_size: u64,
    summary: String,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
struct VcsFileRow {
    file_id: String,
    path: String,
    kind: FileKind,
    added: usize,
    removed: usize,
    conflicted: bool,
    binary: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    metadata: Option<String>,
    expanded: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    diff_slot: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    empty_note: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
struct VcsChangeRow {
    change_id: String,
    short_id: String,
    commit_id: String,
    first_line: String,
    description: String,
    working_copy: bool,
    conflict: bool,
    divergent: bool,
    empty: bool,
    bookmarks: Vec<String>,
    state: Vec<String>,
    selected: bool,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize)]
struct VcsCard {
    call_id: String,
    tool: String,
    owner: String,
    kind: VcsCardKind,
    subject: String,
    receipt: Vec<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    warning: Option<String>,
    files: Vec<VcsFileRow>,
    more_files: usize,
    truncated: bool,
    too_large: Vec<TooLargeFile>,
    changes: Vec<VcsChangeRow>,
    more_changes: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    author: Option<String>,
    parents: Vec<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    fallback_note: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
struct View {
    run: String,
    cards: Vec<VcsCard>,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
enum VcsCardsDispatch {
    VcsCardsToggleFile { call_id: String, file_id: String },
    VcsCardsPickChange { call_id: String, change_id: String },
}

fn is_vcs_tool(tool: &str) -> bool {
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
        first_line: first_line_or(
            &info.description,
            MAX_LABEL_BYTES,
            "(no description set)",
        ),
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

fn base_card(
    card: &SurfaceToolCard,
    kind: VcsCardKind,
    subject: String,
) -> VcsCard {
    VcsCard {
        call_id: card.call_id.clone(),
        tool: card.tool.clone(),
        owner: OWNER.into(),
        kind,
        subject,
        ..VcsCard::default()
    }
}

fn fallback_card(card: &SurfaceToolCard, note: impl Into<String>) -> VcsCard {
    VcsCard {
        fallback_note: Some(display(&note.into(), MAX_LABEL_BYTES)),
        ..base_card(
            card,
            VcsCardKind::Fallback,
            display(&card.summary, MAX_LABEL_BYTES),
        )
    }
}

fn confirm_card(card: &SurfaceToolCard, receipt: Vec<String>) -> VcsCard {
    VcsCard {
        receipt,
        ..base_card(
            card,
            VcsCardKind::Confirm,
            display(&card.summary, MAX_LABEL_BYTES),
        )
    }
}

fn malformed(card: &SurfaceToolCard) -> VcsCard {
    fallback_card(card, format!("Malformed {} details.", card.tool))
}

fn parent_line(parent: &ChangeInfo) -> String {
    let mut parts = vec![short_change_id(&parent.change_id)];
    parts.extend(parent.bookmarks.iter().map(|b| display(b, MAX_LABEL_BYTES)));
    parts.push(first_line_or(
        &parent.description,
        MAX_LABEL_BYTES,
        "(no description set)",
    ));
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
    slots: &mut Vec<MountedNativeSlot>,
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
                } else if !file_diff_bounded(file) {
                    empty_note = Some(
                        "The selected diff is too large to show here.".into(),
                    );
                } else {
                    let slot =
                        format!("native/vcs-card-diff/{run}/{call_id}/{fid}");
                    let unified = file.unified();
                    let content_digest = hash_digest((
                        run,
                        call_id,
                        &fid,
                        &file.path,
                        file.added,
                        file.removed,
                        &unified,
                    ));
                    let dom_key = format!(
                        "native-vcs-card-diff-{call_id}-{fid}-{}",
                        &content_digest[..content_digest.len().min(8)]
                    );
                    let mount_key = format!(
                        "{run}\u{1f}{call_id}\u{1f}{fid}\u{1f}{}",
                        file.path
                    );
                    slots.push(MountedNativeSlot::new(
                        slot.clone(),
                        mount_key,
                        NativeSlot::Diff {
                            dom_key,
                            label: format!("Diff for {}", file.path),
                            path: file.path.clone(),
                            unified,
                            horizontal_scroll: true,
                        },
                    ));
                    diff_slot = Some(slot);
                }
            }

            VcsFileRow {
                file_id: fid,
                path: file.path.clone(),
                kind: map_change_kind(file.kind),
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
    card: &SurfaceToolCard,
    ui_state: &BTreeMap<String, Value>,
    slots: &mut Vec<MountedNativeSlot>,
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
                slots,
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
                slots,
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
                        first_line_or(
                            &parsed.change.description,
                            MAX_LABEL_BYTES,
                            "(no description set)",
                        )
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
                slots,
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
                    first_line_or(
                        &parsed.committed.description,
                        MAX_LABEL_BYTES,
                        "(no description set)",
                    ),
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

fn capture_view(
    host: &dyn ClientSurfaceHost,
) -> Option<(View, Vec<MountedNativeSlot>)> {
    let SurfaceRoute::Run(run_id) = host.route() else {
        return None;
    };
    let run = host.run(&run_id)?;
    let run_str = run.id.0.to_string();
    let ui_state = host.merged_plugin_ui(OWNER);
    let mut slots = Vec::new();
    let cards = unique_tool_cards(&run, MAX_CARDS, |c| is_vcs_tool(&c.tool))
        .into_iter()
        .filter_map(|card| project_card(&run_str, card, &ui_state, &mut slots))
        .collect();

    Some((
        View {
            run: run_str,
            cards,
        },
        slots,
    ))
}

impl ClientSurface for VcsCardsSurface {
    fn key(&self) -> &'static str {
        "vcs_cards"
    }

    fn capture(
        &self,
        host: &dyn ClientSurfaceHost,
    ) -> Option<ClientSurfaceOutput> {
        let (view, slots) = capture_view(host)?;
        let encoded = serde_json::to_value(view).ok()?;
        Some(ClientSurfaceOutput::with_slots(encoded, slots))
    }

    fn dispatch(
        &self,
        kind: &str,
        payload: &Value,
        host: &mut dyn ClientActionHost,
    ) -> bool {
        if !matches!(kind, "vcs_cards_toggle_file" | "vcs_cards_pick_change") {
            return false;
        }
        let Ok(event) =
            serde_json::from_value::<VcsCardsDispatch>(payload.clone())
        else {
            return false;
        };

        match event {
            VcsCardsDispatch::VcsCardsToggleFile {
                call_id,
                file_id: fid,
            } => {
                if !call_id.is_empty()
                    && !fid.is_empty()
                    && let Some((view, _)) = capture_view(host)
                    && let Some(card) = view.cards.iter().find(|c| {
                        c.call_id == call_id
                            && matches!(
                                c.kind,
                                VcsCardKind::Diff | VcsCardKind::Status
                            )
                    })
                    && let Some(row) = card.files.iter().find(|f| {
                        f.file_id == fid
                            && f.file_id
                                == file_id(&view.run, &call_id, &f.path)
                    })
                {
                    host.set_plugin_ui(
                        OWNER,
                        &open_key(&row.file_id),
                        (!row.expanded).then_some(Value::Bool(true)),
                    );
                }
            }
            VcsCardsDispatch::VcsCardsPickChange { call_id, change_id } => {
                if !call_id.is_empty()
                    && !change_id.is_empty()
                    && let Some((view, _)) = capture_view(host)
                    && let Some(card) = view.cards.iter().find(|c| {
                        c.call_id == call_id && c.kind == VcsCardKind::Log
                    })
                    && let Some(row) =
                        card.changes.iter().find(|c| c.change_id == change_id)
                {
                    host.set_plugin_ui(
                        OWNER,
                        &format!("pick:{}:{call_id}", view.run),
                        (!row.selected)
                            .then(|| Value::String(row.change_id.clone())),
                    );
                }
            }
        }

        true
    }
}

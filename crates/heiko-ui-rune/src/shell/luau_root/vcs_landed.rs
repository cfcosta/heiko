//! Bounded host projection and native diff slot mounts for VCS landed changes
//! independent of interactive tool-call cards (#378).
//!
//! Projects `heiko-vcs` landed summaries (`points::CHANGES` / `Item::Landed` /
//! `run.landings` / structured `heiko-vcs` plugin state) under a dedicated UI
//! state namespace (`heiko-vcs-landed`) and `landed:` key prefix so interactive
//! tool-card expansion state (`expanded_cards`, `file:{run}:{call_id}:{path}`)
//! is never touched. Late diff responses for a previously selected landing or
//! superseded `landing_revision` are dropped.

use std::collections::{BTreeMap, BTreeSet};

use heiko_agent::tool::RunId;
use heiko_ui_client::{
    binding::MountId,
    vcs_landed::{
        Action,
        Binding,
        FileKind,
        LandedChange,
        LandedFile,
        LandingState,
        LandingSummary,
        MAX_CHANGES_PER_LANDING,
        MAX_FILES_PER_LANDING,
        MAX_LANDINGS,
        OWNER,
        View,
        landed_diff_slot,
        landed_file_key,
        landing_selection_key,
    },
};
use heiko_ui_kit_rune::{
    diff::unified_diff,
    theme::{Theme, sp},
};
use heiko_ui_plugin::{tree::Node, vcs::ChangeInfo};
use heiko_ui_state::{
    route::Route,
    view::{Item, LandedCard, RepoLanding, RunView},
    workspace::{WorkspaceEvent, headless::HeadlessWorkspace},
};
use rune::{El, col, text};
use serde::Deserialize;
use serde_json::json;

use super::{canonical_digest as digest, display_capped as display};
use crate::state::RuneShellState;

const PLUGIN: &str = OWNER;
const UI_NAMESPACE: &str = "heiko-vcs-landed";
const DIFF_FETCH_PREFIX: &str = "landed-diff:";
const MAX_DIFF_BYTES: usize = 512 * 1024;
const MAX_DIFF_LINES: usize = 10_000;

/// Fetch cache key for one landed file's unified diff, pinned to the exact
/// `(repo_id, landing_id, landing_revision, path)` tuple.
pub(super) fn landed_diff_fetch_key(
    repo_id: &str,
    landing_id: &str,
    landing_revision: &str,
    path: &str,
) -> String {
    format!(
        "{DIFF_FETCH_PREFIX}{repo_id}:{landing_id}:{landing_revision}:{path}"
    )
}

fn selected_landing_ui_key(run_id: &str) -> String {
    format!("selected_landing:{run_id}")
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct MountedDiff {
    repo_id: String,
    landing_id: String,
    landing_revision: String,
    path: String,
}

/// Stable native mount table for expanded landed-file unified diffs so mount
/// identity survives layout switches between desktop and phone widths.
#[derive(Default)]
pub(super) struct LandedDiffMounts {
    by_slot: BTreeMap<String, MountId>,
    by_mount: BTreeMap<MountId, MountedDiff>,
}

impl LandedDiffMounts {
    pub(super) fn slot_mount(
        &mut self,
        slot: &str,
        repo_id: &str,
        landing_id: &str,
        landing_revision: &str,
        path: &str,
    ) -> MountId {
        let target = MountedDiff {
            repo_id: repo_id.to_owned(),
            landing_id: landing_id.to_owned(),
            landing_revision: landing_revision.to_owned(),
            path: path.to_owned(),
        };
        if let Some(&existing) = self.by_slot.get(slot) {
            if self.by_mount.get(&existing) == Some(&target) {
                return existing;
            }
            self.by_mount.insert(existing, target);
            return existing;
        }
        let id = MountId::allocate().expect("vcs landed diff mount");
        self.by_slot.insert(slot.to_owned(), id);
        self.by_mount.insert(id, target);
        id
    }

    pub(super) fn draw_mount(
        &self,
        mount: MountId,
        landed: &VcsLanded,
        theme: &Theme,
    ) -> Option<El> {
        let mounted = self.by_mount.get(&mount)?;
        let expected_selection =
            landing_selection_key(&mounted.repo_id, &mounted.landing_id);
        // Never render stale hunks from a previously selected landing.
        if landed.view.selected_landing.as_deref()
            != Some(expected_selection.as_str())
        {
            return None;
        }
        let summary = landed.view.landings.iter().find(|entry| {
            entry.repo_id == mounted.repo_id
                && entry.landing_id == mounted.landing_id
                && entry.landing_revision == mounted.landing_revision
                && entry.state == LandingState::Ready
        })?;
        let file = summary
            .files
            .iter()
            .find(|f| f.path == mounted.path && f.expanded)?;
        let content = landed.diffs.get(&(
            mounted.repo_id.clone(),
            mounted.landing_id.clone(),
            mounted.path.clone(),
        ));
        Some(draw_diff_content(mount, summary, file, content, theme))
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
enum DiffContent {
    Loading,
    Loaded(String),
    Binary,
    TooLarge,
    Unavailable(String),
}

#[derive(PartialEq)]
pub(super) struct VcsLanded {
    pub(super) run_id: RunId,
    pub(super) view: View,
    diffs: BTreeMap<(String, String, String), DiffContent>,
    inline_diff_keys: BTreeSet<(String, String, String)>,
}

#[derive(Debug, Default, Deserialize)]
struct VcsPluginState {
    #[serde(default)]
    landed: Vec<RawLanding>,
}

#[derive(Debug, Deserialize)]
struct RawLanding {
    repo_id: String,
    #[serde(default)]
    repo_name: Option<String>,
    #[serde(default)]
    run_id: Option<String>,
    landing_id: String,
    #[serde(default)]
    landing_revision: String,
    #[serde(default = "default_landing_state")]
    state: LandingState,
    #[serde(default)]
    unavailable_reason: Option<String>,
    #[serde(default)]
    change_count: Option<usize>,
    #[serde(default)]
    file_count: Option<usize>,
    #[serde(default)]
    changes: Vec<RawChange>,
    #[serde(default)]
    files: Vec<RawFile>,
    #[serde(default)]
    truncated: bool,
}

fn default_landing_state() -> LandingState {
    LandingState::Ready
}

#[derive(Debug, Deserialize)]
struct RawChange {
    change_id: String,
    #[serde(default)]
    short_id: Option<String>,
    #[serde(default)]
    first_line: Option<String>,
    #[serde(default)]
    description: Option<String>,
    #[serde(default)]
    is_tip: Option<bool>,
    #[serde(default)]
    conflict: bool,
    #[serde(default)]
    divergent: bool,
    #[serde(default)]
    empty: bool,
    #[serde(default)]
    bookmarks: Vec<String>,
}

#[derive(Debug, Deserialize)]
struct RawFile {
    path: String,
    #[serde(default = "default_file_kind")]
    kind: FileKind,
    #[serde(default)]
    added: usize,
    #[serde(default)]
    removed: usize,
    #[serde(default)]
    conflicted: bool,
    #[serde(default)]
    binary: bool,
    #[serde(default)]
    unified: Option<String>,
}

fn default_file_kind() -> FileKind {
    FileKind::Modified
}

fn short_change_id(id: &str) -> String {
    id.chars().take(8).collect()
}

fn first_description_line(text: &str) -> String {
    let line = text.lines().next().unwrap_or("").trim();
    if line.is_empty() {
        "(no description)".to_owned()
    } else {
        display(line, 180)
    }
}

fn map_change_info(info: &ChangeInfo, is_tip: bool) -> LandedChange {
    LandedChange {
        change_id: info.change_id.clone(),
        short_id: short_change_id(&info.change_id),
        first_line: first_description_line(&info.description),
        is_tip,
        conflict: info.conflict,
        divergent: info.divergent,
        empty: info.empty,
        bookmarks: info
            .bookmarks
            .iter()
            .take(8)
            .map(|b| display(b, 64))
            .collect(),
    }
}

fn extract_diff_text(node: &Node) -> Option<&str> {
    match node {
        Node::Diff { text, .. } | Node::Code { text, .. } => {
            Some(text.as_str())
        }
        Node::Stack { children } | Node::Row { children } => {
            children.iter().find_map(extract_diff_text)
        }
        _ => None,
    }
}

fn bounded_unified(text: &str) -> bool {
    if text.len() > MAX_DIFF_BYTES {
        return false;
    }
    text.lines().count() <= MAX_DIFF_LINES
}

fn resolve_repo_name(workspace: &HeadlessWorkspace, repo_id: &str) -> String {
    workspace
        .synced
        .catalog
        .repos
        .iter()
        .find(|repo| repo.id.0 == repo_id || repo.name == repo_id)
        .map(|repo| display(&repo.name, 120))
        .unwrap_or_else(|| display(repo_id, 120))
}

fn is_file_expanded(state: &RuneShellState, file_key: &str) -> bool {
    state
        .local_plugin_ui
        .get(UI_NAMESPACE)
        .and_then(|map| map.get(file_key))
        .and_then(serde_json::Value::as_bool)
        .unwrap_or(false)
}

fn read_selected_landing(
    state: &RuneShellState,
    run_id: &str,
) -> Option<String> {
    state
        .local_plugin_ui
        .get(UI_NAMESPACE)
        .and_then(|map| map.get(&selected_landing_ui_key(run_id)))
        .and_then(serde_json::Value::as_str)
        .map(str::to_owned)
}

fn resolve_diff_content(
    state: &RuneShellState,
    repo_id: &str,
    landing_id: &str,
    landing_revision: &str,
    path: &str,
    binary: bool,
    inline_unified: Option<&str>,
) -> DiffContent {
    if binary {
        return DiffContent::Binary;
    }
    if let Some(unified) = inline_unified {
        return if bounded_unified(unified) {
            DiffContent::Loaded(unified.to_owned())
        } else {
            DiffContent::TooLarge
        };
    }
    let fetch_key =
        landed_diff_fetch_key(repo_id, landing_id, landing_revision, path);
    if let Ok(cache) = state.fetched_trees.lock()
        && let Some(entry) = cache.get(&(PLUGIN.to_owned(), fetch_key))
    {
        return match entry {
            None => DiffContent::Loading,
            Some(Err(err)) => DiffContent::Unavailable(display(err, 240)),
            Some(Ok(node)) => match extract_diff_text(node) {
                Some(unified) if bounded_unified(unified) => {
                    DiffContent::Loaded(unified.to_owned())
                }
                Some(_) => DiffContent::TooLarge,
                None => DiffContent::Unavailable(
                    "Landed diff preview is unavailable for this file."
                        .to_owned(),
                ),
            },
        };
    }
    DiffContent::Loading
}

struct CollectedLanding {
    summary: LandingSummary,
    inline_diffs: BTreeMap<String, String>,
}

fn collect_from_plugin_state(
    state: &RuneShellState,
    workspace: &HeadlessWorkspace,
    run: &RunView,
) -> Vec<CollectedLanding> {
    let Some(raw_state) = run.plugin_states.get(PLUGIN) else {
        return Vec::new();
    };
    let Ok(parsed) =
        serde_json::from_value::<VcsPluginState>(raw_state.json().clone())
    else {
        return Vec::new();
    };

    let mut out = Vec::new();
    for raw in parsed.landed.into_iter().take(MAX_LANDINGS) {
        if raw.repo_id.is_empty() || raw.landing_id.is_empty() {
            continue;
        }
        let run_id = raw.run_id.unwrap_or_else(|| run.id.0.to_string());
        let repo_name = raw
            .repo_name
            .filter(|n| !n.is_empty())
            .map(|n| display(&n, 120))
            .unwrap_or_else(|| resolve_repo_name(workspace, &raw.repo_id));
        let total_changes = raw.change_count.unwrap_or(raw.changes.len());
        let total_files = raw.file_count.unwrap_or(raw.files.len());
        let truncated = raw.truncated
            || raw.changes.len() > MAX_CHANGES_PER_LANDING
            || raw.files.len() > MAX_FILES_PER_LANDING;

        let changes: Vec<LandedChange> = raw
            .changes
            .into_iter()
            .take(MAX_CHANGES_PER_LANDING)
            .enumerate()
            .map(|(idx, ch)| {
                let first_line = ch
                    .first_line
                    .or(ch.description)
                    .map(|d| first_description_line(&d))
                    .unwrap_or_else(|| "(no description)".to_owned());
                let short_id = ch
                    .short_id
                    .filter(|s| !s.is_empty())
                    .unwrap_or_else(|| short_change_id(&ch.change_id));
                LandedChange {
                    change_id: ch.change_id,
                    short_id,
                    first_line,
                    is_tip: ch.is_tip.unwrap_or(idx == 0),
                    conflict: ch.conflict,
                    divergent: ch.divergent,
                    empty: ch.empty,
                    bookmarks: ch
                        .bookmarks
                        .into_iter()
                        .take(8)
                        .map(|b| display(&b, 64))
                        .collect(),
                }
            })
            .collect();

        let mut inline_diffs = BTreeMap::new();
        let files: Vec<LandedFile> = if raw.state == LandingState::Ready {
            raw.files
                .into_iter()
                .take(MAX_FILES_PER_LANDING)
                .map(|file| {
                    let file_key = landed_file_key(
                        &raw.repo_id,
                        &run_id,
                        &raw.landing_id,
                        &file.path,
                    );
                    let expanded = is_file_expanded(state, &file_key);
                    if let Some(unified) = file.unified {
                        inline_diffs.insert(file.path.clone(), unified);
                    }
                    LandedFile {
                        file_key,
                        path: file.path,
                        kind: file.kind,
                        added: file.added,
                        removed: file.removed,
                        conflicted: file.conflicted,
                        binary: file.binary,
                        expanded,
                        diff_slot: None,
                    }
                })
                .collect()
        } else {
            Vec::new()
        };

        let landing_revision = if raw.landing_revision.is_empty() {
            digest((&raw.repo_id, &raw.landing_id, total_changes, total_files))
        } else {
            raw.landing_revision
        };
        let unavailable_reason = if raw.state == LandingState::Unavailable {
            raw.unavailable_reason
                .filter(|r| !r.trim().is_empty())
                .map(|r| display(&r, 240))
        } else {
            None
        };

        out.push(CollectedLanding {
            summary: LandingSummary {
                repo_id: raw.repo_id,
                repo_name,
                run_id,
                landing_id: raw.landing_id,
                landing_revision,
                state: raw.state,
                unavailable_reason,
                change_count: total_changes,
                file_count: total_files,
                changes,
                files,
                truncated,
            },
            inline_diffs,
        });
    }
    out
}

fn collect_from_landed_card(
    state: &RuneShellState,
    workspace: &HeadlessWorkspace,
    run: &RunView,
    card: &LandedCard,
    card_index: usize,
) -> CollectedLanding {
    let repo_id = run
        .repos
        .first()
        .map(|r| r.0.clone())
        .unwrap_or_else(|| "default".to_owned());
    let repo_name = resolve_repo_name(workspace, &repo_id);
    let landing_id = format!("card:{}:{card_index}", card.from.0);
    let run_id = run.id.0.to_string();
    let total_changes = card.changes.len();
    let truncated = total_changes > MAX_CHANGES_PER_LANDING
        || card.conflicts.len() > MAX_FILES_PER_LANDING;
    let landing_state = if total_changes == 0 {
        LandingState::Empty
    } else {
        LandingState::Ready
    };

    let changes: Vec<LandedChange> = card
        .changes
        .iter()
        .take(MAX_CHANGES_PER_LANDING)
        .enumerate()
        .map(|(idx, ch)| map_change_info(ch, idx == 0))
        .collect();

    let files: Vec<LandedFile> = if landing_state == LandingState::Ready {
        card.conflicts
            .iter()
            .take(MAX_FILES_PER_LANDING)
            .map(|path| {
                let file_key =
                    landed_file_key(&repo_id, &run_id, &landing_id, path);
                let expanded = is_file_expanded(state, &file_key);
                LandedFile {
                    file_key,
                    path: path.clone(),
                    kind: FileKind::Modified,
                    added: 0,
                    removed: 0,
                    conflicted: true,
                    binary: false,
                    expanded,
                    diff_slot: None,
                }
            })
            .collect()
    } else {
        Vec::new()
    };

    let tip_commit = card
        .changes
        .first()
        .map(|c| c.commit_id.as_str())
        .unwrap_or("");
    let landing_revision = if !tip_commit.is_empty() {
        tip_commit.to_owned()
    } else {
        digest((&repo_id, &landing_id, total_changes, &card.conflicts))
    };

    CollectedLanding {
        summary: LandingSummary {
            repo_id,
            repo_name,
            run_id,
            landing_id,
            landing_revision,
            state: landing_state,
            unavailable_reason: None,
            change_count: total_changes,
            file_count: files.len(),
            changes,
            files,
            truncated,
        },
        inline_diffs: BTreeMap::new(),
    }
}

fn collect_from_repo_landing(
    workspace: &HeadlessWorkspace,
    run: &RunView,
    entry: &RepoLanding,
) -> Option<CollectedLanding> {
    let (landing_state, unavailable_reason, change_count) =
        if let Some(err) = entry.failed.as_deref().filter(|e| !e.is_empty()) {
            (LandingState::Unavailable, Some(display(err, 240)), 0)
        } else if let Some(count) = entry.landed {
            if count == 0 {
                (LandingState::Empty, None, 0)
            } else {
                (LandingState::Ready, None, count)
            }
        } else {
            return None;
        };

    let repo_id = entry.repo.0.clone();
    let repo_name = resolve_repo_name(workspace, &repo_id);
    let landing_id = format!("repo-landing:{}", run.id.0);
    let head = run
        .heads
        .get(&repo_name)
        .or_else(|| run.heads.get(&repo_id))
        .cloned()
        .unwrap_or_else(|| {
            digest((&repo_id, &landing_id, landing_state, change_count))
        });

    Some(CollectedLanding {
        summary: LandingSummary {
            repo_id,
            repo_name,
            run_id: run.id.0.to_string(),
            landing_id,
            landing_revision: head,
            state: landing_state,
            unavailable_reason,
            change_count,
            file_count: 0,
            changes: Vec::new(),
            files: Vec::new(),
            truncated: false,
        },
        inline_diffs: BTreeMap::new(),
    })
}

impl VcsLanded {
    pub(super) fn capture(
        state: &RuneShellState,
        workspace: &HeadlessWorkspace,
    ) -> Option<Self> {
        let run_id = match workspace.route() {
            Route::Run(id) | Route::PullRequest(id) => id.clone(),
            _ => return None,
        };
        let run = workspace.synced.runs.iter().find(|r| r.id == run_id)?;

        let mut collected = Vec::new();
        let mut seen = BTreeSet::new();

        for item in collect_from_plugin_state(state, workspace, run) {
            let key = (
                item.summary.repo_id.clone(),
                item.summary.landing_id.clone(),
            );
            if seen.insert(key) {
                collected.push(item);
            }
        }

        for (idx, item) in run.items.iter().enumerate() {
            if collected.len() >= MAX_LANDINGS {
                break;
            }
            if let Item::Landed(card) = item {
                let entry =
                    collect_from_landed_card(state, workspace, run, card, idx);
                let key = (
                    entry.summary.repo_id.clone(),
                    entry.summary.landing_id.clone(),
                );
                if seen.insert(key) {
                    collected.push(entry);
                }
            }
        }

        for repo_landing in &run.landings {
            if collected.len() >= MAX_LANDINGS {
                break;
            }
            if let Some(entry) =
                collect_from_repo_landing(workspace, run, repo_landing)
            {
                let key = (
                    entry.summary.repo_id.clone(),
                    entry.summary.landing_id.clone(),
                );
                if seen.insert(key) {
                    collected.push(entry);
                }
            }
        }

        if collected.is_empty() {
            return None;
        }

        let stored_selection = read_selected_landing(state, run.id.0.as_ref());
        let selected_landing = stored_selection
            .filter(|sel| {
                collected.iter().any(|c| {
                    landing_selection_key(
                        &c.summary.repo_id,
                        &c.summary.landing_id,
                    ) == *sel
                })
            })
            .or_else(|| {
                collected.first().map(|c| {
                    landing_selection_key(
                        &c.summary.repo_id,
                        &c.summary.landing_id,
                    )
                })
            });

        let mut diffs = BTreeMap::new();
        let mut inline_diff_keys = BTreeSet::new();
        let mut landings = Vec::with_capacity(collected.len());

        for mut entry in collected {
            for path in entry.inline_diffs.keys() {
                inline_diff_keys.insert((
                    entry.summary.repo_id.clone(),
                    entry.summary.landing_id.clone(),
                    path.clone(),
                ));
            }
            let is_selected = selected_landing.as_deref()
                == Some(
                    landing_selection_key(
                        &entry.summary.repo_id,
                        &entry.summary.landing_id,
                    )
                    .as_str(),
                );
            if is_selected && entry.summary.state == LandingState::Ready {
                for file in &mut entry.summary.files {
                    if file.expanded {
                        let slot = landed_diff_slot(
                            &entry.summary.repo_id,
                            &entry.summary.landing_id,
                            &file.path,
                        );
                        file.diff_slot = Some(slot);
                        let content = resolve_diff_content(
                            state,
                            &entry.summary.repo_id,
                            &entry.summary.landing_id,
                            &entry.summary.landing_revision,
                            &file.path,
                            file.binary,
                            entry
                                .inline_diffs
                                .get(&file.path)
                                .map(String::as_str),
                        );
                        diffs.insert(
                            (
                                entry.summary.repo_id.clone(),
                                entry.summary.landing_id.clone(),
                                file.path.clone(),
                            ),
                            content,
                        );
                    }
                }
            }
            landings.push(entry.summary);
        }

        let diff_digest_keys: Vec<(&str, &str, &str, u8)> = diffs
            .iter()
            .map(|((r, l, p), c)| {
                let tag = match c {
                    DiffContent::Loading => 0,
                    DiffContent::Loaded(_) => 1,
                    DiffContent::Binary => 2,
                    DiffContent::TooLarge => 3,
                    DiffContent::Unavailable(_) => 4,
                };
                (r.as_str(), l.as_str(), p.as_str(), tag)
            })
            .collect();
        let revision = digest((
            run_id.0.as_ref(),
            &selected_landing,
            &landings,
            &diff_digest_keys,
        ));

        Some(Self {
            run_id,
            view: View {
                revision,
                owner: OWNER.to_owned(),
                selected_landing,
                landings,
            },
            diffs,
            inline_diff_keys,
        })
    }

    pub(super) fn mounts(
        &self,
        mounts: &mut LandedDiffMounts,
    ) -> BTreeMap<String, MountId> {
        let mut out = BTreeMap::new();
        let Some(selected) = self.view.selected_landing.as_deref() else {
            return out;
        };
        let Some(summary) = self.view.landings.iter().find(|entry| {
            landing_selection_key(&entry.repo_id, &entry.landing_id) == selected
        }) else {
            return out;
        };
        if summary.state != LandingState::Ready {
            return out;
        }
        for file in &summary.files {
            if file.expanded
                && let Some(slot) = file.diff_slot.as_deref()
            {
                let id = mounts.slot_mount(
                    slot,
                    &summary.repo_id,
                    &summary.landing_id,
                    &summary.landing_revision,
                    &file.path,
                );
                out.insert(slot.to_owned(), id);
            }
        }
        out
    }

    pub(super) fn admits(&self, binding: &Binding) -> bool {
        self.view.admits(binding)
    }

    pub(super) fn apply(self, state: &mut RuneShellState, binding: &Binding) {
        if !self.admits(binding) {
            return;
        }
        match &binding.action {
            Action::SelectLanding {
                repo_id,
                landing_id,
            } => {
                let key = selected_landing_ui_key(self.run_id.0.as_ref());
                let val = landing_selection_key(repo_id, landing_id);
                state
                    .local_plugin_ui
                    .entry(UI_NAMESPACE)
                    .or_default()
                    .insert(key, serde_json::Value::String(val));
            }
            Action::ToggleFile {
                repo_id,
                landing_id,
                path,
            } => {
                let Some(summary) = self.view.landings.iter().find(|entry| {
                    entry.repo_id == *repo_id
                        && entry.landing_id == *landing_id
                        && entry.state == LandingState::Ready
                }) else {
                    return;
                };
                let Some(file) =
                    summary.files.iter().find(|file| file.path == *path)
                else {
                    return;
                };
                let next_expanded = !file.expanded;
                let ui_map =
                    state.local_plugin_ui.entry(UI_NAMESPACE).or_default();
                if next_expanded {
                    ui_map.insert(
                        file.file_key.clone(),
                        serde_json::Value::Bool(true),
                    );
                } else {
                    ui_map.remove(&file.file_key);
                }

                // If expanding a non-binary file without an inline or cached
                // diff for this exact landing revision, request a read-only
                // plugin fetch.
                if next_expanded && !file.binary {
                    let diff_key = (
                        summary.repo_id.clone(),
                        summary.landing_id.clone(),
                        file.path.clone(),
                    );
                    let already_loaded =
                        self.inline_diff_keys.contains(&diff_key)
                            || matches!(
                                self.diffs.get(&diff_key),
                                Some(DiffContent::Loaded(_))
                            );
                    if !already_loaded {
                        let fetch_key = landed_diff_fetch_key(
                            &summary.repo_id,
                            &summary.landing_id,
                            &summary.landing_revision,
                            &file.path,
                        );
                        let should_fetch =
                            state.fetched_trees.lock().ok().is_some_and(
                                |mut cache| {
                                    let cache_key =
                                        (PLUGIN.to_owned(), fetch_key.clone());
                                    if cache.contains_key(&cache_key) {
                                        false
                                    } else {
                                        cache.insert(cache_key, None);
                                        true
                                    }
                                },
                            );
                        if should_fetch {
                            state.pending_workspace_events.push(
                                WorkspaceEvent::PluginFetch {
                                    plugin: PLUGIN.to_owned(),
                                    key: fetch_key,
                                    action: json!({
                                        "act": "landed_diff",
                                        "repo_id": summary.repo_id,
                                        "landing_id": summary.landing_id,
                                        "landing_revision": summary.landing_revision,
                                        "path": file.path,
                                    }),
                                },
                            );
                        }
                    }
                }
            }
        }
    }
}

fn draw_diff_content(
    mount: MountId,
    summary: &LandingSummary,
    file: &LandedFile,
    content: Option<&DiffContent>,
    theme: &Theme,
) -> El {
    let key = format!("native-vcs-landed-diff-{:?}", mount);
    let label = format!("Landed diff for {}/{}", summary.repo_id, file.path);
    match content {
        Some(DiffContent::Loaded(unified)) => col()
            .key(key)
            .role("region")
            .label(label)
            .focusable(true)
            .selection_group(true)
            .w_full()
            .min_w(0.0)
            .max_h(sp(96.0))
            .scroll(Default::default())
            .child(unified_diff(unified, Some(&file.path), theme)),
        Some(DiffContent::Binary) => text("Binary file diff is unavailable.")
            .key(key)
            .wrap_anywhere(),
        Some(DiffContent::TooLarge) => {
            text("The landed diff is too large to show here.")
                .key(key)
                .wrap_anywhere()
        }
        Some(DiffContent::Unavailable(reason)) => {
            text(reason.clone()).key(key).wrap_anywhere()
        }
        None | Some(DiffContent::Loading) => {
            text("Loading landed diff…").key(key).wrap_anywhere()
        }
    }
}

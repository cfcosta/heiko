//! Plugin-owned `ClientSurface` for `vcs_landed` (ADR 0089).

use std::{
    collections::{BTreeMap, BTreeSet, hash_map::DefaultHasher},
    hash::{Hash, Hasher},
};

use heiko_agent::tool::RunId;
use heiko_ui_plugin::{
    client_surface::{
        ClientActionHost,
        ClientSurface,
        ClientSurfaceHost,
        ClientSurfaceOutput,
        FetchedTreeState,
        MountedNativeSlot,
        NativeSlot,
        SurfaceLandedCard,
        SurfaceRepoLanding,
        SurfaceRoute,
        SurfaceRun,
        display_capped as display,
        first_line,
    },
    tree::Node,
    vcs::ChangeInfo,
};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use super::NAME as OWNER;
use crate::ChangeKind;

const UI_NAMESPACE: &str = "heiko-vcs-landed";
const DIFF_SLOT_PREFIX: &str = "native/vcs-landed-diff/";
const DIFF_FETCH_PREFIX: &str = "landed-diff:";
const MAX_LANDINGS: usize = 32;
const MAX_CHANGES_PER_LANDING: usize = 64;
const MAX_FILES_PER_LANDING: usize = 128;
const MAX_DIFF_BYTES: usize = 512 * 1024;
const MAX_DIFF_LINES: usize = 10_000;

/// Client surface projecting `window.state.vcs_landed` and its native diff slots.
#[derive(Debug, Clone, Copy, Default)]
pub struct VcsLandedSurface;

fn landed_file_key(repo: &str, run: &str, landing: &str, path: &str) -> String {
    format!("landed:{repo}:{run}:{landing}:{path}")
}

fn landing_selection_key(repo_id: &str, landing_id: &str) -> String {
    format!("landed:{repo_id}:{landing_id}")
}

fn landed_diff_fetch_key(
    repo_id: &str,
    landing_id: &str,
    landing_revision: &str,
    path: &str,
) -> String {
    format!(
        "{DIFF_FETCH_PREFIX}{repo_id}:{landing_id}:{landing_revision}:{path}"
    )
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

fn local_ui_bool(
    host: &dyn ClientSurfaceHost,
    namespace: &str,
    key: &str,
) -> bool {
    host.local_ui_raw(namespace, key)
        .and_then(|v| v.as_bool())
        .unwrap_or(false)
}

fn local_ui_str(
    host: &dyn ClientSurfaceHost,
    namespace: &str,
    key: &str,
) -> Option<String> {
    host.local_ui_raw(namespace, key)
        .and_then(|v| v.as_str().map(str::to_owned))
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
enum LandingState {
    Ready,
    Empty,
    Unavailable,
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
    kind: ChangeKind,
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

fn default_file_kind() -> ChangeKind {
    ChangeKind::Modified
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
struct LandedChange {
    change_id: String,
    short_id: String,
    first_line: String,
    is_tip: bool,
    conflict: bool,
    divergent: bool,
    empty: bool,
    bookmarks: Vec<String>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
struct LandedFile {
    file_key: String,
    path: String,
    kind: ChangeKind,
    added: usize,
    removed: usize,
    conflicted: bool,
    binary: bool,
    expanded: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    diff_slot: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
struct LandingSummary {
    repo_id: String,
    repo_name: String,
    run_id: String,
    landing_id: String,
    landing_revision: String,
    state: LandingState,
    #[serde(skip_serializing_if = "Option::is_none")]
    unavailable_reason: Option<String>,
    change_count: usize,
    file_count: usize,
    changes: Vec<LandedChange>,
    files: Vec<LandedFile>,
    truncated: bool,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
struct View {
    owner: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    selected_landing: Option<String>,
    landings: Vec<LandingSummary>,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
enum VcsLandedDispatch {
    VcsLandedSelect {
        repo_id: String,
        landing_id: String,
    },
    VcsLandedToggleFile {
        repo_id: String,
        landing_id: String,
        path: String,
    },
}

#[derive(Clone, Debug, PartialEq, Eq)]
enum DiffContent {
    Loading,
    Loaded(String),
    Binary,
    TooLarge,
    Unavailable(String),
}

struct CapturedLanded {
    run_id: RunId,
    view: View,
    slots: Vec<MountedNativeSlot>,
    diffs: BTreeMap<(String, String, String), DiffContent>,
    inline_diff_keys: BTreeSet<(String, String, String)>,
}

impl CapturedLanded {
    fn is_diff_loaded(
        &self,
        repo_id: &str,
        landing_id: &str,
        path: &str,
    ) -> bool {
        let key = (repo_id.to_owned(), landing_id.to_owned(), path.to_owned());
        self.inline_diff_keys.contains(&key)
            || matches!(self.diffs.get(&key), Some(DiffContent::Loaded(_)))
    }
}

fn map_change_info(info: &ChangeInfo, is_tip: bool) -> LandedChange {
    LandedChange {
        change_id: info.change_id.clone(),
        short_id: short_change_id(&info.change_id),
        first_line: first_line_or(&info.description, 180, "(no description)"),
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

fn extract_plan_diff_text_json(value: &Value) -> Option<String> {
    match value.get("piece").and_then(Value::as_str)? {
        "styled" => extract_plan_diff_text_json(value.get("content")?),
        "code" => value.get("text").and_then(Value::as_str).map(str::to_owned),
        "stack" | "row" => value
            .get("children")
            .and_then(Value::as_array)?
            .iter()
            .find_map(extract_plan_diff_text_json),
        _ => None,
    }
}

fn extract_diff_text(node: &Node) -> Option<String> {
    let value = serde_json::to_value(node).ok()?;
    if value.get("tree").and_then(Value::as_str) != Some("plan") {
        return None;
    }
    extract_plan_diff_text_json(value.get("root")?)
}

fn bounded_unified(text: &str) -> bool {
    text.len() <= MAX_DIFF_BYTES && text.lines().count() <= MAX_DIFF_LINES
}

fn resolve_repo_name(host: &dyn ClientSurfaceHost, repo_id: &str) -> String {
    display(&host.resolve_repo_name(repo_id), 120)
}

fn resolve_diff_content(
    host: &dyn ClientSurfaceHost,
    fetch_key: &str,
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
    match host.fetched_tree(OWNER, fetch_key) {
        None | Some(FetchedTreeState::Pending) => DiffContent::Loading,
        Some(FetchedTreeState::Failed(err)) => {
            DiffContent::Unavailable(display(&err, 240))
        }
        Some(FetchedTreeState::Loaded(node)) => {
            match extract_diff_text(&node) {
                Some(u) if bounded_unified(&u) => DiffContent::Loaded(u),
                Some(_) => DiffContent::TooLarge,
                None => DiffContent::Unavailable(
                    "Landed diff preview is unavailable for this file."
                        .to_owned(),
                ),
            }
        }
    }
}

struct CollectedLanding {
    summary: LandingSummary,
    inline_diffs: BTreeMap<String, String>,
}

fn collect_from_plugin_state(
    host: &dyn ClientSurfaceHost,
    run: &SurfaceRun,
) -> Vec<CollectedLanding> {
    let Some(parsed) = run.plugin_states.get(OWNER).and_then(|raw| {
        serde_json::from_value::<VcsPluginState>(raw.clone()).ok()
    }) else {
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
            .unwrap_or_else(|| resolve_repo_name(host, &raw.repo_id));
        let total_changes = raw.change_count.unwrap_or(raw.changes.len());
        let total_files = raw.file_count.unwrap_or(raw.files.len());
        let truncated = raw.truncated
            || raw.changes.len() > MAX_CHANGES_PER_LANDING
            || raw.files.len() > MAX_FILES_PER_LANDING;

        let changes = raw
            .changes
            .into_iter()
            .take(MAX_CHANGES_PER_LANDING)
            .enumerate()
            .map(|(idx, ch)| LandedChange {
                short_id: ch
                    .short_id
                    .filter(|s| !s.is_empty())
                    .unwrap_or_else(|| short_change_id(&ch.change_id)),
                first_line: ch
                    .first_line
                    .or(ch.description)
                    .map(|d| first_line_or(&d, 180, "(no description)"))
                    .unwrap_or_else(|| "(no description)".to_owned()),
                change_id: ch.change_id,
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
            })
            .collect();

        let mut inline_diffs = BTreeMap::new();
        let files = if raw.state == LandingState::Ready {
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
                    if let Some(u) = file.unified {
                        inline_diffs.insert(file.path.clone(), u);
                    }
                    let expanded = local_ui_bool(host, UI_NAMESPACE, &file_key);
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
            hash_digest((
                &raw.repo_id,
                &raw.landing_id,
                total_changes,
                total_files,
            ))
        } else {
            raw.landing_revision
        };
        let unavailable_reason = (raw.state == LandingState::Unavailable)
            .then_some(raw.unavailable_reason)
            .flatten()
            .filter(|r| !r.trim().is_empty())
            .map(|r| display(&r, 240));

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
    host: &dyn ClientSurfaceHost,
    run: &SurfaceRun,
    card: &SurfaceLandedCard,
    card_index: usize,
) -> CollectedLanding {
    let repo_id = run
        .repo_ids
        .first()
        .map(|r| r.0.clone())
        .unwrap_or_else(|| "default".to_owned());
    let repo_name = resolve_repo_name(host, &repo_id);
    let landing_id = format!("card:{}:{card_index}", card.from.0);
    let run_id = run.id.0.to_string();
    let total_changes = card.changes.len();
    let landing_state = if total_changes == 0 {
        LandingState::Empty
    } else {
        LandingState::Ready
    };

    let changes = card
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
                let expanded = local_ui_bool(host, UI_NAMESPACE, &file_key);
                LandedFile {
                    file_key,
                    path: path.clone(),
                    kind: ChangeKind::Modified,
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

    let landing_revision = card
        .changes
        .first()
        .map(|c| c.commit_id.as_str())
        .filter(|s| !s.is_empty())
        .map(str::to_owned)
        .unwrap_or_else(|| {
            hash_digest((&repo_id, &landing_id, total_changes, &card.conflicts))
        });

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
            truncated: total_changes > MAX_CHANGES_PER_LANDING
                || card.conflicts.len() > MAX_FILES_PER_LANDING,
        },
        inline_diffs: BTreeMap::new(),
    }
}

fn collect_from_repo_landing(
    host: &dyn ClientSurfaceHost,
    run: &SurfaceRun,
    entry: &SurfaceRepoLanding,
) -> Option<CollectedLanding> {
    let (landing_state, unavailable_reason, change_count) =
        if let Some(err) = entry.failed.as_deref().filter(|e| !e.is_empty()) {
            (LandingState::Unavailable, Some(display(err, 240)), 0)
        } else {
            let count = entry.landed?;
            let st = if count == 0 {
                LandingState::Empty
            } else {
                LandingState::Ready
            };
            (st, None, count)
        };

    let repo_id = entry.repo.0.clone();
    let repo_name = resolve_repo_name(host, &repo_id);
    let landing_id = format!("repo-landing:{}", run.id.0);
    let state_tag = match landing_state {
        LandingState::Ready => "ready",
        LandingState::Empty => "empty",
        LandingState::Unavailable => "unavailable",
    };
    let landing_revision = run
        .heads
        .get(&repo_name)
        .or_else(|| run.heads.get(&repo_id))
        .cloned()
        .unwrap_or_else(|| {
            hash_digest((&repo_id, &landing_id, state_tag, change_count))
        });

    Some(CollectedLanding {
        summary: LandingSummary {
            repo_id,
            repo_name,
            run_id: run.id.0.to_string(),
            landing_id,
            landing_revision,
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

fn capture_landed(host: &dyn ClientSurfaceHost) -> Option<CapturedLanded> {
    let run_id = match host.route() {
        SurfaceRoute::Run(id) | SurfaceRoute::PullRequest(id) => id,
        _ => return None,
    };
    let run = host.run(&run_id)?;

    let mut collected = Vec::new();
    let mut seen = BTreeSet::new();
    let mut push_unique = |entry: CollectedLanding| {
        let key = (
            entry.summary.repo_id.clone(),
            entry.summary.landing_id.clone(),
        );
        if collected.len() < MAX_LANDINGS && seen.insert(key) {
            collected.push(entry);
        }
    };

    for item in collect_from_plugin_state(host, &run) {
        push_unique(item);
    }
    for (idx, card) in run.landed_cards.iter().enumerate() {
        push_unique(collect_from_landed_card(host, &run, card, idx));
    }
    for repo_landing in &run.repo_landings {
        if let Some(entry) = collect_from_repo_landing(host, &run, repo_landing)
        {
            push_unique(entry);
        }
    }
    if collected.is_empty() {
        return None;
    }

    let sel_key = |c: &CollectedLanding| {
        landing_selection_key(&c.summary.repo_id, &c.summary.landing_id)
    };
    let selected_landing = local_ui_str(
        host,
        UI_NAMESPACE,
        &format!("selected_landing:{}", run.id.0),
    )
    .filter(|sel| collected.iter().any(|c| sel_key(c) == *sel))
    .or_else(|| collected.first().map(sel_key));

    let mut diffs = BTreeMap::new();
    let mut inline_diff_keys = BTreeSet::new();
    let mut landings = Vec::with_capacity(collected.len());
    let mut slots = Vec::new();

    for mut entry in collected {
        let repo = entry.summary.repo_id.clone();
        let lid = entry.summary.landing_id.clone();
        for path in entry.inline_diffs.keys() {
            inline_diff_keys.insert((repo.clone(), lid.clone(), path.clone()));
        }
        let is_selected = selected_landing.as_deref()
            == Some(landing_selection_key(&repo, &lid).as_str());
        if is_selected && entry.summary.state == LandingState::Ready {
            let rev = entry.summary.landing_revision.clone();
            for file in &mut entry.summary.files {
                if file.expanded {
                    let slot =
                        format!("{DIFF_SLOT_PREFIX}{repo}/{lid}/{}", file.path);
                    file.diff_slot = Some(slot.clone());
                    let inline =
                        entry.inline_diffs.get(&file.path).map(String::as_str);
                    let fk =
                        landed_diff_fetch_key(&repo, &lid, &rev, &file.path);
                    let content =
                        resolve_diff_content(host, &fk, file.binary, inline);
                    if let DiffContent::Loaded(unified) = &content {
                        let content_digest = hash_digest((
                            &repo, &lid, &rev, &file.path, unified,
                        ));
                        let dom_key = format!(
                            "native-vcs-landed-diff-{}",
                            &content_digest[..content_digest.len().min(12)]
                        );
                        let mount_key = format!(
                            "{repo}\u{1f}{lid}\u{1f}{rev}\u{1f}{}",
                            file.path
                        );
                        slots.push(MountedNativeSlot::new(
                            slot,
                            mount_key,
                            NativeSlot::Diff {
                                dom_key,
                                label: format!(
                                    "Landed diff for {repo}/{}",
                                    file.path
                                ),
                                path: file.path.clone(),
                                unified: unified.clone(),
                                horizontal_scroll: true,
                            },
                        ));
                    }
                    diffs.insert(
                        (repo.clone(), lid.clone(), file.path.clone()),
                        content,
                    );
                }
            }
        }
        landings.push(entry.summary);
    }

    Some(CapturedLanded {
        run_id,
        view: View {
            owner: OWNER.to_owned(),
            selected_landing,
            landings,
        },
        slots,
        diffs,
        inline_diff_keys,
    })
}

fn toggle_vcs_landed_file(
    host: &mut dyn ClientActionHost,
    repo_id: &str,
    landing_id: &str,
    path: &str,
) {
    if repo_id.is_empty() || landing_id.is_empty() || path.is_empty() {
        return;
    }
    let Some(live) = capture_landed(host) else {
        return;
    };
    let Some(summary) = live.view.landings.iter().find(|e| {
        e.repo_id == repo_id
            && e.landing_id == landing_id
            && e.state == LandingState::Ready
    }) else {
        return;
    };
    let Some(file) = summary.files.iter().find(|f| f.path == path) else {
        return;
    };
    let next_expanded = !file.expanded;
    if next_expanded {
        host.local_ui_set_raw(UI_NAMESPACE, &file.file_key, Value::Bool(true));
    } else {
        host.local_ui_remove(UI_NAMESPACE, &file.file_key);
    }
    if next_expanded
        && !file.binary
        && !live.is_diff_loaded(
            &summary.repo_id,
            &summary.landing_id,
            &file.path,
        )
    {
        let fetch_key = landed_diff_fetch_key(
            &summary.repo_id,
            &summary.landing_id,
            &summary.landing_revision,
            &file.path,
        );
        host.request_fetched_tree(
            OWNER,
            fetch_key,
            json!({
                "act": "landed_diff",
                "repo_id": summary.repo_id,
                "landing_id": summary.landing_id,
                "landing_revision": summary.landing_revision,
                "path": file.path,
            }),
        );
    }
}

impl ClientSurface for VcsLandedSurface {
    fn key(&self) -> &'static str {
        "vcs_landed"
    }

    fn capture(
        &self,
        host: &dyn ClientSurfaceHost,
    ) -> Option<ClientSurfaceOutput> {
        let captured = capture_landed(host)?;
        let encoded = serde_json::to_value(captured.view).ok()?;
        Some(ClientSurfaceOutput::with_slots(encoded, captured.slots))
    }

    fn dispatch(
        &self,
        kind: &str,
        payload: &Value,
        host: &mut dyn ClientActionHost,
    ) -> bool {
        if !matches!(kind, "vcs_landed_select" | "vcs_landed_toggle_file") {
            return false;
        }
        let Ok(event) =
            serde_json::from_value::<VcsLandedDispatch>(payload.clone())
        else {
            return false;
        };

        match event {
            VcsLandedDispatch::VcsLandedSelect {
                repo_id,
                landing_id,
            } => {
                if !repo_id.is_empty()
                    && !landing_id.is_empty()
                    && let Some(live) = capture_landed(host)
                    && live.view.landings.iter().any(|e| {
                        e.repo_id == repo_id && e.landing_id == landing_id
                    })
                {
                    host.local_ui_set_raw(
                        UI_NAMESPACE,
                        &format!("selected_landing:{}", live.run_id.0),
                        Value::String(landing_selection_key(
                            &repo_id,
                            &landing_id,
                        )),
                    );
                }
            }
            VcsLandedDispatch::VcsLandedToggleFile {
                repo_id,
                landing_id,
                path,
            } => toggle_vcs_landed_file(host, &repo_id, &landing_id, &path),
        }

        true
    }
}

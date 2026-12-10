//! Host-side orchestration for each project's always-on megamerge workspace
//! (`docs/decisions/0078-always-on-project-megamerge-workspace.md`).
//!
//! Coordinates per-project serialized refreshes, sorted multi-repository lock
//! acquisition, bounded `ProjectWorkspaceSnapshot` construction, debounced
//! zero-dependency filesystem watching of external editor/terminal saves,
//! atomic multi-repo `Move to run` routing (with mid-turn queuing and collision
//! return to `@`), `Start new run` extraction with sibling-dependency detection,
//! safe `Update from main`, detach-before-abandon cleanup, and integration-
//! scoped `Resolve with agent`.

use std::{
    collections::{BTreeMap, BTreeSet, HashMap, HashSet},
    path::{Path, PathBuf},
    sync::{
        Arc,
        Mutex,
        atomic::{AtomicBool, AtomicU64, Ordering},
    },
    time::{Duration, UNIX_EPOCH},
};

use async_trait::async_trait;
use heiko_agent::{agent::Input, tool::RunId};
use heiko_ai::message::{Message, UserContent, UserMessage};
use heiko_store::{
    AgentCost,
    Backend,
    Entry,
    NewRun,
    PluginCost,
    RunKind,
    RunRecord,
    Status,
    Store,
    Table,
    TurnUsage,
};
use heiko_ui_data::diff::{FileDiff as UiFileDiff, Hunk, parse_files};
use heiko_ui_plugin::{
    HOST_RECORD,
    HostRecord,
    ProjectId,
    RepoId,
    Services,
    services::names,
    vcs::{
        ExtractToRunOutcome,
        FileDiff as VcsFileDiff,
        Link,
        MegamergeStatus,
        MoveToRunOutcome,
        MoveToRunPreflight,
        Repository,
        RunWorkspace,
        WORKSPACE_PLUGIN,
    },
};
use heiko_ui_state::{
    project_workspace::{
        ProjectWorkspaceCombinedFile,
        ProjectWorkspaceConflict,
        ProjectWorkspaceDirtyFile,
        ProjectWorkspaceRun,
        ProjectWorkspaceSnapshot,
        QueuedWorkspaceRoute,
        WorkspaceDependencyBlock,
        WorkspaceOriginSync,
        WorkspaceRunStatus,
    },
    view::{HEIKO_MESSAGE_RECORD, Origin, RunView},
};

use super::*;

/// Maximum number of hunk lines included in an inline conflict or dirty
/// [`UiFileDiff`] carried inside [`ProjectWorkspaceSnapshot`] so CBOR wire
/// replication to `heiko-phone` stays bounded (ADR 0078 §6).
const MAX_INLINE_DIFF_LINES: usize = 200;

/// Debounce quiet window applied by the active-project filesystem watcher
/// before snapshotting external editor/terminal saves (ADR 0078 §3).
const WATCHER_DEBOUNCE: Duration = Duration::from_millis(300);

/// Directory names skipped at `read_dir` entry time by the project workspace
/// fingerprint scanner so build/VCS churn never wakes the megamerge worker.
const IGNORED_WATCH_DIRS: &[&str] = &[
    ".jj",
    ".git",
    "target",
    "node_modules",
    ".direnv",
    ".venv",
    "dist",
    "build",
    "__pycache__",
];

/// Per-project in-memory orchestration state owned by [`Host`].
///
/// Lock hierarchy: `ProjectState::op_lock` -> `Host::lock_repos_sorted` ->
/// short synchronous locks (`catalog_state`, `run_table`, `ProjectState`
/// inner `Mutex`es, never held across `.await`).
#[derive(Default)]
pub(crate) struct ProjectState {
    /// Serializes megamerge refreshes, snapshots, routing, extraction, and
    /// main updates for this project.
    pub(crate) op_lock: tokio::sync::Mutex<()>,
    /// Coalescing dirty request counter bumped by [`ProjectState::mark_dirty`].
    pub(crate) wanted_seq: AtomicU64,
    /// Last `wanted_seq` value completed by a refresh or snapshot.
    pub(crate) done_seq: AtomicU64,
    /// Strictly monotonic snapshot revision emitted to UI reducers.
    pub(crate) revision: AtomicU64,
    /// Cancellable `Move to run` request waiting for an active target run's
    /// turn to settle.
    pub(crate) queued_route: Mutex<Option<QueuedWorkspaceRoute>>,
    /// Active sibling-dependency prompt surfaced by `Start new run`.
    pub(crate) dependency_block: Mutex<Option<WorkspaceDependencyBlock>>,
    /// Idle included runs that conflicted with `main` on the latest
    /// `Update from main`.
    pub(crate) main_conflicted_runs: Mutex<Vec<(RunId, Vec<String>)>>,
    /// Whether an integration-scoped conflict resolution agent turn is running.
    pub(crate) resolving_with_agent: AtomicBool,
    /// Latest user-facing notice shown on the Workspace screen.
    pub(crate) last_notice: Mutex<Option<String>>,
    /// Latest authoritative snapshot built for this project.
    pub(crate) last_snapshot: Mutex<Option<ProjectWorkspaceSnapshot>>,
    /// Baseline filesystem tree fingerprint captured after the latest host
    /// checkout or watcher snapshot so host checkouts do not self-trigger.
    pub(crate) last_disk_fingerprint: Mutex<Option<u64>>,
    /// Latest FIFO-ordered desired exclusion state recorded synchronously by the
    /// host event loop before spawning async SQLite/refresh jobs.
    pub(crate) desired_excluded: Mutex<HashMap<RunId, bool>>,
}

impl ProjectState {
    pub(crate) fn mark_dirty(&self) {
        self.wanted_seq.fetch_add(1, Ordering::SeqCst);
    }

    pub(crate) fn is_dirty(&self) -> bool {
        self.wanted_seq.load(Ordering::SeqCst)
            != self.done_seq.load(Ordering::SeqCst)
    }

    fn next_revision(&self) -> u64 {
        self.revision.fetch_add(1, Ordering::SeqCst) + 1
    }
}

#[derive(Clone)]
struct ListedProjectRepo {
    id: RepoId,
    name: String,
    slot: RepoSlot,
    mm_dir: PathBuf,
}

#[derive(Clone)]
struct OpenRootRunMeta {
    run: RunId,
    title: String,
    excluded: bool,
    running: bool,
    in_review: bool,
}

/// Computes a deterministic 64-bit FNV-1a tree fingerprint over all non-ignored
/// entries inside `<workspace_root>/<repo_name>/` for `repo_names`.
pub(crate) fn compute_project_workspace_fingerprint(
    workspace_root: &Path,
    repo_names: &[String],
) -> u64 {
    const FNV_OFFSET: u64 = 0xcbf2_9ce4_8422_2325;
    const FNV_PRIME: u64 = 0x0100_0000_01b3;

    fn hash_bytes(hash: &mut u64, bytes: &[u8]) {
        for &byte in bytes {
            *hash ^= u64::from(byte);
            *hash = hash.wrapping_mul(FNV_PRIME);
        }
    }

    fn hash_u64(hash: &mut u64, val: u64) {
        hash_bytes(hash, &val.to_le_bytes());
    }

    fn walk_dir(
        base: &Path,
        dir: &Path,
        out: &mut Vec<(String, u8, u64, u128)>,
    ) {
        let Ok(read_dir) = std::fs::read_dir(dir) else {
            return;
        };
        let mut entries: Vec<_> = read_dir.flatten().collect();
        entries.sort_by_key(|e| e.file_name());
        for entry in entries {
            let file_name = entry.file_name();
            let name_str = file_name.to_string_lossy();
            let Ok(ft) = entry.file_type() else {
                continue;
            };
            if ft.is_dir() && IGNORED_WATCH_DIRS.contains(&name_str.as_ref()) {
                continue;
            }
            let path = entry.path();
            let rel = path
                .strip_prefix(base)
                .unwrap_or(&path)
                .to_string_lossy()
                .into_owned();
            if ft.is_dir() {
                out.push((rel, 1, 0, 0));
                walk_dir(base, &path, out);
            } else if ft.is_symlink() {
                let target_len = std::fs::read_link(&path)
                    .map(|t| t.as_os_str().len() as u64)
                    .unwrap_or(0);
                out.push((rel, 2, target_len, 0));
            } else if let Ok(meta) = entry.metadata() {
                let mtime_nanos = meta
                    .modified()
                    .ok()
                    .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
                    .map_or(0, |d| d.as_nanos());
                out.push((rel, 0, meta.len(), mtime_nanos));
            }
        }
    }

    let mut hash = FNV_OFFSET;
    let mut sorted_repos = repo_names.to_vec();
    sorted_repos.sort();
    for repo in sorted_repos {
        let repo_dir = workspace_root.join(&repo);
        hash_bytes(&mut hash, repo.as_bytes());
        hash_bytes(&mut hash, &[0xff]);
        if !repo_dir.exists() {
            hash_bytes(&mut hash, &[0x00]);
            continue;
        }
        let mut items = Vec::new();
        walk_dir(&repo_dir, &repo_dir, &mut items);
        for (rel, kind, len, mtime) in items {
            hash_bytes(&mut hash, rel.as_bytes());
            hash_bytes(&mut hash, &[0x00, kind]);
            hash_u64(&mut hash, len);
            hash_bytes(&mut hash, &mtime.to_le_bytes());
        }
    }
    hash
}

fn convert_vcs_diff(
    vcs_diff: &VcsFileDiff,
    cap_lines: Option<usize>,
) -> UiFileDiff {
    let parsed = parse_files(&vcs_diff.text);
    let mut ui = parsed.into_iter().next().unwrap_or_else(|| UiFileDiff {
        path: vcs_diff.path.clone(),
        kind: vcs_diff.kind,
        hunks: Vec::new(),
        added: vcs_diff.added,
        removed: vcs_diff.removed,
        binary: vcs_diff.text.contains("Binary files "),
    });
    ui.path = vcs_diff.path.clone();
    ui.kind = vcs_diff.kind;
    ui.added = vcs_diff.added;
    ui.removed = vcs_diff.removed;
    if let Some(limit) = cap_lines {
        let mut remaining = limit;
        let mut capped: Vec<Hunk> = Vec::new();
        for mut hunk in ui.hunks {
            if remaining == 0 {
                break;
            }
            if hunk.lines.len() > remaining {
                hunk.lines.truncate(remaining);
            }
            remaining = remaining.saturating_sub(hunk.lines.len());
            capped.push(hunk);
        }
        ui.hunks = capped;
    }
    ui
}

fn fallback_commit_title(raw_title: &str, paths: &[String]) -> String {
    let trimmed = raw_title
        .trim()
        .chars()
        .filter(|&c| c != '\n' && c != '\r')
        .collect::<String>();
    if !trimmed.is_empty() {
        return trimmed;
    }
    match paths {
        [] => "chore(workspace): route workspace changes".to_owned(),
        [only] => {
            let name = Path::new(only)
                .file_name()
                .map(|n| n.to_string_lossy().into_owned())
                .unwrap_or_else(|| only.clone());
            format!("chore(workspace): update {name}")
        }
        [first, rest @ ..] => {
            let name = Path::new(first)
                .file_name()
                .map(|n| n.to_string_lossy().into_owned())
                .unwrap_or_else(|| first.clone());
            format!("chore(workspace): update {name} and {} more", rest.len())
        }
    }
}

fn sanitize_code_workspace_slug(name: &str) -> String {
    let mut slug: String = name
        .chars()
        .map(|ch| {
            if ch.is_ascii_alphanumeric() || ch == '-' || ch == '_' {
                ch.to_ascii_lowercase()
            } else {
                '-'
            }
        })
        .collect();
    while slug.contains("--") {
        slug = slug.replace("--", "-");
    }
    let trimmed = slug.trim_matches('-');
    if trimmed.is_empty() {
        "project".to_owned()
    } else {
        trimmed.to_owned()
    }
}

/// Minimal in-memory [`Backend`] used exclusively for ephemeral integration-
/// scoped conflict-resolution turns so they never touch or add rows to the
/// persistent `runs.db` store.
#[derive(Default, Debug)]
struct EphemeralResolveBackend {
    runs: Mutex<HashMap<String, RunRecord>>,
    entries: Mutex<HashMap<String, Vec<(i64, Entry)>>>,
}

#[async_trait]
impl Backend for EphemeralResolveBackend {
    async fn query(
        &self,
        _sql: &str,
        _limit: usize,
    ) -> heiko_store::Result<Table> {
        Ok(Table {
            columns: Vec::new(),
            rows: Vec::new(),
            truncated: false,
        })
    }

    async fn create_run(&self, run: &NewRun<'_>) -> heiko_store::Result<()> {
        self.runs.lock().expect("not poisoned").insert(
            run.id.to_owned(),
            RunRecord {
                id: run.id.to_owned(),
                workflow_id: run.workflow_id.map(str::to_owned),
                agent: run.agent.to_owned(),
                kind: run.kind.clone(),
                model: run.model.to_owned(),
                status: Status::Running,
                title: None,
                result: None,
                error: None,
                ending: None,
                megamerge_excluded: false,
                turns: run.turns,
                input_tokens: 0,
                output_tokens: 0,
                cost_usd: 0.0,
                created_at: "2026-12-10T00:00:00Z".into(),
            },
        );
        Ok(())
    }

    async fn append_charged(
        &self,
        run: &str,
        entries: &[Entry],
        _usage: TurnUsage,
        _plugins: &[(&str, TurnUsage)],
    ) -> heiko_store::Result<i64> {
        let mut map = self.entries.lock().expect("not poisoned");
        let list = map.entry(run.to_owned()).or_default();
        let mut last = list.last().map_or(0, |(seq, _)| *seq);
        for entry in entries {
            last += 1;
            list.push((last, entry.clone()));
        }
        Ok(last)
    }

    async fn append_idle(
        &self,
        run: &str,
        entries: &[Entry],
        usage: TurnUsage,
        plugins: &[(&str, TurnUsage)],
    ) -> heiko_store::Result<i64> {
        self.append_charged(run, entries, usage, plugins).await
    }

    async fn plugin_costs(
        &self,
        _run: &str,
    ) -> heiko_store::Result<Vec<PluginCost>> {
        Ok(Vec::new())
    }

    async fn charge_plugin(
        &self,
        _plugin: &str,
        _usage: TurnUsage,
    ) -> heiko_store::Result<()> {
        Ok(())
    }

    async fn plugin_spend(
        &self,
        _since: &str,
    ) -> heiko_store::Result<Vec<(String, f64)>> {
        Ok(Vec::new())
    }

    async fn transcript(&self, run: &str) -> heiko_store::Result<Vec<Entry>> {
        Ok(self
            .entries
            .lock()
            .expect("not poisoned")
            .get(run)
            .into_iter()
            .flatten()
            .map(|(_, e)| e.clone())
            .collect())
    }

    async fn first_prompt(
        &self,
        _run: &str,
    ) -> heiko_store::Result<Option<String>> {
        Ok(None)
    }

    async fn timeline(&self, run: &str) -> heiko_store::Result<Vec<Entry>> {
        self.transcript(run).await
    }

    async fn records(
        &self,
        run: &str,
        plugin: &str,
    ) -> heiko_store::Result<Vec<String>> {
        Ok(self
            .entries
            .lock()
            .expect("not poisoned")
            .get(run)
            .into_iter()
            .flatten()
            .filter_map(|(_, e)| match e {
                Entry::Plugin { plugin: p, body } if p == plugin => {
                    Some(body.clone())
                }
                _ => None,
            })
            .collect())
    }

    async fn finish_run(
        &self,
        run: &str,
        status: Status,
        result: Option<&str>,
        error: Option<&str>,
    ) -> heiko_store::Result<()> {
        if let Some(rec) = self.runs.lock().expect("not poisoned").get_mut(run)
        {
            rec.status = status;
            rec.result = result.map(str::to_owned);
            rec.error = error.map(str::to_owned);
        }
        Ok(())
    }

    async fn interrupt_running(&self) -> heiko_store::Result<Vec<String>> {
        Ok(Vec::new())
    }

    async fn set_title(
        &self,
        run: &str,
        title: &str,
    ) -> heiko_store::Result<()> {
        if let Some(rec) = self.runs.lock().expect("not poisoned").get_mut(run)
        {
            rec.title = Some(title.to_owned());
        }
        Ok(())
    }

    async fn set_ending(
        &self,
        run: &str,
        ending: &str,
    ) -> heiko_store::Result<()> {
        if let Some(rec) = self.runs.lock().expect("not poisoned").get_mut(run)
        {
            rec.ending = Some(ending.to_owned());
        }
        Ok(())
    }

    async fn set_megamerge_excluded(
        &self,
        run: &str,
        excluded: bool,
    ) -> heiko_store::Result<()> {
        if let Some(rec) = self.runs.lock().expect("not poisoned").get_mut(run)
        {
            rec.megamerge_excluded = excluded;
        }
        Ok(())
    }

    async fn reopen_run(
        &self,
        run: &str,
        model: &str,
    ) -> heiko_store::Result<RunRecord> {
        let mut map = self.runs.lock().expect("not poisoned");
        let rec = map.get_mut(run).ok_or_else(|| {
            heiko_store::StoreError::UnknownRun(run.to_owned())
        })?;
        rec.model = model.to_owned();
        rec.status = Status::Running;
        Ok(rec.clone())
    }

    async fn subagents(
        &self,
        _parent: &str,
    ) -> heiko_store::Result<Vec<RunRecord>> {
        Ok(Vec::new())
    }

    async fn run(&self, run: &str) -> heiko_store::Result<Option<RunRecord>> {
        Ok(self.runs.lock().expect("not poisoned").get(run).cloned())
    }

    async fn recent_runs(
        &self,
        _limit: u32,
    ) -> heiko_store::Result<Vec<RunRecord>> {
        Ok(self
            .runs
            .lock()
            .expect("not poisoned")
            .values()
            .cloned()
            .collect())
    }

    async fn retained_runs(&self) -> heiko_store::Result<Vec<RunRecord>> {
        self.recent_runs(100).await
    }

    async fn retention_entries(
        &self,
        _run: &str,
    ) -> heiko_store::Result<Vec<(i64, String)>> {
        Ok(Vec::new())
    }

    async fn plugin_entries(
        &self,
        run: &str,
        plugin: &str,
    ) -> heiko_store::Result<Vec<(i64, String)>> {
        Ok(self
            .entries
            .lock()
            .expect("not poisoned")
            .get(run)
            .into_iter()
            .flatten()
            .filter_map(|(seq, e)| match e {
                Entry::Plugin { plugin: p, body } if p == plugin => {
                    Some((*seq, body.clone()))
                }
                _ => None,
            })
            .collect())
    }

    async fn plugin_entries_everywhere(
        &self,
        plugin: &str,
    ) -> heiko_store::Result<Vec<(String, String)>> {
        let mut out = Vec::new();
        for (run, list) in self.entries.lock().expect("not poisoned").iter() {
            for (_, e) in list {
                if let Entry::Plugin { plugin: p, body } = e
                    && p == plugin
                {
                    out.push((run.clone(), body.clone()));
                }
            }
        }
        Ok(out)
    }

    async fn workflow_cost(
        &self,
        _workflow: &str,
    ) -> heiko_store::Result<Vec<AgentCost>> {
        Ok(Vec::new())
    }

    async fn tokens_since(
        &self,
        _runs: &[String],
        _since: &str,
    ) -> heiko_store::Result<u64> {
        Ok(0)
    }
}

/// Spawns the background coalescing megamerge refresh worker, broadcast
/// forwarder, and debounced active-project filesystem watcher for [`Host::drive`].
pub(super) fn spawn_megamerge_workers(
    host: &Arc<Host>,
    out: &super::driver::OutTx,
    closed: tokio_util::sync::CancellationToken,
) {
    // 1. Forward every published ProjectWorkspaceSnapshot to `out`.
    {
        let mut rx = host.megamerge_tx.subscribe();
        let out = out.clone();
        let closed = closed.clone();
        host.runtime.spawn(async move {
            loop {
                tokio::select! {
                    biased;
                    () = closed.cancelled() => return,
                    msg = rx.recv() => match msg {
                        Ok(snap) => {
                            super::driver::send_update(
                                &out,
                                HostUpdate::ProjectWorkspace(Box::new(snap)),
                            );
                        }
                        Err(tokio::sync::broadcast::error::RecvError::Lagged(_)) => {
                            continue;
                        }
                        Err(tokio::sync::broadcast::error::RecvError::Closed) => {
                            return;
                        }
                    }
                }
            }
        });
    }

    // 2. Coalescing dirty-project refresh worker (woken by `notify_project_megamerge`
    // and `TurnHooks::on_commit`).
    {
        let wanted = host.megamerge_wanted.clone();
        let host_weak = Arc::downgrade(host);
        let closed = closed.clone();
        host.runtime.spawn(async move {
            loop {
                tokio::select! {
                    biased;
                    () = closed.cancelled() => return,
                    () = wanted.notified() => {}
                }
                loop {
                    let Some(host) = host_weak.upgrade() else {
                        return;
                    };
                    let dirty_projects: Vec<ProjectId> = {
                        let states =
                            host.project_states.lock().expect("not poisoned");
                        states
                            .iter()
                            .filter(|(_, st)| st.is_dirty())
                            .map(|(id, _)| id.clone())
                            .collect()
                    };
                    if dirty_projects.is_empty() {
                        break;
                    }
                    for project in dirty_projects {
                        if closed.is_cancelled() {
                            return;
                        }
                        if let Err(error) =
                            host.refresh_project_megamerge(&project).await
                        {
                            eprintln!(
                                "heiko-ui: cannot refresh workspace for {}: {error:#}",
                                project.0
                            );
                        }
                    }
                }
            }
        });
    }

    // 3. Debounced (300ms) zero-dependency filesystem watcher scanning open/active
    // projects' `<data>/projects/<id>/workspace/<repo>/` directories.
    {
        let host_weak = Arc::downgrade(host);
        host.runtime.spawn(async move {
            let mut pending_change: HashMap<ProjectId, u64> = HashMap::new();
            loop {
                tokio::select! {
                    biased;
                    () = closed.cancelled() => return,
                    () = tokio::time::sleep(WATCHER_DEBOUNCE) => {}
                }
                let Some(host) = host_weak.upgrade() else {
                    return;
                };
                let watched: Vec<(
                    ProjectId,
                    PathBuf,
                    Vec<String>,
                    Option<u64>,
                )> = {
                    let cat = host.catalog_state();
                    let open_set: HashSet<&ProjectId> =
                        cat.list.open.iter().collect();
                    cat.list
                        .projects
                        .iter()
                        .filter(|proj| {
                            !proj.hidden
                                && !proj.repos.is_empty()
                                && (open_set.is_empty()
                                    || open_set.contains(&proj.id))
                        })
                        .filter_map(|proj| {
                            let ws_root =
                                host.config.project_workspace_dir(&proj.id);
                            if !ws_root.exists() {
                                return None;
                            }
                            let repo_names: Vec<String> = cat
                                .list
                                .repos_of(&proj.id)
                                .into_iter()
                                .map(|r| r.name.clone())
                                .collect();
                            if repo_names.is_empty() {
                                return None;
                            }
                            let baseline = *host
                                .project_state(&proj.id)
                                .last_disk_fingerprint
                                .lock()
                                .expect("not poisoned");
                            Some((
                                proj.id.clone(),
                                ws_root,
                                repo_names,
                                baseline,
                            ))
                        })
                        .collect()
                };
                drop(host);

                for (project, ws_root, repo_names, baseline) in watched {
                    if closed.is_cancelled() {
                        return;
                    }
                    let Ok(fp) = tokio::task::spawn_blocking(move || {
                        compute_project_workspace_fingerprint(
                            &ws_root,
                            &repo_names,
                        )
                    })
                    .await
                    else {
                        continue;
                    };
                    if Some(fp) == baseline {
                        pending_change.remove(&project);
                        continue;
                    }
                    // Debounce: wait until two consecutive 300ms ticks observe
                    // the same changed fingerprint (quiet window) before
                    // snapshotting into jj.
                    if pending_change.get(&project) != Some(&fp) {
                        pending_change.insert(project, fp);
                        continue;
                    }
                    pending_change.remove(&project);
                    let Some(host) = host_weak.upgrade() else {
                        return;
                    };
                    if host
                        .project_state(&project)
                        .resolving_with_agent
                        .load(Ordering::SeqCst)
                    {
                        continue;
                    }
                    let _ = host.snapshot_project_megamerge(&project).await;
                }
            }
        });
    }
}

impl Host {
    /// Returns (creating on demand) the [`ProjectState`] for `project`.
    pub(crate) fn project_state(
        &self,
        project: &ProjectId,
    ) -> Arc<ProjectState> {
        self.project_states
            .lock()
            .expect("not poisoned")
            .entry(project.clone())
            .or_default()
            .clone()
    }

    /// Coalesces an asynchronous megamerge refresh for `project` on a running
    /// [`Host::drive`] loop.
    pub fn notify_project_megamerge(&self, project: &ProjectId) {
        if project.as_str().is_empty() {
            return;
        }
        let state = self.project_state(project);
        state.mark_dirty();
        self.megamerge_wanted.notify_one();
    }

    /// Coalesces megamerge refreshes for every listed visible project.
    pub fn notify_all_project_megamerges(&self) {
        let projects: Vec<ProjectId> = self
            .catalog_state()
            .list
            .projects
            .iter()
            .filter(|p| !p.hidden)
            .map(|p| p.id.clone())
            .collect();
        for project in projects {
            self.notify_project_megamerge(&project);
        }
    }

    /// Registers a weak/channel-free `on_commit` hook on a `Root` run's
    /// workspace so mid-turn `vcs_commit` and post-`RunEnd` `commit_pending`
    /// trigger coalesced megamerge refreshes without holding `Arc<Host>`.
    pub(super) fn attach_root_commit_hook(
        &self,
        project: &ProjectId,
        workspace: &dyn RunWorkspace,
    ) {
        if project.as_str().is_empty() {
            return;
        }
        let state = self.project_state(project);
        let wanted = self.megamerge_wanted.clone();
        workspace.turns().on_commit(move |_| {
            state.mark_dirty();
            wanted.notify_one();
        });
    }

    /// Resolves the project a run belongs to, if known.
    ///
    /// A run with a home repository always follows that repository's current
    /// project when repositories move between projects (ADR 0075, ADR 0076);
    /// 0-repository runs fall back to their stored `HostRecord.project`.
    pub async fn project_of_run(&self, run: &RunId) -> Option<ProjectId> {
        if let Some(repo_name) = self.session_of(run).repo
            && let Some(proj) = self.project_of(&repo_name)
        {
            return Some(proj);
        }
        if let Some(start) = stored_start(&self.store, &run.0).await {
            if let Some(first_repo) = start.repos.first()
                && let Some(name) = self.name_of(first_repo)
                && let Some(proj) = self.project_of(&name)
            {
                return Some(proj);
            }
            if !start.project.as_str().is_empty() {
                return Some(start.project);
            }
        }
        None
    }

    /// Listed active repositories belonging to `project`, in project order.
    fn listed_project_repos(
        &self,
        project: &ProjectId,
    ) -> Vec<ListedProjectRepo> {
        let ws_root = self.config.project_workspace_dir(project);
        let cat = self.catalog_state();
        if !cat.list.lists(project) {
            return Vec::new();
        }
        cat.list
            .repos_of(project)
            .into_iter()
            .filter_map(|listed| {
                let slot = cat
                    .repos
                    .iter()
                    .find(|slot| slot.id == listed.id)
                    .cloned()?;
                Some(ListedProjectRepo {
                    id: listed.id.clone(),
                    name: listed.name.clone(),
                    slot,
                    mm_dir: ws_root.join(&listed.name),
                })
            })
            .collect()
    }

    /// Open top-level (`RunKind::Root`) runs of `project` (both included and
    /// `megamerge_excluded`), plus the subset of `included_runs` that become
    /// parents of `M`.
    async fn open_project_root_runs_meta(
        &self,
        project: &ProjectId,
    ) -> anyhow::Result<(Vec<OpenRootRunMeta>, Vec<RunId>)> {
        if project.as_str().is_empty() {
            return Ok((Vec::new(), Vec::new()));
        }
        let (closed, repo_projects, listed): (
            HashSet<String>,
            HashMap<RepoId, ProjectId>,
            HashSet<String>,
        ) = {
            let cat = self.catalog_state();
            let closed = cat.list.closed.iter().cloned().collect();
            let mut repo_projects = HashMap::new();
            for proj in &cat.list.projects {
                for repo_id in &proj.repos {
                    repo_projects.insert(repo_id.clone(), proj.id.clone());
                }
            }
            let listed =
                cat.repos.iter().map(|slot| slot.id.0.to_string()).collect();
            (closed, repo_projects, listed)
        };

        let tags = stored_tags(&self.store).await?;
        let computed_endings = endings(&self.store, Some(&listed)).await?;
        let records = self.store.retained_runs().await?;

        let mut metas = Vec::new();
        let mut included = Vec::new();
        for record in records {
            if record.kind != RunKind::Root
                || record.ending.is_some()
                || computed_endings.contains_key(&record.id)
                || closed.contains(&record.id)
            {
                continue;
            }
            let run_id = RunId(record.id.as_str().into());
            let belongs = match tags.get(&record.id) {
                Some(tag) => match tag
                    .repos
                    .first()
                    .and_then(|repo_id| repo_projects.get(repo_id))
                {
                    Some(owner) => owner == project,
                    None => {
                        tag.repos.is_empty()
                            && !tag.project.as_str().is_empty()
                            && &tag.project == project
                    }
                },
                None => self
                    .session_of(&run_id)
                    .repo
                    .as_deref()
                    .and_then(|repo_name| self.project_of(repo_name))
                    .is_some_and(|owner| &owner == project),
            };
            if !belongs {
                continue;
            }
            let title = match &record.title {
                Some(t) if !t.is_empty() => t.clone(),
                _ => self
                    .title_of(&run_id)
                    .await
                    .unwrap_or_else(|_| record.id.clone()),
            };
            let running = self.is_running(&run_id);
            let in_review = self
                .run_table()
                .get(&run_id)
                .and_then(|entry| entry.shipping.open_prs())
                .is_some_and(|prs| prs.iter().any(|p| p.state.is_live()))
                || self
                    .latest_shipped(&run_id)
                    .await
                    .is_some_and(|s| !s.merged && !s.prs.is_empty());
            if !record.megamerge_excluded {
                included.push(run_id.clone());
            }
            metas.push(OpenRootRunMeta {
                run: run_id,
                title,
                excluded: record.megamerge_excluded,
                running,
                in_review,
            });
        }
        Ok((metas, included))
    }

    /// Provisions or incrementally refreshes `project`'s megamerge workspace
    /// across all of its listed repositories and publishes a new
    /// [`ProjectWorkspaceSnapshot`].
    pub async fn refresh_project_megamerge(
        &self,
        project: &ProjectId,
    ) -> anyhow::Result<ProjectWorkspaceSnapshot> {
        let state = self.project_state(project);
        let _op = state.op_lock.lock().await;
        let target_seq = state.wanted_seq.load(Ordering::SeqCst);
        let repos = self.listed_project_repos(project);
        let repo_ids: Vec<RepoId> =
            repos.iter().map(|r| r.id.clone()).collect();
        let _permits = self.lock_repos_sorted(&repo_ids).await;
        let snap = self
            .refresh_or_snapshot_locked(project, &state, &repos, false)
            .await?;
        state.done_seq.fetch_max(target_seq, Ordering::SeqCst);
        Ok(snap)
    }

    /// Snapshots external disk edits in `project`'s megamerge workspace without
    /// rewriting `M` (provisioning `M` first if not yet created) and publishes
    /// a new [`ProjectWorkspaceSnapshot`].
    pub async fn snapshot_project_megamerge(
        &self,
        project: &ProjectId,
    ) -> anyhow::Result<ProjectWorkspaceSnapshot> {
        let state = self.project_state(project);
        let _op = state.op_lock.lock().await;
        let target_seq = state.wanted_seq.load(Ordering::SeqCst);
        let repos = self.listed_project_repos(project);
        let repo_ids: Vec<RepoId> =
            repos.iter().map(|r| r.id.clone()).collect();
        let _permits = self.lock_repos_sorted(&repo_ids).await;
        let snap = self
            .refresh_or_snapshot_locked(project, &state, &repos, true)
            .await?;
        state.done_seq.fetch_max(target_seq, Ordering::SeqCst);
        Ok(snap)
    }

    async fn refresh_or_snapshot_locked(
        &self,
        project: &ProjectId,
        state: &ProjectState,
        repos: &[ListedProjectRepo],
        snapshot_only: bool,
    ) -> anyhow::Result<ProjectWorkspaceSnapshot> {
        let (metas, included_runs) =
            self.open_project_root_runs_meta(project).await?;
        if repos.is_empty() {
            return Ok(self.publish_project_snapshot(
                project,
                state,
                repos,
                &metas,
                &[],
            ));
        }

        let ws_root = self.config.project_workspace_dir(project);
        tokio::fs::create_dir_all(&ws_root).await?;

        let mut per_repo: Vec<(
            ListedProjectRepo,
            Arc<dyn Repository>,
            MegamergeStatus,
        )> = Vec::with_capacity(repos.len());
        for entry in repos {
            let repository = entry.slot.repository().await?;
            let status = if snapshot_only {
                repository
                    .snapshot_megamerge(
                        project.clone(),
                        entry.mm_dir.clone(),
                        included_runs.clone(),
                    )
                    .await?
            } else {
                repository
                    .refresh_megamerge(
                        project.clone(),
                        entry.mm_dir.clone(),
                        included_runs.clone(),
                    )
                    .await?
            };
            per_repo.push((entry.clone(), repository, status));
        }

        self.build_and_publish_snapshot(
            project, state, repos, &metas, &per_repo,
        )
        .await
    }

    async fn build_and_publish_snapshot(
        &self,
        project: &ProjectId,
        state: &ProjectState,
        repos: &[ListedProjectRepo],
        metas: &[OpenRootRunMeta],
        per_repo: &[(
            ListedProjectRepo,
            Arc<dyn Repository>,
            MegamergeStatus,
        )],
    ) -> anyhow::Result<ProjectWorkspaceSnapshot> {
        let mut conflicts = Vec::new();
        let mut dirty_files = Vec::new();
        let mut dirty_added = 0usize;
        let mut dirty_removed = 0usize;
        let mut user_commits_above_megamerge = 0usize;
        let mut combined_files = Vec::new();
        let mut run_commits: HashMap<RunId, usize> = HashMap::new();
        let mut run_repos: HashMap<RunId, BTreeSet<String>> = HashMap::new();
        let mut conflicted_runs: HashSet<RunId> = HashSet::new();
        let mut un_rebased_runs: BTreeSet<RunId> = BTreeSet::new();

        for (entry, repository, status) in per_repo {
            user_commits_above_megamerge += status.user_commits_above_m;

            let combined_diffs: HashMap<String, VcsFileDiff> = if status
                .combined_changes
                .is_empty()
                && status.conflicts.is_empty()
            {
                HashMap::new()
            } else {
                repository
                    .diff(&status.trunk_commit_id, &status.megamerge_commit_id)
                    .await
                    .unwrap_or_default()
                    .into_iter()
                    .map(|d| (d.path.clone(), d))
                    .collect()
            };

            for conflict in &status.conflicts {
                for r in &conflict.colliding_runs {
                    conflicted_runs.insert(r.clone());
                }
                let diff = combined_diffs
                    .get(&conflict.path)
                    .map(|d| convert_vcs_diff(d, Some(MAX_INLINE_DIFF_LINES)));
                conflicts.push(ProjectWorkspaceConflict {
                    repo: entry.name.clone(),
                    path: conflict.path.clone(),
                    colliding_runs: conflict.colliding_runs.clone(),
                    diff,
                });
            }

            if !status.dirty_changes.is_empty() {
                let dirty_diffs: HashMap<String, VcsFileDiff> = repository
                    .diff(&status.megamerge_commit_id, &status.wc_commit_id)
                    .await
                    .unwrap_or_default()
                    .into_iter()
                    .map(|d| (d.path.clone(), d))
                    .collect();
                for change in &status.dirty_changes {
                    let (added, removed, diff) =
                        match dirty_diffs.get(&change.path) {
                            Some(d) => (
                                d.added,
                                d.removed,
                                Some(convert_vcs_diff(
                                    d,
                                    Some(MAX_INLINE_DIFF_LINES),
                                )),
                            ),
                            None => (0, 0, None),
                        };
                    dirty_added += added;
                    dirty_removed += removed;
                    dirty_files.push(ProjectWorkspaceDirtyFile {
                        repo: entry.name.clone(),
                        path: change.path.clone(),
                        kind: change.kind,
                        added,
                        removed,
                        diff,
                    });
                }
            }

            for attr in &status.combined_changes {
                let (added, removed) = combined_diffs
                    .get(&attr.change.path)
                    .map_or((0, 0), |d| (d.added, d.removed));
                combined_files.push(ProjectWorkspaceCombinedFile {
                    repo: entry.name.clone(),
                    path: attr.change.path.clone(),
                    kind: attr.change.kind,
                    added,
                    removed,
                    touched_by: attr.touched_by.clone(),
                });
            }

            for (run_id, _head_hex) in &status.included_parents {
                run_repos
                    .entry(run_id.clone())
                    .or_default()
                    .insert(entry.name.clone());
            }

            // Count commits & touched repos for all open Root runs (including
            // excluded ones so their row still displays an accurate receipt).
            for meta in metas {
                if let Ok(Some(head_hex)) = repository.run_head(&meta.run).await
                    && head_hex != status.trunk_commit_id
                {
                    let count = repository
                        .diff(&status.trunk_commit_id, &head_hex)
                        .await
                        .map(|d| usize::from(!d.is_empty()))
                        .unwrap_or(1);
                    if count > 0 {
                        *run_commits.entry(meta.run.clone()).or_default() +=
                            count;
                        run_repos
                            .entry(meta.run.clone())
                            .or_default()
                            .insert(entry.name.clone());
                    }
                }
            }
        }

        // Prune main_conflicted_runs to still-open included runs.
        let open_included: HashSet<&RunId> = metas
            .iter()
            .filter(|m| !m.excluded)
            .map(|m| &m.run)
            .collect();
        let main_conflicted_runs: Vec<(RunId, Vec<String>)> = {
            let mut guard =
                state.main_conflicted_runs.lock().expect("not poisoned");
            guard.retain(|(r, _)| open_included.contains(r));
            for (r, _) in guard.iter() {
                conflicted_runs.insert(r.clone());
                un_rebased_runs.insert(r.clone());
            }
            guard.clone()
        };

        let runs: Vec<ProjectWorkspaceRun> = metas
            .iter()
            .map(|meta| ProjectWorkspaceRun {
                run: meta.run.clone(),
                title: meta.title.clone(),
                status: if meta.in_review {
                    WorkspaceRunStatus::InReview
                } else {
                    WorkspaceRunStatus::InProgress
                },
                running: meta.running,
                excluded: meta.excluded,
                commit_count: run_commits.get(&meta.run).copied().unwrap_or(0),
                touched_repos: run_repos
                    .get(&meta.run)
                    .map(|s| s.iter().cloned().collect())
                    .unwrap_or_default(),
                conflicted: conflicted_runs.contains(&meta.run),
            })
            .collect();

        let repo_names: Vec<String> =
            repos.iter().map(|r| r.name.clone()).collect();
        let ws_root = self.config.project_workspace_dir(project);
        let repo_names_for_fp = repo_names.clone();
        if let Ok(fp) = tokio::task::spawn_blocking(move || {
            compute_project_workspace_fingerprint(&ws_root, &repo_names_for_fp)
        })
        .await
        {
            *state.last_disk_fingerprint.lock().expect("not poisoned") =
                Some(fp);
        }

        let origin_sync = WorkspaceOriginSync {
            up_to_date: un_rebased_runs.is_empty()
                && main_conflicted_runs.is_empty(),
            behind_commits: 0,
            un_rebased_runs: un_rebased_runs.into_iter().collect(),
            main_conflicted_runs,
        };

        let queued_route =
            state.queued_route.lock().expect("not poisoned").clone();
        let dependency_block =
            state.dependency_block.lock().expect("not poisoned").clone();
        let last_notice =
            state.last_notice.lock().expect("not poisoned").clone();
        let resolving_with_agent =
            state.resolving_with_agent.load(Ordering::SeqCst);

        let snapshot = ProjectWorkspaceSnapshot {
            project: project.clone(),
            revision: state.next_revision(),
            repo_names,
            runs,
            conflicts,
            dirty_files,
            dirty_added,
            dirty_removed,
            user_commits_above_megamerge,
            combined_files,
            queued_route,
            dependency_block,
            origin_sync,
            resolving_with_agent,
            last_notice,
        }
        .sanitized();

        *state.queued_route.lock().expect("not poisoned") =
            snapshot.queued_route.clone();
        *state.dependency_block.lock().expect("not poisoned") =
            snapshot.dependency_block.clone();
        *state.last_snapshot.lock().expect("not poisoned") =
            Some(snapshot.clone());
        let _ = self.megamerge_tx.send(snapshot.clone());
        Ok(snapshot)
    }

    fn publish_project_snapshot(
        &self,
        project: &ProjectId,
        state: &ProjectState,
        repos: &[ListedProjectRepo],
        metas: &[OpenRootRunMeta],
        _unused: &[()],
    ) -> ProjectWorkspaceSnapshot {
        let runs: Vec<ProjectWorkspaceRun> = metas
            .iter()
            .map(|meta| ProjectWorkspaceRun {
                run: meta.run.clone(),
                title: meta.title.clone(),
                status: if meta.in_review {
                    WorkspaceRunStatus::InReview
                } else {
                    WorkspaceRunStatus::InProgress
                },
                running: meta.running,
                excluded: meta.excluded,
                commit_count: 0,
                touched_repos: Vec::new(),
                conflicted: false,
            })
            .collect();
        let snapshot = ProjectWorkspaceSnapshot {
            project: project.clone(),
            revision: state.next_revision(),
            repo_names: repos.iter().map(|r| r.name.clone()).collect(),
            runs,
            last_notice: state
                .last_notice
                .lock()
                .expect("not poisoned")
                .clone(),
            ..ProjectWorkspaceSnapshot::default()
        }
        .sanitized();
        *state.queued_route.lock().expect("not poisoned") = None;
        *state.dependency_block.lock().expect("not poisoned") = None;
        *state.last_snapshot.lock().expect("not poisoned") =
            Some(snapshot.clone());
        let _ = self.megamerge_tx.send(snapshot.clone());
        snapshot
    }

    /// Detaches `dropping_run` from its project's megamerge parents *before*
    /// `discard` / `abandon_beyond` / `forget_run` runs (ADR 0078 §3).
    ///
    /// Safe to call whether or not the caller already holds repo lifecycle
    /// locks: callers that do NOT hold repo locks pass `already_locked = false`.
    pub(super) async fn detach_run_from_project_megamerge(
        &self,
        dropping_run: &RunId,
        already_locked: bool,
    ) -> anyhow::Result<()> {
        let Some(project) = self.project_of_run(dropping_run).await else {
            return Ok(());
        };
        let repos = self.listed_project_repos(&project);
        if repos.is_empty() {
            return Ok(());
        }
        let state = self.project_state(&project);
        // Cancel any queued route targeting the dropping run while preserving `@`.
        {
            let mut qr = state.queued_route.lock().expect("not poisoned");
            if qr.as_ref().is_some_and(|q| &q.target_run == dropping_run) {
                *qr = None;
                *state.last_notice.lock().expect("not poisoned") = Some(
                    "Target run closed before queued changes applied; your changes remain in Workspace."
                        .to_owned(),
                );
            }
        }

        let _permits = if already_locked {
            Vec::new()
        } else {
            let ids: Vec<RepoId> = repos.iter().map(|r| r.id.clone()).collect();
            self.lock_repos_sorted(&ids).await
        };

        let (_, included_runs) =
            self.open_project_root_runs_meta(&project).await?;
        let remaining: Vec<RunId> = included_runs
            .into_iter()
            .filter(|r| r != dropping_run)
            .collect();

        for entry in &repos {
            if let Ok(repository) = entry.slot.repository().await {
                repository
                    .detach_run_from_megamerge(
                        project.clone(),
                        entry.mm_dir.clone(),
                        dropping_run.clone(),
                        remaining.clone(),
                    )
                    .await?;
            }
        }
        self.notify_project_megamerge(&project);
        Ok(())
    }

    /// Detaches any dropped, landed, merged, or closed runs from all active
    /// projects' megamerges while `Host::sweep` already holds sorted lifecycle
    /// locks across every repository, right *before* `Repository::sweep` runs
    /// `abandon_beyond`.
    pub(super) async fn reconcile_megamerges_before_sweep_locked(
        &self,
    ) -> anyhow::Result<()> {
        let projects: Vec<ProjectId> = self
            .catalog_state()
            .list
            .projects
            .iter()
            .filter(|p| !p.hidden && !p.repos.is_empty())
            .map(|p| p.id.clone())
            .collect();
        for project in projects {
            let repos = self.listed_project_repos(&project);
            if repos.is_empty() {
                continue;
            }
            let (_, included_runs) =
                self.open_project_root_runs_meta(&project).await?;
            for entry in &repos {
                let Ok(repository) = entry.slot.repository().await else {
                    continue;
                };
                if entry.mm_dir.join(".jj").exists() {
                    repository
                        .refresh_megamerge(
                            project.clone(),
                            entry.mm_dir.clone(),
                            included_runs.clone(),
                        )
                        .await?;
                }
            }
        }
        Ok(())
    }

    /// Cleans up `<data>/projects/<old_project>/workspace/<repo_name>` when a
    /// repository is removed or moved out of `old_project`.
    pub(super) async fn forget_repo_from_project_megamerge(
        &self,
        old_project: &ProjectId,
        repo_name: &str,
    ) {
        let Some(slot) = self.slot(repo_name) else {
            return;
        };
        let state = self.project_state(old_project);
        let _op = state.op_lock.lock().await;
        let repo_state = self.repo_state(&slot.id);
        let _permit = repo_state.lock_lifecycle().await;
        let dir = self
            .config
            .project_workspace_dir(old_project)
            .join(repo_name);
        if let Ok(repository) = slot.repository().await {
            let _ = repository
                .forget_megamerge(old_project.clone(), dir.clone())
                .await;
        }
        let _ = tokio::fs::remove_dir_all(&dir).await;
    }

    /// Toggles `runs.megamerge_excluded` for `run` and refreshes `project`'s
    /// megamerge workspace under `ProjectState::op_lock` so rapid consecutive
    /// toggles never reorder in SQLite or VCS.
    pub async fn set_run_workspace_excluded(
        &self,
        project: &ProjectId,
        run: &RunId,
        excluded: bool,
    ) -> anyhow::Result<ProjectWorkspaceSnapshot> {
        let state = self.project_state(project);
        let _op = state.op_lock.lock().await;
        let effective = state
            .desired_excluded
            .lock()
            .expect("not poisoned")
            .remove(run)
            .unwrap_or(excluded);
        self.store.set_megamerge_excluded(&run.0, effective).await?;
        if effective {
            let mut qr = state.queued_route.lock().expect("not poisoned");
            if qr.as_ref().is_some_and(|q| &q.target_run == run) {
                *qr = None;
                *state.last_notice.lock().expect("not poisoned") = Some(
                    "Target run was excluded from Workspace; your changes remain in Workspace."
                        .to_owned(),
                );
            }
        }
        let repos = self.listed_project_repos(project);
        let repo_ids: Vec<RepoId> =
            repos.iter().map(|r| r.id.clone()).collect();
        let _permits = self.lock_repos_sorted(&repo_ids).await;
        self.refresh_or_snapshot_locked(project, &state, &repos, false)
            .await
    }

    /// Discards all uncommitted and stacked user edits above `M` (`M..=@`)
    /// across `project`'s repositories.
    pub async fn discard_project_workspace_edits(
        &self,
        project: &ProjectId,
    ) -> anyhow::Result<ProjectWorkspaceSnapshot> {
        let state = self.project_state(project);
        let _op = state.op_lock.lock().await;
        let repos = self.listed_project_repos(project);
        let repo_ids: Vec<RepoId> =
            repos.iter().map(|r| r.id.clone()).collect();
        let _permits = self.lock_repos_sorted(&repo_ids).await;

        *state.queued_route.lock().expect("not poisoned") = None;
        *state.dependency_block.lock().expect("not poisoned") = None;
        *state.last_notice.lock().expect("not poisoned") = None;

        let (metas, included_runs) =
            self.open_project_root_runs_meta(project).await?;
        if repos.is_empty() {
            return Ok(self.publish_project_snapshot(
                project,
                &state,
                &repos,
                &metas,
                &[],
            ));
        }

        let mut per_repo = Vec::with_capacity(repos.len());
        for entry in &repos {
            let repository = entry.slot.repository().await?;
            let status = repository
                .discard_megamerge_edits(
                    project.clone(),
                    entry.mm_dir.clone(),
                    included_runs.clone(),
                )
                .await?;
            per_repo.push((entry.clone(), repository, status));
        }
        self.build_and_publish_snapshot(
            project, &state, &repos, &metas, &per_repo,
        )
        .await
    }

    /// Loads the full unified [`UiFileDiff`] for `(repo_name, path)` in
    /// `project`'s combined workspace diff against `main` (`trunk..M`).
    pub async fn load_project_workspace_file_diff(
        &self,
        project: &ProjectId,
        repo_name: &str,
        path: &str,
    ) -> anyhow::Result<Option<UiFileDiff>> {
        let state = self.project_state(project);
        let _op = state.op_lock.lock().await;
        let repos = self.listed_project_repos(project);
        let Some(entry) = repos.into_iter().find(|r| r.name == repo_name)
        else {
            return Ok(None);
        };
        let repo_state = self.repo_state(&entry.id);
        let _permit = repo_state.lock_lifecycle().await;
        let (_, included_runs) =
            self.open_project_root_runs_meta(project).await?;
        let repository = entry.slot.repository().await?;
        let status = repository
            .snapshot_megamerge(project.clone(), entry.mm_dir, included_runs)
            .await?;
        let diffs = repository
            .diff(&status.trunk_commit_id, &status.megamerge_commit_id)
            .await?;
        Ok(diffs
            .into_iter()
            .find(|d| d.path == path)
            .map(|d| convert_vcs_diff(&d, None)))
    }

    /// Generates or cleans up a single-line commit description for routed
    /// workspace edits.
    async fn resolve_route_commit_message(
        &self,
        raw_title: &str,
        paths: &[String],
    ) -> String {
        let trimmed = raw_title
            .trim()
            .chars()
            .filter(|&c| c != '\n' && c != '\r')
            .collect::<String>();
        if !trimmed.is_empty() {
            return trimmed;
        }
        let titler = self
            .slots
            .lock()
            .expect("not poisoned")
            .get(&heiko_ui_plugin::title::TITLE);
        if let Some(titler) = titler {
            let model = self.default_model();
            let prompt = format!(
                "Write a concise Conventional Commit subject line for changes to: {}",
                paths.join(", ")
            );
            if let Ok(Some(generated)) = titler.write(&prompt, &model).await {
                let single: String = generated
                    .trim()
                    .chars()
                    .filter(|&c| c != '\n' && c != '\r')
                    .collect();
                if !single.is_empty() {
                    return single;
                }
            }
        }
        fallback_commit_title(raw_title, paths)
    }

    /// Routes all local workspace edits (`M..=@`) onto `target_run` by minting
    /// a new commit (or queuing while `target_run` is mid-turn, ADR 0078 §4.2).
    pub async fn move_project_workspace_to_run(
        &self,
        project: &ProjectId,
        target_run: &RunId,
        title: &str,
    ) -> anyhow::Result<ProjectWorkspaceSnapshot> {
        let state = self.project_state(project);
        let _op = state.op_lock.lock().await;
        let repos = self.listed_project_repos(project);
        if repos.is_empty() {
            anyhow::bail!("This project has no repositories");
        }
        let repo_ids: Vec<RepoId> =
            repos.iter().map(|r| r.id.clone()).collect();
        let _permits = self.lock_repos_sorted(&repo_ids).await;

        let (metas, included_runs) =
            self.open_project_root_runs_meta(project).await?;
        let Some(target_meta) =
            metas.iter().find(|m| &m.run == target_run && !m.excluded)
        else {
            anyhow::bail!("Target run is no longer open in this workspace");
        };

        // Phase 1: atomic multi-repo preflight before mutating any repo.
        let mut touched_paths = Vec::new();
        let mut clean_repos = Vec::new();
        let mut preflight_conflicts: Vec<(String, Vec<String>, Vec<RunId>)> =
            Vec::new();
        for entry in &repos {
            let repository = entry.slot.repository().await?;
            match repository
                .preflight_move_to_run(
                    project.clone(),
                    entry.mm_dir.clone(),
                    target_run.clone(),
                    included_runs.clone(),
                )
                .await?
            {
                MoveToRunPreflight::Clean { paths, .. } => {
                    for p in &paths {
                        touched_paths.push(if repos.len() > 1 {
                            format!("{}/{p}", entry.name)
                        } else {
                            p.clone()
                        });
                    }
                    clean_repos.push((entry.clone(), repository));
                }
                MoveToRunPreflight::Empty { .. } => {}
                MoveToRunPreflight::Conflicted {
                    paths,
                    blocking_runs,
                } => {
                    preflight_conflicts.push((
                        entry.name.clone(),
                        paths,
                        blocking_runs,
                    ));
                }
            }
        }

        if !preflight_conflicts.is_empty() {
            let notice =
                self.format_move_conflict_notice(&metas, &preflight_conflicts);
            *state.last_notice.lock().expect("not poisoned") = Some(notice);
            return self
                .refresh_or_snapshot_locked(project, &state, &repos, true)
                .await;
        }

        if clean_repos.is_empty() {
            *state.last_notice.lock().expect("not poisoned") =
                Some("No local changes in Workspace to move.".to_owned());
            return self
                .refresh_or_snapshot_locked(project, &state, &repos, true)
                .await;
        }

        let commit_message = self
            .resolve_route_commit_message(title, &touched_paths)
            .await;

        // If target_run is actively executing a turn, queue until RunEnd + settle().
        if target_meta.running || self.is_running(target_run) {
            *state.queued_route.lock().expect("not poisoned") =
                Some(QueuedWorkspaceRoute {
                    target_run: target_run.clone(),
                    commit_title: commit_message,
                    file_count: touched_paths.len(),
                });
            *state.dependency_block.lock().expect("not poisoned") = None;
            *state.last_notice.lock().expect("not poisoned") = None;
            return self
                .refresh_or_snapshot_locked(project, &state, &repos, true)
                .await;
        }

        self.apply_move_to_run_locked(
            project,
            &state,
            &repos,
            &metas,
            &included_runs,
            target_run,
            &commit_message,
        )
        .await
    }

    #[allow(clippy::too_many_arguments)]
    async fn apply_move_to_run_locked(
        &self,
        project: &ProjectId,
        state: &ProjectState,
        repos: &[ListedProjectRepo],
        metas: &[OpenRootRunMeta],
        included_runs: &[RunId],
        target_run: &RunId,
        commit_message: &str,
    ) -> anyhow::Result<ProjectWorkspaceSnapshot> {
        let target_ws_name = self.workspace_of(target_run).await.ok();
        let home_repo_id =
            self.slot_of_run(target_run).await.ok().map(|s| s.id);
        let latest_turn = self
            .link(target_run, None)
            .await
            .ok()
            .flatten()
            .map_or(0, |(_, link)| link.turn);

        let mut link_entries: Vec<Entry> = Vec::new();
        let mut routed_files: Vec<String> = Vec::new();

        for entry in repos {
            let repository = entry.slot.repository().await?;
            let target_run_dir = target_ws_name
                .as_deref()
                .map(|ws| repository.workspace_dir(ws));
            match repository
                .move_megamerge_to_run(
                    project.clone(),
                    entry.mm_dir.clone(),
                    target_run.clone(),
                    target_run_dir,
                    commit_message.to_owned(),
                    included_runs.to_vec(),
                )
                .await?
            {
                MoveToRunOutcome::Moved {
                    commit_id,
                    change_id,
                    paths,
                    ..
                } => {
                    for p in &paths {
                        routed_files.push(if repos.len() > 1 {
                            format!("{}/{p}", entry.name)
                        } else {
                            p.clone()
                        });
                    }
                    let is_home = home_repo_id.as_ref() == Some(&entry.id);
                    let ws_for_link = target_ws_name
                        .clone()
                        .unwrap_or_else(|| entry.name.clone());
                    let link = Link {
                        turn: latest_turn,
                        workspace: ws_for_link,
                        commit_id,
                        change_id,
                        changed: true,
                        from: None,
                        snapshot: false,
                        repo: (!is_home).then(|| entry.id.0.clone()),
                    };
                    link_entries.push(Entry::Plugin {
                        plugin: WORKSPACE_PLUGIN.to_owned(),
                        body: serde_json::to_string(&link)?,
                    });
                }
                MoveToRunOutcome::Empty { .. } => {}
                MoveToRunOutcome::Conflicted {
                    paths,
                    blocking_runs,
                } => {
                    let notice = self.format_move_conflict_notice(
                        metas,
                        &[(entry.name.clone(), paths, blocking_runs)],
                    );
                    *state.queued_route.lock().expect("not poisoned") = None;
                    *state.last_notice.lock().expect("not poisoned") =
                        Some(notice);
                    return self
                        .refresh_or_snapshot_locked(
                            project, state, repos, false,
                        )
                        .await;
                }
            }
        }

        if !link_entries.is_empty() {
            let note = format!(
                "The user committed changes from the project Workspace onto this run (`{commit_message}`: {}).",
                routed_files.join(", ")
            );
            let mut msg_obj = serde_json::Map::new();
            msg_obj.insert("prompt".into(), note.into());
            link_entries.push(Entry::Plugin {
                plugin: HEIKO_MESSAGE_RECORD.to_owned(),
                body: serde_json::Value::Object(msg_obj).to_string(),
            });
            self.store
                .append_turn(&target_run.0, &link_entries, TurnUsage::default())
                .await?;
            if self.keeps_pushing(target_run) {
                let _ = self.push_later_commits(target_run).await;
            }
        }

        *state.queued_route.lock().expect("not poisoned") = None;
        *state.dependency_block.lock().expect("not poisoned") = None;
        *state.last_notice.lock().expect("not poisoned") = None;

        self.refresh_or_snapshot_locked(project, state, repos, false)
            .await
    }

    fn format_move_conflict_notice(
        &self,
        metas: &[OpenRootRunMeta],
        conflicts: &[(String, Vec<String>, Vec<RunId>)],
    ) -> String {
        let mut all_paths = Vec::new();
        let mut blockers = BTreeSet::new();
        for (repo_name, paths, runs) in conflicts {
            for p in paths {
                all_paths.push(if conflicts.len() > 1 {
                    format!("{repo_name}/{p}")
                } else {
                    p.clone()
                });
            }
            for r in runs {
                let label = metas
                    .iter()
                    .find(|m| &m.run == r)
                    .map(|m| m.title.clone())
                    .unwrap_or_else(|| r.0.to_string());
                blockers.insert(label);
            }
        }
        if blockers.is_empty() {
            format!(
                "Cannot move changes ({}); overlapping edits conflict with the target run. Your changes remain in Workspace.",
                all_paths.join(", ")
            )
        } else {
            let names: Vec<String> = blockers.into_iter().collect();
            format!(
                "Changes in {} depend on {}; your changes remain in Workspace.",
                all_paths.join(", "),
                names.join(", ")
            )
        }
    }

    /// Cancels a queued `Move to run` patch while keeping `Your changes` intact.
    pub async fn cancel_queued_workspace_route(
        &self,
        project: &ProjectId,
    ) -> anyhow::Result<ProjectWorkspaceSnapshot> {
        let state = self.project_state(project);
        *state.queued_route.lock().expect("not poisoned") = None;
        *state.last_notice.lock().expect("not poisoned") = None;
        self.snapshot_project_megamerge(project).await
    }

    /// Checks whether any project has a [`QueuedWorkspaceRoute`] waiting on
    /// `finished_run`, settles `finished_run`, and drains or safely returns the
    /// queued patch to `Your changes` on mid-turn collision or run close
    /// (ADR 0078 §4.2).
    pub async fn drain_queued_workspace_routes_for_run(
        &self,
        finished_run: &RunId,
    ) -> anyhow::Result<Vec<ProjectWorkspaceSnapshot>> {
        let waiting_projects: Vec<ProjectId> = {
            let states = self.project_states.lock().expect("not poisoned");
            states
                .iter()
                .filter(|(_, st)| {
                    st.queued_route
                        .lock()
                        .expect("not poisoned")
                        .as_ref()
                        .is_some_and(|q| &q.target_run == finished_run)
                })
                .map(|(id, _)| id.clone())
                .collect()
        };
        if waiting_projects.is_empty() {
            return Ok(Vec::new());
        }

        // Wait for `commit_pending` and run teardown to finish completely.
        self.settle(finished_run).await;
        if self.is_running(finished_run) {
            // A sequential follow-up immediately started another turn; stay queued.
            return Ok(Vec::new());
        }

        let mut published = Vec::new();
        for project in waiting_projects {
            let state = self.project_state(&project);
            let _op = state.op_lock.lock().await;
            let repos = self.listed_project_repos(&project);
            let repo_ids: Vec<RepoId> =
                repos.iter().map(|r| r.id.clone()).collect();
            let _permits = self.lock_repos_sorted(&repo_ids).await;

            let Some(queued) =
                state.queued_route.lock().expect("not poisoned").clone()
            else {
                continue;
            };
            if &queued.target_run != finished_run {
                continue;
            }

            let (metas, included_runs) =
                self.open_project_root_runs_meta(&project).await?;
            let Some(target_meta) = metas
                .iter()
                .find(|m| m.run == queued.target_run && !m.excluded)
            else {
                *state.queued_route.lock().expect("not poisoned") = None;
                *state.last_notice.lock().expect("not poisoned") = Some(
                    "Target run closed before queued changes applied; your changes remain in Workspace."
                        .to_owned(),
                );
                published.push(
                    self.refresh_or_snapshot_locked(
                        &project, &state, &repos, false,
                    )
                    .await?,
                );
                continue;
            };

            // Refresh `M` first so `finished_run`'s newly committed turn heads
            // are integrated into `M` (rebasing `M..=@` via per-path rules).
            let mut any_workspace_conflict = false;
            for entry in &repos {
                let repository = entry.slot.repository().await?;
                let status = repository
                    .refresh_megamerge(
                        project.clone(),
                        entry.mm_dir.clone(),
                        included_runs.clone(),
                    )
                    .await?;
                if !status.conflicts.is_empty() {
                    any_workspace_conflict = true;
                }
                // Also check if `M..=@` itself collided with `finished_run`'s
                // turn edits (leaving conflict markers in `@`).
                let dirty_diffs = repository
                    .diff(&status.megamerge_commit_id, &status.wc_commit_id)
                    .await
                    .unwrap_or_default();
                if dirty_diffs
                    .iter()
                    .any(|d| d.text.contains("<<<<<<< conflict"))
                {
                    any_workspace_conflict = true;
                }
            }

            if any_workspace_conflict {
                *state.queued_route.lock().expect("not poisoned") = None;
                *state.last_notice.lock().expect("not poisoned") = Some(
                    format!(
                        "{} modified overlapping lines during its turn; your changes remain in Workspace.",
                        target_meta.title
                    ),
                );
                published.push(
                    self.refresh_or_snapshot_locked(
                        &project, &state, &repos, true,
                    )
                    .await?,
                );
                continue;
            }

            // Preflight across all repos after `finished_run`'s turn settled.
            let mut conflicts = Vec::new();
            let mut any_clean = false;
            for entry in &repos {
                let repository = entry.slot.repository().await?;
                match repository
                    .preflight_move_to_run(
                        project.clone(),
                        entry.mm_dir.clone(),
                        queued.target_run.clone(),
                        included_runs.clone(),
                    )
                    .await?
                {
                    MoveToRunPreflight::Clean { .. } => any_clean = true,
                    MoveToRunPreflight::Empty { .. } => {}
                    MoveToRunPreflight::Conflicted {
                        paths,
                        blocking_runs,
                    } => {
                        conflicts.push((
                            entry.name.clone(),
                            paths,
                            blocking_runs,
                        ));
                    }
                }
            }

            if !conflicts.is_empty() {
                *state.queued_route.lock().expect("not poisoned") = None;
                *state.last_notice.lock().expect("not poisoned") = Some(
                    format!(
                        "{} modified overlapping lines during its turn; your changes remain in Workspace.",
                        target_meta.title
                    ),
                );
                published.push(
                    self.refresh_or_snapshot_locked(
                        &project, &state, &repos, true,
                    )
                    .await?,
                );
                continue;
            }

            if !any_clean {
                *state.queued_route.lock().expect("not poisoned") = None;
                published.push(
                    self.refresh_or_snapshot_locked(
                        &project, &state, &repos, true,
                    )
                    .await?,
                );
                continue;
            }

            let snap = self
                .apply_move_to_run_locked(
                    &project,
                    &state,
                    &repos,
                    &metas,
                    &included_runs,
                    &queued.target_run,
                    &queued.commit_title,
                )
                .await?;
            published.push(snap);
        }
        Ok(published)
    }

    /// Dismisses the active sibling-dependency prompt on `project`.
    pub async fn dismiss_workspace_dependency(
        &self,
        project: &ProjectId,
    ) -> anyhow::Result<ProjectWorkspaceSnapshot> {
        let state = self.project_state(project);
        *state.dependency_block.lock().expect("not poisoned") = None;
        self.snapshot_project_megamerge(project).await
    }

    /// Extracts local edits (`M..=@`) into a brand-new `Root` run off `main`,
    /// or surfaces [`WorkspaceDependencyBlock`] without mutating any repository
    /// when the edits depend on hunks introduced by an active sibling run
    /// (ADR 0078 §4.3).
    pub async fn start_run_from_project_workspace(
        &self,
        project: &ProjectId,
        title: &str,
        choice: &ModelChoice,
    ) -> anyhow::Result<(Option<RunView>, ProjectWorkspaceSnapshot)> {
        let state = self.project_state(project);
        let _op = state.op_lock.lock().await;
        let repos = self.listed_project_repos(project);
        if repos.is_empty() {
            anyhow::bail!("This project has no repositories");
        }
        let repo_ids: Vec<RepoId> =
            repos.iter().map(|r| r.id.clone()).collect();
        let _permits = self.lock_repos_sorted(&repo_ids).await;

        let (_, included_runs) =
            self.open_project_root_runs_meta(project).await?;
        let new_run = RunId(uuid::Uuid::now_v7().to_string().into());

        // Phase 1: preflight `(trunk, M, @)` across EVERY repo before creating
        // a run or mutating any repo (`new_run` has no `Head::Run`, so
        // `preflight_move_to_run` checks 3-way merge onto `trunk`!).
        let mut blocking_runs_all = BTreeSet::new();
        let mut blocking_paths = Vec::new();
        let mut touched_paths = Vec::new();
        let mut any_clean = false;

        for entry in &repos {
            let repository = entry.slot.repository().await?;
            match repository
                .preflight_move_to_run(
                    project.clone(),
                    entry.mm_dir.clone(),
                    new_run.clone(),
                    included_runs.clone(),
                )
                .await?
            {
                MoveToRunPreflight::Clean { paths, .. } => {
                    any_clean = true;
                    for p in paths {
                        touched_paths.push(if repos.len() > 1 {
                            format!("{}/{p}", entry.name)
                        } else {
                            p
                        });
                    }
                }
                MoveToRunPreflight::Empty { .. } => {}
                MoveToRunPreflight::Conflicted {
                    paths,
                    blocking_runs,
                } => {
                    for p in paths {
                        blocking_paths.push(if repos.len() > 1 {
                            format!("{}/{p}", entry.name)
                        } else {
                            p
                        });
                    }
                    for r in blocking_runs {
                        blocking_runs_all.insert(r);
                    }
                }
            }
        }

        if !blocking_paths.is_empty() {
            let blockers: Vec<RunId> = if blocking_runs_all.is_empty() {
                included_runs.clone()
            } else {
                blocking_runs_all.into_iter().collect()
            };
            *state.dependency_block.lock().expect("not poisoned") =
                Some(WorkspaceDependencyBlock {
                    blocking_runs: blockers,
                    paths: blocking_paths,
                    commit_title: title.trim().to_owned(),
                });
            let snap = self
                .refresh_or_snapshot_locked(project, &state, &repos, true)
                .await?;
            return Ok((None, snap));
        }

        if !any_clean {
            *state.last_notice.lock().expect("not poisoned") =
                Some("No local changes in Workspace to extract.".to_owned());
            let snap = self
                .refresh_or_snapshot_locked(project, &state, &repos, true)
                .await?;
            return Ok((None, snap));
        }

        let commit_message = self
            .resolve_route_commit_message(title, &touched_paths)
            .await;
        let choice = self.models().fit(choice.clone());
        let ws_name = workspace_name(&branch_slug(&commit_message));
        let run_root_dir = self.runs_dir().join(&ws_name);
        tokio::fs::create_dir_all(&run_root_dir).await?;

        // Phase 2: create the new Root run in SQLite + extract commits & mount
        // workspaces across all project repos.
        self.store
            .create_run(&NewRun {
                id: &new_run.0,
                workflow_id: None,
                agent: "coder",
                kind: RunKind::Root,
                model: &choice.model,
                turns: 0,
            })
            .await?;
        self.store.set_title(&new_run.0, &commit_message).await?;

        let host_record = HostRecord {
            project: project.clone(),
            repos: repo_ids.clone(),
            effort: Some(choice.effort.label().to_owned()),
            access: Some(
                self.models().provider_label_for(&choice.model).to_owned(),
            ),
            workspace: Some(run_root_dir.display().to_string()),
            issue: None,
        };
        let user_msg = Message::User(UserMessage {
            content: UserContent::Text(commit_message.clone()),
            timestamp: std::time::SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .map_or(0, |d| d.as_millis() as u64),
        });
        let mut entries = vec![
            Entry::Plugin {
                plugin: HOST_RECORD.to_owned(),
                body: serde_json::to_string(&host_record)?,
            },
            Entry::Message {
                role: "user".to_owned(),
                body: serde_json::to_string(&user_msg)?,
            },
        ];

        let mut with_new = included_runs.clone();
        with_new.push(new_run.clone());

        for (idx, entry) in repos.iter().enumerate() {
            let repository = entry.slot.repository().await?;
            let repo_ws_dir = repository.workspace_dir(&ws_name);
            match repository
                .extract_megamerge_to_new_run(
                    project.clone(),
                    entry.mm_dir.clone(),
                    new_run.clone(),
                    ws_name.clone(),
                    repo_ws_dir.clone(),
                    commit_message.clone(),
                    with_new.clone(),
                )
                .await?
            {
                ExtractToRunOutcome::Extracted {
                    commit_id,
                    change_id,
                    ..
                } => {
                    entering::mount_repo(
                        &run_root_dir,
                        &entry.name,
                        &repo_ws_dir,
                    )?;
                    let link = Link {
                        turn: 1,
                        workspace: ws_name.clone(),
                        commit_id,
                        change_id,
                        changed: true,
                        from: None,
                        snapshot: false,
                        repo: (idx > 0).then(|| entry.id.0.clone()),
                    };
                    entries.push(Entry::Plugin {
                        plugin: WORKSPACE_PLUGIN.to_owned(),
                        body: serde_json::to_string(&link)?,
                    });
                }
                ExtractToRunOutcome::Empty { .. } => {
                    repository.ready_workspace(&ws_name).await?;
                    entering::mount_repo(
                        &run_root_dir,
                        &entry.name,
                        &repo_ws_dir,
                    )?;
                }
                ExtractToRunOutcome::DependsOnRuns { paths, runs } => {
                    anyhow::bail!(
                        "Workspace changes in {} depend on {:?}",
                        paths.join(", "),
                        runs
                    );
                }
            }
        }

        self.store
            .append_turn(&new_run.0, &entries, TurnUsage::default())
            .await?;
        self.store
            .finish_run(&new_run.0, Status::Done, None, None)
            .await?;

        let home_name = repos[0].name.clone();
        let others: Vec<String> =
            repos.iter().skip(1).map(|r| r.name.clone()).collect();
        self.session(&new_run, |s| {
            s.repo = Some(home_name);
            s.others = others;
            s.workspace = Some(ws_name);
            s.choice = Some(choice.clone());
        });

        let record = self
            .store
            .run(&new_run.0)
            .await?
            .ok_or_else(|| anyhow::anyhow!("No run {}", new_run.0))?;
        let mut view =
            super::history::stored_view(&self.store, &record).await?;
        self.fill_context_window(&mut view, &self.models());

        *state.dependency_block.lock().expect("not poisoned") = None;
        *state.last_notice.lock().expect("not poisoned") = None;

        let snap = self
            .refresh_or_snapshot_locked(project, &state, &repos, false)
            .await?;
        Ok((Some(view), snap))
    }

    /// Creates a new `Fork` run off `parent_run` and routes local Workspace
    /// edits (`M..=@`) onto that fork when `Start new run` detected a
    /// dependency on `parent_run` (ADR 0078 §4.3).
    pub async fn fork_run_from_workspace_dependency(
        &self,
        project: &ProjectId,
        parent_run: &RunId,
        title: &str,
        choice: &ModelChoice,
    ) -> anyhow::Result<(Option<RunView>, ProjectWorkspaceSnapshot)> {
        let state = self.project_state(project);
        let _op = state.op_lock.lock().await;
        let repos = self.listed_project_repos(project);
        if repos.is_empty() {
            anyhow::bail!("This project has no repositories");
        }
        let repo_ids: Vec<RepoId> =
            repos.iter().map(|r| r.id.clone()).collect();
        let _permits = self.lock_repos_sorted(&repo_ids).await;

        let (metas, included_runs) =
            self.open_project_root_runs_meta(project).await?;

        // Preflight routing `M..=@` onto `parent_run` across all repos first.
        let mut touched_paths = Vec::new();
        let mut preflight_conflicts = Vec::new();
        for entry in &repos {
            let repository = entry.slot.repository().await?;
            match repository
                .preflight_move_to_run(
                    project.clone(),
                    entry.mm_dir.clone(),
                    parent_run.clone(),
                    included_runs.clone(),
                )
                .await?
            {
                MoveToRunPreflight::Clean { paths, .. } => {
                    for p in paths {
                        touched_paths.push(if repos.len() > 1 {
                            format!("{}/{p}", entry.name)
                        } else {
                            p
                        });
                    }
                }
                MoveToRunPreflight::Empty { .. } => {}
                MoveToRunPreflight::Conflicted {
                    paths,
                    blocking_runs,
                } => {
                    preflight_conflicts.push((
                        entry.name.clone(),
                        paths,
                        blocking_runs,
                    ));
                }
            }
        }

        if !preflight_conflicts.is_empty() {
            let notice =
                self.format_move_conflict_notice(&metas, &preflight_conflicts);
            *state.last_notice.lock().expect("not poisoned") = Some(notice);
            let snap = self
                .refresh_or_snapshot_locked(project, &state, &repos, true)
                .await?;
            return Ok((None, snap));
        }
        if touched_paths.is_empty() {
            *state.dependency_block.lock().expect("not poisoned") = None;
            let snap = self
                .refresh_or_snapshot_locked(project, &state, &repos, true)
                .await?;
            return Ok((None, snap));
        }

        let (fork_source, fork_seq, fork_link) =
            self.fork_point(parent_run, None).await?.ok_or_else(|| {
                anyhow::anyhow!(
                    "{} has no committed turn to fork from yet",
                    parent_run.0
                )
            })?;

        let commit_message = self
            .resolve_route_commit_message(title, &touched_paths)
            .await;
        let choice = self.models().fit(choice.clone());
        let fork_run = RunId(uuid::Uuid::now_v7().to_string().into());
        let ws_name = workspace_name(&branch_slug(&commit_message));
        let run_root_dir = self.runs_dir().join(&ws_name);
        tokio::fs::create_dir_all(&run_root_dir).await?;

        self.store
            .create_run(&NewRun {
                id: &fork_run.0,
                workflow_id: None,
                agent: "coder",
                kind: RunKind::Fork {
                    parent: fork_source.0.to_string(),
                    fork_seq,
                },
                model: &choice.model,
                turns: i64::from(fork_link.turn),
            })
            .await?;
        self.store.set_title(&fork_run.0, &commit_message).await?;

        let host_record = HostRecord {
            project: project.clone(),
            repos: repo_ids.clone(),
            effort: Some(choice.effort.label().to_owned()),
            access: Some(
                self.models().provider_label_for(&choice.model).to_owned(),
            ),
            workspace: Some(run_root_dir.display().to_string()),
            issue: self.issue_of(parent_run).await,
        };
        let user_msg = Message::User(UserMessage {
            content: UserContent::Text(commit_message.clone()),
            timestamp: std::time::SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .map_or(0, |d| d.as_millis() as u64),
        });
        let mut entries = vec![
            Entry::Plugin {
                plugin: HOST_RECORD.to_owned(),
                body: serde_json::to_string(&host_record)?,
            },
            Entry::Message {
                role: "user".to_owned(),
                body: serde_json::to_string(&user_msg)?,
            },
        ];

        for (idx, entry) in repos.iter().enumerate() {
            let repository = entry.slot.repository().await?;
            let repo_ws_dir = repository.workspace_dir(&ws_name);
            repository
                .ready_fork_workspace(&ws_name, parent_run)
                .await?;
            entering::mount_repo(&run_root_dir, &entry.name, &repo_ws_dir)?;

            // Mint the routed changes onto `fork_run` (not in `included_runs`,
            // so `M` stays a merge of `Root` runs only while `megamerge@` clears!).
            if let MoveToRunOutcome::Moved {
                commit_id,
                change_id,
                ..
            } = repository
                .move_megamerge_to_run(
                    project.clone(),
                    entry.mm_dir.clone(),
                    fork_run.clone(),
                    Some(repo_ws_dir),
                    commit_message.clone(),
                    included_runs.clone(),
                )
                .await?
            {
                let link = Link {
                    turn: fork_link.turn + 1,
                    workspace: ws_name.clone(),
                    commit_id,
                    change_id,
                    changed: true,
                    from: None,
                    snapshot: false,
                    repo: (idx > 0).then(|| entry.id.0.clone()),
                };
                entries.push(Entry::Plugin {
                    plugin: WORKSPACE_PLUGIN.to_owned(),
                    body: serde_json::to_string(&link)?,
                });
            }
        }

        self.store
            .append_turn(&fork_run.0, &entries, TurnUsage::default())
            .await?;
        self.store
            .finish_run(&fork_run.0, Status::Done, None, None)
            .await?;

        let home_name = repos[0].name.clone();
        let others: Vec<String> =
            repos.iter().skip(1).map(|r| r.name.clone()).collect();
        self.session(&fork_run, |s| {
            s.repo = Some(home_name);
            s.others = others;
            s.workspace = Some(ws_name);
            s.choice = Some(choice.clone());
        });

        let record = self
            .store
            .run(&fork_run.0)
            .await?
            .ok_or_else(|| anyhow::anyhow!("No run {}", fork_run.0))?;
        let mut view = super::history::stored_view(&self.store, &record)
            .await?
            .with_origin(Origin::Fork {
                from: fork_source,
                turn: fork_link.turn,
            });
        self.fill_context_window(&mut view, &self.models());

        *state.dependency_block.lock().expect("not poisoned") = None;
        *state.last_notice.lock().expect("not poisoned") = None;

        let snap = self
            .refresh_or_snapshot_locked(project, &state, &repos, false)
            .await?;
        Ok((Some(view), snap))
    }

    /// Fetches `origin/<default-branch>` across `project`'s remote repositories
    /// and atomically rebases all clean idle included runs onto the updated
    /// `main`, recording any conflicted idle runs in
    /// `origin_sync.main_conflicted_runs` (ADR 0078 §4.1).
    pub async fn update_project_from_main(
        &self,
        project: &ProjectId,
    ) -> anyhow::Result<ProjectWorkspaceSnapshot> {
        let repos_for_fetch = self.listed_project_repos(project);
        for entry in &repos_for_fetch {
            if entry.slot.local.is_none()
                && self.forge_of(&entry.name).is_some()
            {
                let _ = self.update_repo(&entry.name).await;
            }
        }

        let state = self.project_state(project);
        let _op = state.op_lock.lock().await;
        let repos = self.listed_project_repos(project);
        let repo_ids: Vec<RepoId> =
            repos.iter().map(|r| r.id.clone()).collect();
        let _permits = self.lock_repos_sorted(&repo_ids).await;

        let (metas, included_runs) =
            self.open_project_root_runs_meta(project).await?;
        if repos.is_empty() {
            return Ok(self.publish_project_snapshot(
                project,
                &state,
                &repos,
                &metas,
                &[],
            ));
        }

        let idle_runs: Vec<RunId> = metas
            .iter()
            .filter(|m| !m.excluded && !m.running && !self.is_running(&m.run))
            .map(|m| m.run.clone())
            .collect();

        let mut conflicted_map: BTreeMap<RunId, BTreeSet<String>> =
            BTreeMap::new();
        let mut per_repo = Vec::with_capacity(repos.len());

        for entry in &repos {
            let repository = entry.slot.repository().await?;
            let outcome = repository
                .update_megamerge_from_main(
                    project.clone(),
                    entry.mm_dir.clone(),
                    idle_runs.clone(),
                    included_runs.clone(),
                )
                .await?;
            for (run_id, paths) in outcome.conflicted_runs {
                let set = conflicted_map.entry(run_id).or_default();
                for p in paths {
                    set.insert(if repos.len() > 1 {
                        format!("{}/{p}", entry.name)
                    } else {
                        p
                    });
                }
            }
            per_repo.push((entry.clone(), repository, outcome.status));
        }

        *state.main_conflicted_runs.lock().expect("not poisoned") =
            conflicted_map
                .into_iter()
                .map(|(r, paths)| (r, paths.into_iter().collect()))
                .collect();
        *state.last_notice.lock().expect("not poisoned") = None;

        self.build_and_publish_snapshot(
            project, &state, &repos, &metas, &per_repo,
        )
        .await
    }

    /// Rebases an idle `main`-conflicted `run` onto `main` across `project`'s
    /// repositories (materializing conflict markers inside `run`'s own
    /// workspace so `run` can resolve them) and refreshes `M` (ADR 0078 §4.1).
    pub async fn rebase_conflicted_workspace_run(
        &self,
        project: &ProjectId,
        run: &RunId,
    ) -> anyhow::Result<(Vec<String>, ProjectWorkspaceSnapshot)> {
        self.settle(run).await;
        if self.is_running(run) {
            anyhow::bail!(
                "{} is currently running; wait for its turn to finish",
                run.0
            );
        }

        let state = self.project_state(project);
        let _op = state.op_lock.lock().await;
        let repos = self.listed_project_repos(project);
        let repo_ids: Vec<RepoId> =
            repos.iter().map(|r| r.id.clone()).collect();
        let _permits = self.lock_repos_sorted(&repo_ids).await;

        let (metas, included_runs) =
            self.open_project_root_runs_meta(project).await?;
        let mut all_conflicts = Vec::new();
        let mut per_repo = Vec::with_capacity(repos.len());

        for entry in &repos {
            let repository = entry.slot.repository().await?;
            let (conflicts, status) = repository
                .rebase_run_onto_main(
                    project.clone(),
                    entry.mm_dir.clone(),
                    run.clone(),
                    included_runs.clone(),
                )
                .await?;
            for p in conflicts {
                all_conflicts.push(if repos.len() > 1 {
                    format!("{}/{p}", entry.name)
                } else {
                    p
                });
            }
            per_repo.push((entry.clone(), repository, status));
        }

        state
            .main_conflicted_runs
            .lock()
            .expect("not poisoned")
            .retain(|(r, _)| r != run);

        let snap = self
            .build_and_publish_snapshot(
                project, &state, &repos, &metas, &per_repo,
            )
            .await?;
        Ok((all_conflicts, snap))
    }

    /// Runs an integration-scoped agent inside `<data>/projects/<id>/workspace/`
    /// (with file/coding tools only — zero VCS branch tools, zero `spawn`, and
    /// an ephemeral in-memory store so `runs.db` and sibling PR branches are
    /// never touched), then folds the resolved files into `M` via
    /// [`Repository::resolve_megamerge_from_working_copy`] (ADR 0078 §5).
    pub async fn resolve_project_workspace_with_agent(
        &self,
        project: &ProjectId,
        choice: &ModelChoice,
    ) -> anyhow::Result<ProjectWorkspaceSnapshot> {
        if !self.given_llm && !self.signed_in() {
            anyhow::bail!(
                "heiko has no model plan to run on. Sign in to a provider on \
                 the Models screen and try again."
            );
        }

        let state = self.project_state(project);
        if state.resolving_with_agent.swap(true, Ordering::SeqCst) {
            return self.snapshot_project_megamerge(project).await;
        }

        struct ResetFlag(Arc<ProjectState>);
        impl Drop for ResetFlag {
            fn drop(&mut self) {
                self.0.resolving_with_agent.store(false, Ordering::SeqCst);
            }
        }
        let _reset = ResetFlag(state.clone());

        // Publish `resolving_with_agent = true` and ensure conflict markers are
        // materialized on disk.
        let initial = self.refresh_project_megamerge(project).await?;
        if initial.conflicts.is_empty() {
            return Ok(initial);
        }

        let repos = self.listed_project_repos(project);
        let Some(first) = repos.first() else {
            return Ok(initial);
        };
        let ws_root = self.config.project_workspace_dir(project);
        let choice = self.models().fit(choice.clone());
        let registered = self.registered(&first.slot).await;
        let kind = heiko_ui_plugin::RunKind::SubAgent;

        let mounted: Vec<_> = repos
            .iter()
            .map(|r| (self.repo_ctx(&r.slot), r.mm_dir.clone()))
            .collect();
        let others_ctx: Vec<_> = repos
            .iter()
            .skip(1)
            .map(|r| self.repo_ctx(&r.slot))
            .collect();
        let run_repos = heiko_ui_plugin::RunRepos::mounted(mounted);
        let plain_ws = entering::PlainWorkspace::new(
            self.config.project_dir(project),
            "workspace".to_owned(),
        )?;

        let services = Services::default()
            .offer(names::TURN_HOOKS, plain_ws.turns())
            .offer(
                names::WORKSPACE_DIR,
                heiko_ui_plugin::WorkspaceDir(ws_root.clone()),
            )
            .offer(names::RUN_REPOS, run_repos)
            .offer(names::RUN_COMMANDS, heiko_ui_plugin::RunCommands::Direct);

        let run_ctx = registered.run(kind, &choice, services, &others_ctx);
        let window = self
            .models()
            .find(&choice.model)
            .map(|o| o.context)
            .or_else(|| find(&choice.model).map(|m| m.context_window));
        let mut agent = self
            .base
            .clone()
            .instructions(
                "You are resolving integration conflicts inside a project's \
                 combined Workspace. Edit only the conflicted files in place \
                 to remove conflict markers while preserving both runs' intent. \
                 Never run git push, jj push, or modify files outside this \
                 workspace directory.",
            )
            .model(&choice.model)
            .context_window(window);
        if let Some(effort) = choice.effort.reasoning() {
            agent = agent.reasoning(effort);
        }
        // `PlainWorkspace::agent_plugins()` is empty, so `on_workspace` attaches
        // file/coding tools rooted at `<data>/projects/<id>/workspace/` without
        // exposing `vcs_commit`, `vcs_land`, or `spawn`.
        agent = registered.on_workspace(agent, &plain_ws, &run_ctx).await?;

        let conflict_lines: Vec<String> = initial
            .conflicts
            .iter()
            .map(|c| format!("- `{}/{}`", c.repo, c.path))
            .collect();
        let prompt = format!(
            "Resolve the integration conflict markers in the following Workspace files:\n{}\n\
             Each repository is a subdirectory under `{}`.",
            conflict_lines.join("\n"),
            ws_root.display()
        );

        let ephemeral_store: Store =
            Arc::new(EphemeralResolveBackend::default());
        agent
            .start(Input::new(prompt), &ephemeral_store)
            .outcome()
            .await
            .map_err(|e| anyhow::anyhow!("Conflict resolution failed: {e}"))?;

        // Fold resolved working-copy files into `M` across every project repo.
        let _op = state.op_lock.lock().await;
        let repos = self.listed_project_repos(project);
        let repo_ids: Vec<RepoId> =
            repos.iter().map(|r| r.id.clone()).collect();
        let _permits = self.lock_repos_sorted(&repo_ids).await;
        let (metas, included_runs) =
            self.open_project_root_runs_meta(project).await?;

        let mut per_repo = Vec::with_capacity(repos.len());
        for entry in &repos {
            let repository = entry.slot.repository().await?;
            let status = repository
                .resolve_megamerge_from_working_copy(
                    project.clone(),
                    entry.mm_dir.clone(),
                    included_runs.clone(),
                )
                .await?;
            per_repo.push((entry.clone(), repository, status));
        }

        state.resolving_with_agent.store(false, Ordering::SeqCst);
        *state.last_notice.lock().expect("not poisoned") = None;
        self.build_and_publish_snapshot(
            project, &state, &repos, &metas, &per_repo,
        )
        .await
    }

    /// Provisions `project`'s megamerge workspace on disk if needed and returns
    /// the local directory `Open terminal` should open (ADR 0078 §1).
    pub async fn resolve_project_terminal_dir(
        &self,
        project: &ProjectId,
        repo: Option<&str>,
    ) -> anyhow::Result<PathBuf> {
        let _ = self.refresh_project_megamerge(project).await?;
        let repos = self.listed_project_repos(project);
        let repo_names: Vec<String> =
            repos.iter().map(|r| r.name.clone()).collect();
        if let Some(requested) = repo {
            if let Some(found) = repos.iter().find(|r| r.name == requested) {
                return Ok(found.mm_dir.clone());
            }
            anyhow::bail!("No repository `{requested}` in this project");
        }
        self.config
            .project_interactive_dir(project, &repo_names)
            .ok_or_else(|| anyhow::anyhow!("This project has no repositories"))
    }

    /// Provisions `project`'s megamerge workspace on disk (writing
    /// `<workspace>/<project>.code-workspace` for 2+ repository projects) and
    /// returns `(dir, optional_file)` for `Open in editor` (ADR 0078 §1).
    pub async fn resolve_project_editor_target(
        &self,
        project: &ProjectId,
        file: Option<&(String, String)>,
    ) -> anyhow::Result<(PathBuf, Option<PathBuf>)> {
        let _ = self.refresh_project_megamerge(project).await?;
        let repos = self.listed_project_repos(project);
        let repo_names: Vec<String> =
            repos.iter().map(|r| r.name.clone()).collect();
        let dir = self
            .config
            .project_interactive_dir(project, &repo_names)
            .ok_or_else(|| {
                anyhow::anyhow!("This project has no repositories")
            })?;

        if let Some((repo_name, rel_path)) = file {
            let repo_entry = repos
                .iter()
                .find(|r| &r.name == repo_name)
                .ok_or_else(|| {
                    anyhow::anyhow!(
                        "No repository `{repo_name}` in this project"
                    )
                })?;
            return Ok((dir, Some(repo_entry.mm_dir.join(rel_path))));
        }

        if repos.len() >= 2 {
            let project_name = self
                .catalog_state()
                .list
                .project(project)
                .map(|p| p.name.clone())
                .unwrap_or_else(|| project.0.clone());
            let slug = sanitize_code_workspace_slug(&project_name);
            let ws_file = self
                .config
                .project_workspace_dir(project)
                .join(format!("{slug}.code-workspace"));
            let folders: Vec<serde_json::Value> = repo_names
                .iter()
                .map(|name| serde_json::json!({ "path": name }))
                .collect();
            let doc = serde_json::json!({
                "folders": folders,
                "settings": {}
            });
            let bytes = serde_json::to_vec_pretty(&doc)?;
            write_atomic(&ws_file, &bytes).await?;
            return Ok((dir, Some(ws_file)));
        }

        Ok((dir, None))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fingerprint_detects_source_edits_and_skips_ignored_build_and_vcs_dirs() {
        let tmp = tempfile::tempdir().unwrap();
        let ws = tmp.path();
        let api = ws.join("api");
        std::fs::create_dir_all(api.join("src")).unwrap();
        std::fs::write(api.join("src/lib.rs"), "pub fn v() -> u32 { 1 }\n")
            .unwrap();

        let repos = vec!["api".to_owned()];
        let fp1 = compute_project_workspace_fingerprint(ws, &repos);
        assert_eq!(fp1, compute_project_workspace_fingerprint(ws, &repos));

        // Churn inside every ignored directory must produce zero fingerprint delta.
        for ignored in IGNORED_WATCH_DIRS {
            let dir = api.join(ignored).join("nested");
            std::fs::create_dir_all(&dir).unwrap();
            std::fs::write(dir.join("blob.bin"), vec![42u8; 256]).unwrap();
        }
        let fp_after_ignored =
            compute_project_workspace_fingerprint(ws, &repos);
        assert_eq!(
            fp1, fp_after_ignored,
            "ignored VCS/build churn must not alter workspace fingerprint"
        );

        // Saving a real source file changes the fingerprint immediately.
        std::fs::write(api.join("src/lib.rs"), "pub fn v() -> u32 { 222 }\n")
            .unwrap();
        let fp2 = compute_project_workspace_fingerprint(ws, &repos);
        assert_ne!(fp1, fp2);
    }

    #[test]
    fn sanitize_code_workspace_slug_normalizes_names() {
        assert_eq!(
            sanitize_code_workspace_slug("Bizup Platform"),
            "bizup-platform"
        );
        assert_eq!(sanitize_code_workspace_slug("  ---  "), "project");
        assert_eq!(sanitize_code_workspace_slug("tau_agent-2"), "tau_agent-2");
    }
}

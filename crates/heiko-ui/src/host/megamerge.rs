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
        ManualConflictChoice,
        MegamergeStatus,
        MoveToRunOutcome,
        MoveToRunPreflight,
        PinnedPatch,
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
        ProjectWorkspaceOmittedFile,
        ProjectWorkspaceRun,
        ProjectWorkspaceSnapshot,
        QueuedWorkspaceRoute,
        WorkspaceDependencyBlock,
        WorkspaceDiscardScope,
        WorkspaceOriginSync,
        WorkspaceRepoEditIdentity,
        WorkspaceRunStatus,
    },
    view::{HEIKO_MESSAGE_RECORD, Origin, RunView},
};

use super::{
    megamerge_coordinator::{
        PendingWorkspaceOp,
        PendingWorkspaceOpKind,
        PendingWorkspaceRepoStep,
        QueuedRouteState,
        RefreshBackoff,
        RefreshEligibility,
    },
    *,
};

/// Maximum number of hunk lines included in an inline conflict or dirty
/// [`UiFileDiff`] carried inside [`ProjectWorkspaceSnapshot`] so CBOR wire
/// replication to `heiko-phone` stays bounded (ADR 0078 §6).
const MAX_INLINE_DIFF_LINES: usize = 200;

/// Maximum UTF-8 bytes retained for any single diff line before truncation.
const MAX_DIFF_LINE_BYTES: usize = 4 * 1024;

/// Maximum UTF-8 bytes retained for any single inline diff inside a snapshot.
const MAX_INLINE_FILE_DIFF_BYTES: usize = 32 * 1024;

/// Maximum UTF-8 bytes retained for a single on-demand combined file diff.
const MAX_ON_DEMAND_FILE_DIFF_BYTES: usize = 512 * 1024;

/// Aggregate inline diff byte budget across all conflicts and dirty files in
/// one [`ProjectWorkspaceSnapshot`] (well under the 16 MiB WebSocket cap).
const MAX_SNAPSHOT_INLINE_DIFF_BYTES: usize = 2 * 1024 * 1024;

/// Durable atomic journal file name written under `<project_dir>/` before
/// multi-repository Workspace move/extract/fork mutations.
const PENDING_WORKSPACE_OP_FILE: &str = "pending-workspace-op.json";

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
    /// turn to settle, coupled atomically with its pinned per-repo patches.
    pub(crate) queued_route: Mutex<QueuedRouteState>,
    /// Active sibling-dependency prompt surfaced by `Start new run`.
    pub(crate) dependency_block: Mutex<Option<WorkspaceDependencyBlock>>,
    /// Idle included runs that conflicted with `main` on the latest
    /// `Update from main`.
    pub(crate) main_conflicted_runs: Mutex<Vec<(RunId, Vec<String>)>>,
    /// Per-repository fetch errors recorded during the latest `Update from main`.
    pub(crate) fetch_errors: Mutex<Vec<(String, String)>>,
    /// Whether an integration-scoped conflict resolution agent turn is running.
    pub(crate) resolving_with_agent: AtomicBool,
    /// Latest user-facing notice shown on the Workspace screen.
    pub(crate) last_notice: Mutex<Option<String>>,
    /// Latest authoritative snapshot built for this project.
    pub(crate) last_snapshot: Mutex<Option<ProjectWorkspaceSnapshot>>,
    /// Baseline filesystem tree fingerprint captured after the latest host
    /// checkout or watcher snapshot so host checkouts do not self-trigger.
    pub(crate) last_disk_fingerprint: Mutex<Option<u64>>,
    /// Tracked paths living under watcher-ignored directory names (e.g.
    /// `build/config.toml`), keyed by repository name.
    pub(crate) tracked_ignored_paths: Mutex<BTreeMap<String, Vec<String>>>,
    /// Exponential backoff / pause state for persistent refresh failures.
    pub(crate) backoff: Mutex<RefreshBackoff>,
    /// The newest exclusion asked for each run and not yet applied,
    /// recorded in event order by the host event loop before it spawns the
    /// job that applies it. A job applies what is here, never what it was
    /// spawned with, so jobs that run out of order cannot apply a stale
    /// value.
    pub(crate) desired_excluded: Mutex<HashMap<RunId, bool>>,
}

impl ProjectState {
    pub(crate) fn mark_dirty(&self) {
        self.wanted_seq.fetch_add(1, Ordering::SeqCst);
        self.backoff.lock().expect("not poisoned").mark_dirty();
    }

    pub(crate) fn reset_backoff(&self) {
        self.backoff.lock().expect("not poisoned").reset();
    }

    pub(crate) fn record_refresh_failure(&self, attempted_seq: u64) {
        self.backoff
            .lock()
            .expect("not poisoned")
            .record_failure(attempted_seq, tokio::time::Instant::now());
    }

    fn clear_queued_route(&self) {
        self.queued_route.lock().expect("not poisoned").clear();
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
/// entries inside `<workspace_root>/<repo_name>/` for `repo_names`, plus any
/// tracked files living under ignored-name directories (`tracked_ignored_paths`),
/// hashing Unix executable bits and exact symlink target bytes.
pub(crate) fn compute_project_workspace_fingerprint(
    workspace_root: &Path,
    repo_names: &[String],
    tracked_ignored_paths: &BTreeMap<String, Vec<String>>,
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

    #[cfg(unix)]
    fn exec_bits(meta: &std::fs::Metadata) -> u32 {
        use std::os::unix::fs::PermissionsExt as _;
        meta.permissions().mode() & 0o111
    }

    #[cfg(not(unix))]
    fn exec_bits(_meta: &std::fs::Metadata) -> u32 {
        0
    }

    type FingerprintEntry = (String, u8, u32, u64, u128, Vec<u8>);

    fn stat_entry(
        rel: String,
        path: &Path,
        ft: std::fs::FileType,
        out: &mut Vec<FingerprintEntry>,
    ) {
        if ft.is_symlink() {
            let target_bytes = std::fs::read_link(path)
                .map(|t| t.as_os_str().as_encoded_bytes().to_vec())
                .unwrap_or_default();
            out.push((rel, 2, 0, target_bytes.len() as u64, 0, target_bytes));
        } else if let Ok(meta) = std::fs::symlink_metadata(path) {
            let mtime_nanos = meta
                .modified()
                .ok()
                .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
                .map_or(0, |d| d.as_nanos());
            out.push((
                rel,
                0,
                exec_bits(&meta),
                meta.len(),
                mtime_nanos,
                Vec::new(),
            ));
        }
    }

    fn walk_dir(base: &Path, dir: &Path, out: &mut Vec<FingerprintEntry>) {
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
                out.push((rel, 1, 0, 0, 0, Vec::new()));
                walk_dir(base, &path, out);
            } else {
                stat_entry(rel, &path, ft, out);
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
        if let Some(tracked) = tracked_ignored_paths.get(&repo) {
            let mut sorted_tracked = tracked.clone();
            sorted_tracked.sort();
            sorted_tracked.dedup();
            for rel in sorted_tracked {
                // Never inspect `.jj` or `.git` metadata.
                if rel.split('/').any(|c| c == ".jj" || c == ".git") {
                    continue;
                }
                let full = repo_dir.join(&rel);
                if let Ok(meta) = std::fs::symlink_metadata(&full) {
                    stat_entry(rel, &full, meta.file_type(), &mut items);
                } else {
                    // Tracked file was deleted on disk.
                    items.push((rel, 3, 0, 0, 0, Vec::new()));
                }
            }
        }
        for (rel, kind, mode_bits, len, mtime, target) in items {
            hash_bytes(&mut hash, rel.as_bytes());
            hash_bytes(&mut hash, &[0x00, kind]);
            hash_bytes(&mut hash, &mode_bits.to_le_bytes());
            hash_u64(&mut hash, len);
            hash_bytes(&mut hash, &mtime.to_le_bytes());
            if !target.is_empty() {
                hash_bytes(&mut hash, &[0xfe]);
                hash_bytes(&mut hash, &target);
            }
        }
    }
    hash
}

fn truncate_utf8_bytes(s: &str, max_bytes: usize) -> (String, bool) {
    if s.len() <= max_bytes {
        return (s.to_owned(), false);
    }
    let ellipsis = "\u{2026}";
    let budget = max_bytes.saturating_sub(ellipsis.len());
    let mut end = budget.min(s.len());
    while end > 0 && !s.is_char_boundary(end) {
        end -= 1;
    }
    let mut out = String::with_capacity(end + ellipsis.len());
    out.push_str(&s[..end]);
    out.push_str(ellipsis);
    (out, true)
}

fn convert_vcs_diff(
    vcs_diff: &VcsFileDiff,
    cap_lines: Option<usize>,
    max_file_bytes: usize,
) -> (UiFileDiff, usize) {
    let parsed = parse_files(&vcs_diff.text);
    let mut ui = parsed.into_iter().next().unwrap_or_else(|| UiFileDiff {
        path: vcs_diff.path.clone(),
        kind: vcs_diff.kind,
        hunks: Vec::new(),
        added: vcs_diff.added,
        removed: vcs_diff.removed,
        binary: vcs_diff.text.contains("Binary files "),
        old_mode: None,
        new_mode: None,
        truncated: false,
    });
    ui.path = vcs_diff.path.clone();
    ui.kind = vcs_diff.kind;
    ui.added = vcs_diff.added;
    ui.removed = vcs_diff.removed;

    let mut remaining_lines = cap_lines.unwrap_or(usize::MAX);
    let mut used_bytes = 0usize;
    let mut truncated = false;
    let mut capped: Vec<Hunk> = Vec::new();

    for hunk in ui.hunks {
        if remaining_lines == 0 || used_bytes >= max_file_bytes {
            truncated = true;
            break;
        }
        let header_bytes = hunk.header.len();
        if used_bytes.saturating_add(header_bytes) > max_file_bytes
            && !capped.is_empty()
        {
            truncated = true;
            break;
        }
        used_bytes = used_bytes.saturating_add(header_bytes);

        let mut kept_lines = Vec::new();
        for mut line in hunk.lines {
            if remaining_lines == 0 {
                truncated = true;
                break;
            }
            let (bounded_text, line_cut) =
                truncate_utf8_bytes(&line.text, MAX_DIFF_LINE_BYTES);
            if line_cut {
                truncated = true;
            }
            let line_cost = bounded_text.len() + 16;
            if used_bytes.saturating_add(line_cost) > max_file_bytes {
                truncated = true;
                if kept_lines.is_empty() && capped.is_empty() {
                    let avail = max_file_bytes.saturating_sub(used_bytes);
                    if avail > 16 {
                        let (partial, _) =
                            truncate_utf8_bytes(&bounded_text, avail - 16);
                        line.text = partial;
                        used_bytes = max_file_bytes;
                        kept_lines.push(line);
                    }
                }
                break;
            }
            line.text = bounded_text;
            used_bytes = used_bytes.saturating_add(line_cost);
            remaining_lines = remaining_lines.saturating_sub(1);
            kept_lines.push(line);
        }
        if !kept_lines.is_empty() {
            capped.push(Hunk {
                header: hunk.header,
                lines: kept_lines,
            });
        }
        if truncated {
            break;
        }
    }
    ui.hunks = capped;
    ui.truncated = truncated;
    (ui, used_bytes)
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
    // and `TurnHooks::on_commit`) with per-project exponential backoff and
    // bounded retries so a broken checkout never spin-loops or starves healthy
    // projects.
    {
        let wanted = host.megamerge_wanted.clone();
        let host_weak = Arc::downgrade(host);
        let closed = closed.clone();
        host.runtime.spawn(async move {
            let mut next_wakeup: Option<tokio::time::Instant> = None;
            loop {
                match next_wakeup.take() {
                    Some(deadline) => {
                        tokio::select! {
                            biased;
                            () = closed.cancelled() => return,
                            () = wanted.notified() => {}
                            () = tokio::time::sleep_until(deadline) => {}
                        }
                    }
                    None => {
                        tokio::select! {
                            biased;
                            () = closed.cancelled() => return,
                            () = wanted.notified() => {}
                        }
                    }
                }
                loop {
                    let Some(host) = host_weak.upgrade() else {
                        return;
                    };
                    let now = tokio::time::Instant::now();
                    let (due_projects, earliest_retry): (
                        Vec<(ProjectId, u64)>,
                        Option<tokio::time::Instant>,
                    ) = {
                        let states =
                            host.project_states.lock().expect("not poisoned");
                        let mut due = Vec::new();
                        let mut earliest: Option<tokio::time::Instant> = None;
                        for (id, st) in states.iter() {
                            let w_seq = st.wanted_seq.load(Ordering::SeqCst);
                            let d_seq = st.done_seq.load(Ordering::SeqCst);
                            let bo = st.backoff.lock().expect("not poisoned");
                            match bo.poll_eligibility(w_seq, d_seq, now) {
                                RefreshEligibility::Clean
                                | RefreshEligibility::Paused => {}
                                RefreshEligibility::WaitingUntil(retry_at) => {
                                    earliest = Some(match earliest {
                                        Some(prev) => prev.min(retry_at),
                                        None => retry_at,
                                    });
                                }
                                RefreshEligibility::Due(seq) => {
                                    due.push((id.clone(), seq));
                                }
                            }
                        }
                        (due, earliest)
                    };
                    if due_projects.is_empty() {
                        next_wakeup = earliest_retry;
                        break;
                    }
                    for (project, attempted_seq) in due_projects {
                        if closed.is_cancelled() {
                            return;
                        }
                        let st = host.project_state(&project);
                        match host.refresh_project_megamerge(&project).await {
                            Ok(snap) if snap.repo_errors.is_empty() => {
                                st.reset_backoff();
                            }
                            Ok(_) => {
                                // Partial/per-repo failure was surfaced on the
                                // snapshot; back off and cap automatic retries.
                                st.record_refresh_failure(attempted_seq);
                            }
                            Err(error) => {
                                eprintln!(
                                    "heiko-ui: cannot refresh workspace for {}: {error:#}",
                                    project.0
                                );
                                st.record_refresh_failure(attempted_seq);
                            }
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
                type WatchedProject = (
                    ProjectId,
                    PathBuf,
                    Vec<String>,
                    BTreeMap<String, Vec<String>>,
                    Option<u64>,
                );
                let watched: Vec<WatchedProject> = {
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
                            let pstate = host.project_state(&proj.id);
                            let baseline = *pstate
                                .last_disk_fingerprint
                                .lock()
                                .expect("not poisoned");
                            let tracked_ignored = pstate
                                .tracked_ignored_paths
                                .lock()
                                .expect("not poisoned")
                                .clone();
                            Some((
                                proj.id.clone(),
                                ws_root,
                                repo_names,
                                tracked_ignored,
                                baseline,
                            ))
                        })
                        .collect()
                };
                drop(host);

                for (project, ws_root, repo_names, tracked_ignored, baseline) in
                    watched
                {
                    if closed.is_cancelled() {
                        return;
                    }
                    let Ok(fp) = tokio::task::spawn_blocking(move || {
                        compute_project_workspace_fingerprint(
                            &ws_root,
                            &repo_names,
                            &tracked_ignored,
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
        if snap.repo_errors.is_empty() {
            state.done_seq.fetch_max(target_seq, Ordering::SeqCst);
            state.reset_backoff();
        }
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
        if snap.repo_errors.is_empty() {
            state.done_seq.fetch_max(target_seq, Ordering::SeqCst);
            state.reset_backoff();
        }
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
        let mut repo_errors: Vec<(String, String)> = Vec::new();
        for entry in repos {
            let repository = match entry.slot.repository().await {
                Ok(repo) => repo,
                Err(err) => {
                    repo_errors.push((entry.name.clone(), format!("{err:#}")));
                    continue;
                }
            };
            let res = if snapshot_only {
                repository
                    .snapshot_megamerge(
                        project.clone(),
                        entry.mm_dir.clone(),
                        included_runs.clone(),
                    )
                    .await
            } else {
                repository
                    .refresh_megamerge(
                        project.clone(),
                        entry.mm_dir.clone(),
                        included_runs.clone(),
                    )
                    .await
            };
            match res {
                Ok(status) => {
                    per_repo.push((entry.clone(), repository, status))
                }
                Err(err) => {
                    repo_errors.push((entry.name.clone(), format!("{err:#}")));
                }
            }
        }

        self.build_and_publish_snapshot(
            project,
            state,
            repos,
            &metas,
            &per_repo,
            repo_errors,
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
        repo_errors: Vec<(String, String)>,
    ) -> anyhow::Result<ProjectWorkspaceSnapshot> {
        let mut conflicts = Vec::new();
        let mut dirty_files = Vec::new();
        let mut dirty_added = 0usize;
        let mut dirty_removed = 0usize;
        let mut user_commits_above_megamerge = 0usize;
        let mut combined_files = Vec::new();
        let mut repo_revisions: BTreeMap<String, (String, String)> =
            BTreeMap::new();
        let mut repo_edit_identities: BTreeMap<
            String,
            WorkspaceRepoEditIdentity,
        > = BTreeMap::new();
        let mut omitted_large_files: Vec<ProjectWorkspaceOmittedFile> =
            Vec::new();
        let mut tracked_ignored_by_repo: BTreeMap<String, Vec<String>> =
            BTreeMap::new();
        let mut run_repos: HashMap<RunId, BTreeSet<String>> = HashMap::new();
        let mut conflicted_runs: HashSet<RunId> = HashSet::new();
        let mut un_rebased_runs: BTreeSet<RunId> = BTreeSet::new();
        let mut behind_commits = 0usize;
        let mut remaining_snapshot_diff_bytes = MAX_SNAPSHOT_INLINE_DIFF_BYTES;

        for (entry, repository, status) in per_repo {
            user_commits_above_megamerge += status.user_commits_above_m;
            behind_commits = behind_commits.max(status.behind_commits);
            for r in &status.un_rebased_runs {
                un_rebased_runs.insert(r.clone());
            }
            repo_revisions.insert(
                entry.name.clone(),
                (
                    status.trunk_commit_id.clone(),
                    status.megamerge_commit_id.clone(),
                ),
            );
            repo_edit_identities.insert(
                entry.name.clone(),
                WorkspaceRepoEditIdentity {
                    megamerge_commit_id: status.megamerge_commit_id.clone(),
                    wc_commit_id: status.wc_commit_id.clone(),
                    user_commits_above_megamerge: status.user_commits_above_m,
                },
            );
            if !status.tracked_ignored_paths.is_empty() {
                tracked_ignored_by_repo.insert(
                    entry.name.clone(),
                    status.tracked_ignored_paths.clone(),
                );
            }
            for omitted in &status.too_large {
                omitted_large_files.push(ProjectWorkspaceOmittedFile {
                    repo: entry.name.clone(),
                    path: omitted.path.clone(),
                    size: omitted.size,
                    max_size: omitted.max_size,
                });
            }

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
                let diff = combined_diffs.get(&conflict.path).map(|d| {
                    let budget = MAX_INLINE_FILE_DIFF_BYTES
                        .min(remaining_snapshot_diff_bytes);
                    let (ui, used) = convert_vcs_diff(
                        d,
                        Some(MAX_INLINE_DIFF_LINES),
                        budget,
                    );
                    remaining_snapshot_diff_bytes =
                        remaining_snapshot_diff_bytes.saturating_sub(used);
                    ui
                });
                conflicts.push(ProjectWorkspaceConflict {
                    repo: entry.name.clone(),
                    path: conflict.path.clone(),
                    colliding_runs: conflict.colliding_runs.clone(),
                    resolution_state: conflict.resolution_state,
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
                            Some(d) => {
                                let budget = MAX_INLINE_FILE_DIFF_BYTES
                                    .min(remaining_snapshot_diff_bytes);
                                let (ui, used) = convert_vcs_diff(
                                    d,
                                    Some(MAX_INLINE_DIFF_LINES),
                                    budget,
                                );
                                remaining_snapshot_diff_bytes =
                                    remaining_snapshot_diff_bytes
                                        .saturating_sub(used);
                                (d.added, d.removed, Some(ui))
                            }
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

            let mut included_in_repo = HashSet::new();
            for (run_id, _head_hex) in &status.included_parents {
                included_in_repo.insert(run_id.clone());
                run_repos
                    .entry(run_id.clone())
                    .or_default()
                    .insert(entry.name.clone());
            }

            // Cheap ancestry check for excluded runs (included runs are already
            // known from `status.included_parents`), replacing the expensive
            // per-run `repository.diff` loop.
            for meta in metas {
                if included_in_repo.contains(&meta.run) {
                    continue;
                }
                if repository.has_run_commits(&meta.run).await.unwrap_or(false)
                {
                    run_repos
                        .entry(meta.run.clone())
                        .or_default()
                        .insert(entry.name.clone());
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

        let listed_names: HashSet<&str> =
            repos.iter().map(|r| r.name.as_str()).collect();
        let fetch_errors: Vec<(String, String)> = {
            let mut guard = state.fetch_errors.lock().expect("not poisoned");
            guard.retain(|(name, _)| listed_names.contains(name.as_str()));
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
                touched_repos: run_repos
                    .get(&meta.run)
                    .map(|s| s.iter().cloned().collect())
                    .unwrap_or_default(),
                conflicted: conflicted_runs.contains(&meta.run),
            })
            .collect();

        *state.tracked_ignored_paths.lock().expect("not poisoned") =
            tracked_ignored_by_repo.clone();

        let repo_names: Vec<String> =
            repos.iter().map(|r| r.name.clone()).collect();
        let ws_root = self.config.project_workspace_dir(project);
        let repo_names_for_fp = repo_names.clone();
        if let Ok(fp) = tokio::task::spawn_blocking(move || {
            compute_project_workspace_fingerprint(
                &ws_root,
                &repo_names_for_fp,
                &tracked_ignored_by_repo,
            )
        })
        .await
        {
            *state.last_disk_fingerprint.lock().expect("not poisoned") =
                Some(fp);
        }

        let origin_sync = WorkspaceOriginSync {
            up_to_date: un_rebased_runs.is_empty()
                && main_conflicted_runs.is_empty()
                && fetch_errors.is_empty(),
            behind_commits,
            un_rebased_runs: un_rebased_runs.into_iter().collect(),
            main_conflicted_runs,
            fetch_errors,
        };

        let queued_route = state
            .queued_route
            .lock()
            .expect("not poisoned")
            .route_cloned();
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
            repo_revisions,
            repo_edit_identities,
            omitted_large_files,
            repo_errors,
            queued_route,
            dependency_block,
            origin_sync,
            resolving_with_agent,
            last_notice,
        }
        .sanitized();

        state
            .queued_route
            .lock()
            .expect("not poisoned")
            .sync_from_snapshot(snapshot.queued_route.clone());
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
        state.clear_queued_route();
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
            let cleared = state
                .queued_route
                .lock()
                .expect("not poisoned")
                .clear_if_target(dropping_run);
            if cleared {
                *state.last_notice.lock().expect("not poisoned") = Some(
                    "Target run closed before your changes could move."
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

    /// Sets `runs.megamerge_excluded` for `run` and refreshes `project`'s
    /// megamerge workspace ([`Self::want_run_workspace_excluded`], then
    /// [`Self::apply_run_workspace_exclusion`]).
    pub async fn set_run_workspace_excluded(
        &self,
        project: &ProjectId,
        run: &RunId,
        excluded: bool,
    ) -> anyhow::Result<ProjectWorkspaceSnapshot> {
        self.want_run_workspace_excluded(project, run, excluded);
        self.apply_run_workspace_exclusion(project, run).await
    }

    /// Records that `run` should be `excluded`, replacing any earlier wish
    /// not yet applied. Call in event order.
    pub fn want_run_workspace_excluded(
        &self,
        project: &ProjectId,
        run: &RunId,
        excluded: bool,
    ) {
        self.project_state(project)
            .desired_excluded
            .lock()
            .expect("not poisoned")
            .insert(run.clone(), excluded);
    }

    /// Applies the newest recorded exclusion for `run`, if one is waiting,
    /// and refreshes `project`'s megamerge workspace under
    /// `ProjectState::op_lock`. With none waiting, a job that ran earlier
    /// already applied the newest wish, so membership is left alone; this
    /// keeps rapid toggles whose jobs run out of order from ending on a
    /// stale value.
    pub async fn apply_run_workspace_exclusion(
        &self,
        project: &ProjectId,
        run: &RunId,
    ) -> anyhow::Result<ProjectWorkspaceSnapshot> {
        let state = self.project_state(project);
        let _op = state.op_lock.lock().await;
        let wanted = state
            .desired_excluded
            .lock()
            .expect("not poisoned")
            .remove(run);
        if let Some(excluded) = wanted {
            self.store.set_megamerge_excluded(&run.0, excluded).await?;
        }
        if wanted == Some(true) {
            let cleared = state
                .queued_route
                .lock()
                .expect("not poisoned")
                .clear_if_target(run);
            if cleared {
                *state.last_notice.lock().expect("not poisoned") = Some(
                    "Target run was excluded before your changes could move."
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
    /// across `project`'s repositories. When `expected` is provided, verifies
    /// under `op_lock` that every repository's live working-copy and
    /// saved-change identity still matches what the user confirmed before
    /// discarding; if anything changed on disk, preserves the new edits and
    /// publishes a fresh snapshot for review.
    pub async fn discard_project_workspace_edits(
        &self,
        project: &ProjectId,
        expected: Option<&WorkspaceDiscardScope>,
    ) -> anyhow::Result<ProjectWorkspaceSnapshot> {
        let state = self.project_state(project);
        let _op = state.op_lock.lock().await;
        let repos = self.listed_project_repos(project);
        let repo_ids: Vec<RepoId> =
            repos.iter().map(|r| r.id.clone()).collect();
        let _permits = self.lock_repos_sorted(&repo_ids).await;

        let (metas, included_runs) =
            self.open_project_root_runs_meta(project).await?;
        if repos.is_empty() {
            state.clear_queued_route();
            *state.dependency_block.lock().expect("not poisoned") = None;
            *state.last_notice.lock().expect("not poisoned") = None;
            return Ok(self.publish_project_snapshot(
                project,
                &state,
                &repos,
                &metas,
                &[],
            ));
        }

        if let Some(expected) = expected {
            let mut live_per_repo = Vec::with_capacity(repos.len());
            let mut live_identities: BTreeMap<
                String,
                WorkspaceRepoEditIdentity,
            > = BTreeMap::new();
            let mut live_dirty_paths: Vec<(String, String)> = Vec::new();
            let mut live_user_commits = 0usize;

            for entry in &repos {
                let repository = entry.slot.repository().await?;
                let status = repository
                    .snapshot_megamerge(
                        project.clone(),
                        entry.mm_dir.clone(),
                        included_runs.clone(),
                    )
                    .await?;
                live_user_commits += status.user_commits_above_m;
                for change in &status.dirty_changes {
                    live_dirty_paths
                        .push((entry.name.clone(), change.path.clone()));
                }
                live_identities.insert(
                    entry.name.clone(),
                    WorkspaceRepoEditIdentity {
                        megamerge_commit_id: status.megamerge_commit_id.clone(),
                        wc_commit_id: status.wc_commit_id.clone(),
                        user_commits_above_megamerge: status
                            .user_commits_above_m,
                    },
                );
                live_per_repo.push((entry.clone(), repository, status));
            }

            live_dirty_paths.sort();
            let mut expected_dirty_paths: Vec<(String, String)> = expected
                .dirty_files
                .iter()
                .map(|(repo, path, _, _, _)| (repo.clone(), path.clone()))
                .collect();
            expected_dirty_paths.sort();

            let scope_matches = if !expected.repo_identities.is_empty() {
                live_identities == expected.repo_identities
                    && live_user_commits
                        == expected.user_commits_above_megamerge
            } else {
                live_dirty_paths == expected_dirty_paths
                    && live_user_commits
                        == expected.user_commits_above_megamerge
            };

            if !scope_matches {
                *state.last_notice.lock().expect("not poisoned") = Some(
                    "Workspace changes updated after you clicked Discard — review the latest changes before discarding again."
                        .to_owned(),
                );
                return self
                    .build_and_publish_snapshot(
                        project,
                        &state,
                        &repos,
                        &metas,
                        &live_per_repo,
                        Vec::new(),
                    )
                    .await;
            }
        }

        state.clear_queued_route();
        *state.dependency_block.lock().expect("not poisoned") = None;
        *state.last_notice.lock().expect("not poisoned") = None;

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
            project,
            &state,
            &repos,
            &metas,
            &per_repo,
            Vec::new(),
        )
        .await
    }

    /// Loads the bounded unified [`UiFileDiff`] for `(repo_name, path)` in
    /// `project`'s combined workspace diff against `main` (`trunk..M`), using a
    /// path-scoped VCS diff and returning the exact `(trunk_id, m_id)` key it
    /// was rendered from.
    pub async fn load_project_workspace_file_diff(
        &self,
        project: &ProjectId,
        repo_name: &str,
        path: &str,
    ) -> anyhow::Result<((String, String), Option<UiFileDiff>)> {
        let state = self.project_state(project);
        let _op = state.op_lock.lock().await;
        let repos = self.listed_project_repos(project);
        let Some(entry) = repos.into_iter().find(|r| r.name == repo_name)
        else {
            return Ok(((String::new(), String::new()), None));
        };
        let repo_state = self.repo_state(&entry.id);
        let _permit = repo_state.lock_lifecycle().await;
        let (_, included_runs) =
            self.open_project_root_runs_meta(project).await?;
        let repository = entry.slot.repository().await?;
        let status = repository
            .snapshot_megamerge(project.clone(), entry.mm_dir, included_runs)
            .await?;
        let diff_key = (
            status.trunk_commit_id.clone(),
            status.megamerge_commit_id.clone(),
        );
        let vcs_diff = repository
            .diff_path(
                &status.trunk_commit_id,
                &status.megamerge_commit_id,
                path,
            )
            .await?;
        let ui = vcs_diff.map(|d| {
            convert_vcs_diff(&d, None, MAX_ON_DEMAND_FILE_DIFF_BYTES).0
        });
        Ok((diff_key, ui))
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

    fn pending_workspace_op_path(&self, project: &ProjectId) -> PathBuf {
        self.config
            .project_dir(project)
            .join(PENDING_WORKSPACE_OP_FILE)
    }

    async fn save_pending_workspace_op(
        &self,
        op: &PendingWorkspaceOp,
    ) -> anyhow::Result<()> {
        let path = self.pending_workspace_op_path(&op.project);
        let bytes = serde_json::to_vec_pretty(op)?;
        write_atomic(&path, &bytes).await
    }

    async fn remove_pending_workspace_op(&self, project: &ProjectId) {
        let path = self.pending_workspace_op_path(project);
        let _ = tokio::fs::remove_file(&path).await;
    }

    fn format_omitted_large_files_notice(
        omitted: &[ProjectWorkspaceOmittedFile],
        action: &str,
        moved_some: bool,
    ) -> String {
        let names: Vec<String> = omitted
            .iter()
            .map(|f| {
                if omitted.iter().any(|o| o.repo != f.repo) {
                    format!("{}/{}", f.repo, f.path)
                } else {
                    f.path.clone()
                }
            })
            .collect();
        let limit = omitted.first().map_or(0, |f| f.max_size);
        if moved_some {
            format!(
                "Completed {action}, but omitted oversized file(s) exceeding the {limit}-byte snapshot limit (kept on disk): {}.",
                names.join(", ")
            )
        } else {
            format!(
                "Cannot {action}: file(s) exceed the {limit}-byte snapshot limit and were omitted by Jujutsu: {}.",
                names.join(", ")
            )
        }
    }

    /// Executes (or idempotently resumes after a crash/partial write) a durable
    /// [`PendingWorkspaceOp`] across all project repositories while holding
    /// `op_lock` and sorted repository lifecycle locks.
    async fn execute_pending_workspace_op_locked(
        &self,
        op: &mut PendingWorkspaceOp,
        repos: &[ListedProjectRepo],
        metas: &[OpenRootRunMeta],
        included_runs: &[RunId],
        state: &ProjectState,
    ) -> anyhow::Result<Option<String>> {
        let multi_repo = repos.len() > 1;
        let mut routed_files: Vec<String> = Vec::new();
        let with_new = op.effective_included_runs(included_runs);

        for idx in 0..op.repos.len() {
            let step = &op.repos[idx];
            if step.done {
                for p in &step.paths {
                    routed_files.push(PendingWorkspaceOp::format_routed_path(
                        &step.repo_name,
                        p,
                        multi_repo,
                    ));
                }
                continue;
            }
            let Some(entry) = repos.iter().find(|r| r.id == step.repo_id)
            else {
                continue;
            };
            let repository = entry.slot.repository().await?;

            match &op.kind {
                PendingWorkspaceOpKind::Move {
                    latest_turn,
                    target_ws_name,
                    home_repo_id,
                } => {
                    let current_head =
                        repository.run_head(&op.target_run).await?;
                    let current_desc = match current_head.as_deref() {
                        Some(cid) => repository.description_of(cid).await.ok(),
                        None => None,
                    };
                    let already_committed = step.is_move_already_committed(
                        current_head.as_deref(),
                        current_desc.as_deref(),
                        &op.commit_title,
                    );

                    let (commit_id, change_id, paths) = if already_committed {
                        let cid = current_head.expect("checked Some");
                        let change_id = match step.change_id.clone() {
                            Some(id) => id,
                            None => repository.change_id_of(&cid).await?,
                        };
                        (cid, change_id, step.paths.clone())
                    } else {
                        let target_run_dir = target_ws_name
                            .as_deref()
                            .map(|ws| repository.workspace_dir(ws));
                        match repository
                            .move_megamerge_to_run(
                                op.project.clone(),
                                entry.mm_dir.clone(),
                                op.target_run.clone(),
                                target_run_dir,
                                op.commit_title.clone(),
                                included_runs.to_vec(),
                                step.pinned.clone(),
                            )
                            .await?
                        {
                            MoveToRunOutcome::Moved {
                                commit_id,
                                change_id,
                                paths,
                                ..
                            } => (commit_id, change_id, paths),
                            MoveToRunOutcome::Empty { .. } => {
                                op.repos[idx].done = true;
                                self.save_pending_workspace_op(op).await?;
                                continue;
                            }
                            MoveToRunOutcome::Conflicted {
                                paths,
                                blocking_runs,
                            } => {
                                let notice = self.format_move_conflict_notice(
                                    metas,
                                    &[(
                                        entry.name.clone(),
                                        paths,
                                        blocking_runs,
                                    )],
                                );
                                state.clear_queued_route();
                                self.remove_pending_workspace_op(&op.project)
                                    .await;
                                return Ok(Some(notice));
                            }
                        }
                    };

                    if !op.repos[idx].link_written {
                        let is_home = home_repo_id.as_ref() == Some(&entry.id);
                        let ws_for_link = target_ws_name
                            .clone()
                            .unwrap_or_else(|| entry.name.clone());
                        let link = Link {
                            turn: *latest_turn,
                            workspace: ws_for_link,
                            commit_id: commit_id.clone(),
                            change_id: change_id.clone(),
                            changed: true,
                            from: None,
                            snapshot: false,
                            repo: (!is_home).then(|| entry.id.0.clone()),
                        };
                        let link_entry = Entry::Plugin {
                            plugin: WORKSPACE_PLUGIN.to_owned(),
                            body: serde_json::to_string(&link)?,
                        };
                        self.store
                            .append_turn(
                                &op.target_run.0,
                                &[link_entry],
                                TurnUsage::default(),
                            )
                            .await?;
                        op.repos[idx].link_written = true;
                    }
                    for p in &paths {
                        routed_files.push(if multi_repo {
                            format!("{}/{p}", entry.name)
                        } else {
                            p.clone()
                        });
                    }
                    op.repos[idx].commit_id = Some(commit_id);
                    op.repos[idx].change_id = Some(change_id);
                    op.repos[idx].paths = paths;
                    op.repos[idx].done = true;
                    self.save_pending_workspace_op(op).await?;
                }
                PendingWorkspaceOpKind::Extract {
                    ws_name,
                    run_root_dir,
                    ..
                } => {
                    let repo_ws_dir = repository.workspace_dir(ws_name);
                    let existing_head =
                        repository.run_head(&op.target_run).await?;
                    if let Some(cid) = existing_head {
                        entering::mount_repo(
                            run_root_dir,
                            &entry.name,
                            &repo_ws_dir,
                        )?;
                        if !op.repos[idx].link_written {
                            let change_id = match op.repos[idx]
                                .change_id
                                .clone()
                            {
                                Some(id) => id,
                                None => repository.change_id_of(&cid).await?,
                            };
                            let link = Link {
                                turn: 1,
                                workspace: ws_name.clone(),
                                commit_id: cid.clone(),
                                change_id,
                                changed: true,
                                from: None,
                                snapshot: false,
                                repo: (idx > 0).then(|| entry.id.0.clone()),
                            };
                            let link_entry = Entry::Plugin {
                                plugin: WORKSPACE_PLUGIN.to_owned(),
                                body: serde_json::to_string(&link)?,
                            };
                            self.store
                                .append_turn(
                                    &op.target_run.0,
                                    &[link_entry],
                                    TurnUsage::default(),
                                )
                                .await?;
                            op.repos[idx].link_written = true;
                        }
                        op.repos[idx].commit_id = Some(cid);
                        op.repos[idx].done = true;
                        self.save_pending_workspace_op(op).await?;
                        continue;
                    }

                    if step.pinned.is_none() {
                        repository.ready_workspace(ws_name).await?;
                        entering::mount_repo(
                            run_root_dir,
                            &entry.name,
                            &repo_ws_dir,
                        )?;
                        op.repos[idx].done = true;
                        self.save_pending_workspace_op(op).await?;
                        continue;
                    }

                    match repository
                        .extract_megamerge_to_new_run(
                            op.project.clone(),
                            entry.mm_dir.clone(),
                            op.target_run.clone(),
                            ws_name.clone(),
                            repo_ws_dir.clone(),
                            op.commit_title.clone(),
                            with_new.clone(),
                            step.pinned.clone(),
                        )
                        .await?
                    {
                        ExtractToRunOutcome::Extracted {
                            commit_id,
                            change_id,
                            paths,
                            ..
                        } => {
                            entering::mount_repo(
                                run_root_dir,
                                &entry.name,
                                &repo_ws_dir,
                            )?;
                            if !op.repos[idx].link_written {
                                let link = Link {
                                    turn: 1,
                                    workspace: ws_name.clone(),
                                    commit_id: commit_id.clone(),
                                    change_id: change_id.clone(),
                                    changed: true,
                                    from: None,
                                    snapshot: false,
                                    repo: (idx > 0).then(|| entry.id.0.clone()),
                                };
                                let link_entry = Entry::Plugin {
                                    plugin: WORKSPACE_PLUGIN.to_owned(),
                                    body: serde_json::to_string(&link)?,
                                };
                                self.store
                                    .append_turn(
                                        &op.target_run.0,
                                        &[link_entry],
                                        TurnUsage::default(),
                                    )
                                    .await?;
                                op.repos[idx].link_written = true;
                            }
                            op.repos[idx].commit_id = Some(commit_id);
                            op.repos[idx].change_id = Some(change_id);
                            op.repos[idx].paths = paths;
                            op.repos[idx].done = true;
                            self.save_pending_workspace_op(op).await?;
                        }
                        ExtractToRunOutcome::Empty { .. } => {
                            repository.ready_workspace(ws_name).await?;
                            entering::mount_repo(
                                run_root_dir,
                                &entry.name,
                                &repo_ws_dir,
                            )?;
                            op.repos[idx].done = true;
                            self.save_pending_workspace_op(op).await?;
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
                PendingWorkspaceOpKind::Fork {
                    parent_run,
                    ws_name,
                    run_root_dir,
                    fork_turn,
                    ..
                } => {
                    let repo_ws_dir = repository.workspace_dir(ws_name);
                    repository
                        .ready_fork_workspace(ws_name, parent_run)
                        .await?;
                    entering::mount_repo(
                        run_root_dir,
                        &entry.name,
                        &repo_ws_dir,
                    )?;
                    let existing_head =
                        repository.run_head(&op.target_run).await?;
                    let moved = if let Some(cid) = existing_head {
                        let change_id = match op.repos[idx].change_id.clone() {
                            Some(id) => id,
                            None => repository.change_id_of(&cid).await?,
                        };
                        Some((cid, change_id, op.repos[idx].paths.clone()))
                    } else if step.pinned.is_some() {
                        match repository
                            .move_megamerge_to_run(
                                op.project.clone(),
                                entry.mm_dir.clone(),
                                op.target_run.clone(),
                                Some(repo_ws_dir),
                                op.commit_title.clone(),
                                included_runs.to_vec(),
                                step.pinned.clone(),
                            )
                            .await?
                        {
                            MoveToRunOutcome::Moved {
                                commit_id,
                                change_id,
                                paths,
                                ..
                            } => Some((commit_id, change_id, paths)),
                            MoveToRunOutcome::Empty { .. } => None,
                            MoveToRunOutcome::Conflicted {
                                paths,
                                blocking_runs,
                            } => {
                                anyhow::bail!(
                                    "Workspace fork conflicted in {} ({:?})",
                                    paths.join(", "),
                                    blocking_runs
                                );
                            }
                        }
                    } else {
                        None
                    };

                    if let Some((commit_id, change_id, paths)) = moved {
                        if !op.repos[idx].link_written {
                            let link = Link {
                                turn: *fork_turn + 1,
                                workspace: ws_name.clone(),
                                commit_id: commit_id.clone(),
                                change_id: change_id.clone(),
                                changed: true,
                                from: None,
                                snapshot: false,
                                repo: (idx > 0).then(|| entry.id.0.clone()),
                            };
                            let link_entry = Entry::Plugin {
                                plugin: WORKSPACE_PLUGIN.to_owned(),
                                body: serde_json::to_string(&link)?,
                            };
                            self.store
                                .append_turn(
                                    &op.target_run.0,
                                    &[link_entry],
                                    TurnUsage::default(),
                                )
                                .await?;
                            op.repos[idx].link_written = true;
                        }
                        op.repos[idx].commit_id = Some(commit_id);
                        op.repos[idx].change_id = Some(change_id);
                        op.repos[idx].paths = paths;
                    }
                    op.repos[idx].done = true;
                    self.save_pending_workspace_op(op).await?;
                }
            }
        }

        // Finalize op metadata and remove the durable journal.
        match &op.kind {
            PendingWorkspaceOpKind::Move { .. } => {
                if !routed_files.is_empty() {
                    let note = format!(
                        "The user committed changes from the project Workspace onto this run (`{}`: {}).",
                        op.commit_title,
                        routed_files.join(", ")
                    );
                    let mut msg_obj = serde_json::Map::new();
                    msg_obj.insert("prompt".into(), note.into());
                    let msg_entry = Entry::Plugin {
                        plugin: HEIKO_MESSAGE_RECORD.to_owned(),
                        body: serde_json::Value::Object(msg_obj).to_string(),
                    };
                    self.store
                        .append_turn(
                            &op.target_run.0,
                            &[msg_entry],
                            TurnUsage::default(),
                        )
                        .await?;
                    if self.keeps_pushing(&op.target_run) {
                        let _ = self.push_later_commits(&op.target_run).await;
                    }
                }
            }
            PendingWorkspaceOpKind::Extract {
                ws_name,
                model,
                effort,
                ..
            }
            | PendingWorkspaceOpKind::Fork {
                ws_name,
                model,
                effort,
                ..
            } => {
                self.store
                    .finish_run(&op.target_run.0, Status::Done, None, None)
                    .await?;
                if let Some(first) = repos.first() {
                    let home_name = first.name.clone();
                    let others: Vec<String> =
                        repos.iter().skip(1).map(|r| r.name.clone()).collect();
                    let parsed_effort = match effort.as_str() {
                        "low" => heiko_ui_state::models::Effort::Low,
                        "high" => heiko_ui_state::models::Effort::High,
                        _ => heiko_ui_state::models::Effort::Medium,
                    };
                    let choice = ModelChoice::new(model.clone(), parsed_effort);
                    self.session(&op.target_run, |s| {
                        s.repo = Some(home_name);
                        s.others = others;
                        s.workspace = Some(ws_name.clone());
                        s.choice = Some(choice);
                    });
                }
            }
        }

        self.remove_pending_workspace_op(&op.project).await;
        Ok(None)
    }

    /// Scans all listed projects for unfinished `pending-workspace-op.json`
    /// journals and completes them idempotently (called at startup in
    /// [`Host::sweep`] before `Repository::sweep` runs).
    pub async fn recover_pending_workspace_ops(&self) -> anyhow::Result<()> {
        let projects: Vec<ProjectId> = self
            .catalog_state()
            .list
            .projects
            .iter()
            .filter(|p| !p.hidden && !p.repos.is_empty())
            .map(|p| p.id.clone())
            .collect();
        for project in projects {
            let path = self.pending_workspace_op_path(&project);
            if !path.exists() {
                continue;
            }
            let raw = tokio::fs::read(&path).await?;
            let mut op: PendingWorkspaceOp = serde_json::from_slice(&raw)?;
            let state = self.project_state(&project);
            let _op_guard = state.op_lock.lock().await;
            let repos = self.listed_project_repos(&project);
            let (metas, included_runs) =
                self.open_project_root_runs_meta(&project).await?;
            let _ = self
                .execute_pending_workspace_op_locked(
                    &mut op,
                    &repos,
                    &metas,
                    &included_runs,
                    &state,
                )
                .await?;
        }
        Ok(())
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

        // Phase 1: atomic multi-repo preflight before mutating any repo,
        // pinning `(m_commit_id, wc_commit_id)` per repo so apply/queue
        // operates on the exact confirmed patch.
        let mut touched_paths = Vec::new();
        let mut pinned_by_repo: BTreeMap<RepoId, PinnedPatch> = BTreeMap::new();
        let mut omitted_large: Vec<ProjectWorkspaceOmittedFile> = Vec::new();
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
                    None,
                )
                .await?
            {
                MoveToRunPreflight::Clean { paths, status } => {
                    for f in &status.too_large {
                        omitted_large.push(ProjectWorkspaceOmittedFile {
                            repo: entry.name.clone(),
                            path: f.path.clone(),
                            size: f.size,
                            max_size: f.max_size,
                        });
                    }
                    for p in &paths {
                        touched_paths.push(if repos.len() > 1 {
                            format!("{}/{p}", entry.name)
                        } else {
                            p.clone()
                        });
                    }
                    pinned_by_repo.insert(
                        entry.id.clone(),
                        PinnedPatch {
                            m_commit_id: status.megamerge_commit_id,
                            wc_commit_id: status.wc_commit_id,
                        },
                    );
                }
                MoveToRunPreflight::Empty { status } => {
                    for f in &status.too_large {
                        omitted_large.push(ProjectWorkspaceOmittedFile {
                            repo: entry.name.clone(),
                            path: f.path.clone(),
                            size: f.size,
                            max_size: f.max_size,
                        });
                    }
                }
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

        if pinned_by_repo.is_empty() {
            let notice = if !omitted_large.is_empty() {
                Self::format_omitted_large_files_notice(
                    &omitted_large,
                    "move to run",
                    false,
                )
            } else {
                "No local changes to move.".to_owned()
            };
            *state.last_notice.lock().expect("not poisoned") = Some(notice);
            return self
                .refresh_or_snapshot_locked(project, &state, &repos, true)
                .await;
        }

        let commit_message = self
            .resolve_route_commit_message(title, &touched_paths)
            .await;

        // If target_run is actively executing a turn, queue the EXACT pinned
        // patch until RunEnd + settle() so later edits never join it.
        if target_meta.running || self.is_running(target_run) {
            state.queued_route.lock().expect("not poisoned").enqueue(
                QueuedWorkspaceRoute {
                    target_run: target_run.clone(),
                    commit_title: commit_message,
                    file_count: touched_paths.len(),
                },
                pinned_by_repo,
            );
            *state.dependency_block.lock().expect("not poisoned") = None;
            *state.last_notice.lock().expect("not poisoned") =
                (!omitted_large.is_empty()).then(|| {
                    Self::format_omitted_large_files_notice(
                        &omitted_large,
                        "queued move to run",
                        true,
                    )
                });
            return self
                .refresh_or_snapshot_locked(project, &state, &repos, true)
                .await;
        }

        let post_notice = (!omitted_large.is_empty()).then(|| {
            Self::format_omitted_large_files_notice(
                &omitted_large,
                "move to run",
                true,
            )
        });
        self.apply_move_to_run_locked(
            project,
            &state,
            &repos,
            &metas,
            &included_runs,
            target_run,
            &commit_message,
            &pinned_by_repo,
            post_notice,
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
        pinned_by_repo: &BTreeMap<RepoId, PinnedPatch>,
        post_notice: Option<String>,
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

        let mut steps = Vec::new();
        for entry in repos {
            let Some(pinned) = pinned_by_repo.get(&entry.id) else {
                continue;
            };
            let repository = entry.slot.repository().await?;
            let prior_run_head = repository.run_head(target_run).await?;
            steps.push(PendingWorkspaceRepoStep {
                repo_id: entry.id.clone(),
                repo_name: entry.name.clone(),
                pinned: Some(pinned.clone()),
                prior_run_head,
                done: false,
                link_written: false,
                commit_id: None,
                change_id: None,
                paths: Vec::new(),
            });
        }

        let mut op = PendingWorkspaceOp {
            op_id: uuid::Uuid::now_v7().to_string(),
            project: project.clone(),
            kind: PendingWorkspaceOpKind::Move {
                latest_turn,
                target_ws_name,
                home_repo_id,
            },
            target_run: target_run.clone(),
            commit_title: commit_message.to_owned(),
            repos: steps,
        };
        self.save_pending_workspace_op(&op).await?;

        if let Some(conflict_notice) = self
            .execute_pending_workspace_op_locked(
                &mut op,
                repos,
                metas,
                included_runs,
                state,
            )
            .await?
        {
            *state.last_notice.lock().expect("not poisoned") =
                Some(conflict_notice);
            return self
                .refresh_or_snapshot_locked(project, state, repos, false)
                .await;
        }

        state.clear_queued_route();
        *state.dependency_block.lock().expect("not poisoned") = None;
        *state.last_notice.lock().expect("not poisoned") = post_notice;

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
                "Overlapping edits in {} conflict with the target run.",
                all_paths.join(", ")
            )
        } else {
            let names: Vec<String> = blockers.into_iter().collect();
            format!(
                "Changes in {} depend on {}.",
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
        state.clear_queued_route();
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
                        .is_targeting(finished_run)
                })
                .map(|(id, _)| id.clone())
                .collect()
        };

        // RunEnd arrives before commit_pending and plugin teardown finish.
        // The driver refreshes the workspace after we return, even with no
        // queued route. An earlier refresh could leave the run showing as
        // active until some other workspace change.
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

            let (queued_opt, pinned_patches) = {
                let qr = state.queued_route.lock().expect("not poisoned");
                (qr.route_cloned(), qr.patches_cloned())
            };
            let Some(queued) = queued_opt else {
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
                state.clear_queued_route();
                *state.last_notice.lock().expect("not poisoned") = Some(
                    "Target run closed before your changes could move."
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
                state.clear_queued_route();
                *state.last_notice.lock().expect("not poisoned") =
                    Some(format!(
                        "{} edited the same lines during its turn.",
                        target_meta.title
                    ));
                published.push(
                    self.refresh_or_snapshot_locked(
                        &project, &state, &repos, true,
                    )
                    .await?,
                );
                continue;
            }

            // Preflight the EXACT pinned patch across all queued repos after
            // `finished_run`'s turn settled.
            let mut conflicts = Vec::new();
            let mut any_clean = false;
            for entry in &repos {
                let Some(pinned) = pinned_patches.get(&entry.id) else {
                    continue;
                };
                let repository = entry.slot.repository().await?;
                match repository
                    .preflight_move_to_run(
                        project.clone(),
                        entry.mm_dir.clone(),
                        queued.target_run.clone(),
                        included_runs.clone(),
                        Some(pinned.clone()),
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
                state.clear_queued_route();
                *state.last_notice.lock().expect("not poisoned") =
                    Some(format!(
                        "{} edited the same lines during its turn.",
                        target_meta.title
                    ));
                published.push(
                    self.refresh_or_snapshot_locked(
                        &project, &state, &repos, true,
                    )
                    .await?,
                );
                continue;
            }

            if !any_clean {
                state.clear_queued_route();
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
                    &pinned_patches,
                    None,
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

        let (metas, included_runs) =
            self.open_project_root_runs_meta(project).await?;
        let new_run = RunId(uuid::Uuid::now_v7().to_string().into());

        // Phase 1: preflight `(trunk, M, @)` across EVERY repo before creating
        // a run or mutating any repo (`new_run` has no `Head::Run`, so
        // `preflight_move_to_run` checks 3-way merge onto `trunk`!).
        let mut blocking_runs_all = BTreeSet::new();
        let mut blocking_paths = Vec::new();
        let mut touched_paths = Vec::new();
        let mut pinned_by_repo: BTreeMap<RepoId, PinnedPatch> = BTreeMap::new();
        let mut omitted_large: Vec<ProjectWorkspaceOmittedFile> = Vec::new();

        for entry in &repos {
            let repository = entry.slot.repository().await?;
            match repository
                .preflight_move_to_run(
                    project.clone(),
                    entry.mm_dir.clone(),
                    new_run.clone(),
                    included_runs.clone(),
                    None,
                )
                .await?
            {
                MoveToRunPreflight::Clean { paths, status } => {
                    for f in &status.too_large {
                        omitted_large.push(ProjectWorkspaceOmittedFile {
                            repo: entry.name.clone(),
                            path: f.path.clone(),
                            size: f.size,
                            max_size: f.max_size,
                        });
                    }
                    pinned_by_repo.insert(
                        entry.id.clone(),
                        PinnedPatch {
                            m_commit_id: status.megamerge_commit_id,
                            wc_commit_id: status.wc_commit_id,
                        },
                    );
                    for p in paths {
                        touched_paths.push(if repos.len() > 1 {
                            format!("{}/{p}", entry.name)
                        } else {
                            p
                        });
                    }
                }
                MoveToRunPreflight::Empty { status } => {
                    for f in &status.too_large {
                        omitted_large.push(ProjectWorkspaceOmittedFile {
                            repo: entry.name.clone(),
                            path: f.path.clone(),
                            size: f.size,
                            max_size: f.max_size,
                        });
                    }
                }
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

        if pinned_by_repo.is_empty() {
            let notice = if !omitted_large.is_empty() {
                Self::format_omitted_large_files_notice(
                    &omitted_large,
                    "start a new run",
                    false,
                )
            } else {
                "No local changes to start a run from.".to_owned()
            };
            *state.last_notice.lock().expect("not poisoned") = Some(notice);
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

        // Phase 2: write the run record + HOST_RECORD + User message to SQLite
        // and persist the atomic durable journal BEFORE mutating repo 0.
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
        let init_entries = vec![
            Entry::Plugin {
                plugin: HOST_RECORD.to_owned(),
                body: serde_json::to_string(&host_record)?,
            },
            Entry::Message {
                role: "user".to_owned(),
                body: serde_json::to_string(&user_msg)?,
            },
        ];
        self.store
            .append_turn(&new_run.0, &init_entries, TurnUsage::default())
            .await?;

        let steps: Vec<PendingWorkspaceRepoStep> = repos
            .iter()
            .map(|entry| PendingWorkspaceRepoStep {
                repo_id: entry.id.clone(),
                repo_name: entry.name.clone(),
                pinned: pinned_by_repo.get(&entry.id).cloned(),
                prior_run_head: None,
                done: false,
                link_written: false,
                commit_id: None,
                change_id: None,
                paths: Vec::new(),
            })
            .collect();
        let mut op = PendingWorkspaceOp {
            op_id: uuid::Uuid::now_v7().to_string(),
            project: project.clone(),
            kind: PendingWorkspaceOpKind::Extract {
                ws_name: ws_name.clone(),
                run_root_dir: run_root_dir.clone(),
                model: choice.model.clone(),
                effort: choice.effort.label().to_owned(),
            },
            target_run: new_run.clone(),
            commit_title: commit_message.clone(),
            repos: steps,
        };
        self.save_pending_workspace_op(&op).await?;

        let _ = self
            .execute_pending_workspace_op_locked(
                &mut op,
                &repos,
                &metas,
                &included_runs,
                &state,
            )
            .await?;

        let record = self
            .store
            .run(&new_run.0)
            .await?
            .ok_or_else(|| anyhow::anyhow!("No run {}", new_run.0))?;
        let mut view =
            super::history::stored_view(&self.store, &record).await?;
        self.fill_context_window(&mut view, &self.models());

        *state.dependency_block.lock().expect("not poisoned") = None;
        *state.last_notice.lock().expect("not poisoned") =
            (!omitted_large.is_empty()).then(|| {
                Self::format_omitted_large_files_notice(
                    &omitted_large,
                    "start a new run",
                    true,
                )
            });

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

        // Preflight routing `M..=@` onto `parent_run` across all repos first,
        // pinning `(m_commit_id, wc_commit_id)` per repo.
        let mut touched_paths = Vec::new();
        let mut pinned_by_repo: BTreeMap<RepoId, PinnedPatch> = BTreeMap::new();
        let mut preflight_conflicts = Vec::new();
        for entry in &repos {
            let repository = entry.slot.repository().await?;
            match repository
                .preflight_move_to_run(
                    project.clone(),
                    entry.mm_dir.clone(),
                    parent_run.clone(),
                    included_runs.clone(),
                    None,
                )
                .await?
            {
                MoveToRunPreflight::Clean { paths, status } => {
                    pinned_by_repo.insert(
                        entry.id.clone(),
                        PinnedPatch {
                            m_commit_id: status.megamerge_commit_id,
                            wc_commit_id: status.wc_commit_id,
                        },
                    );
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
        let init_entries = vec![
            Entry::Plugin {
                plugin: HOST_RECORD.to_owned(),
                body: serde_json::to_string(&host_record)?,
            },
            Entry::Message {
                role: "user".to_owned(),
                body: serde_json::to_string(&user_msg)?,
            },
        ];
        self.store
            .append_turn(&fork_run.0, &init_entries, TurnUsage::default())
            .await?;

        let steps: Vec<PendingWorkspaceRepoStep> = repos
            .iter()
            .map(|entry| PendingWorkspaceRepoStep {
                repo_id: entry.id.clone(),
                repo_name: entry.name.clone(),
                pinned: pinned_by_repo.get(&entry.id).cloned(),
                prior_run_head: None,
                done: false,
                link_written: false,
                commit_id: None,
                change_id: None,
                paths: Vec::new(),
            })
            .collect();
        let mut op = PendingWorkspaceOp {
            op_id: uuid::Uuid::now_v7().to_string(),
            project: project.clone(),
            kind: PendingWorkspaceOpKind::Fork {
                parent_run: parent_run.clone(),
                ws_name: ws_name.clone(),
                run_root_dir: run_root_dir.clone(),
                model: choice.model.clone(),
                effort: choice.effort.label().to_owned(),
                fork_turn: fork_link.turn,
            },
            target_run: fork_run.clone(),
            commit_title: commit_message.clone(),
            repos: steps,
        };
        self.save_pending_workspace_op(&op).await?;

        let _ = self
            .execute_pending_workspace_op_locked(
                &mut op,
                &repos,
                &metas,
                &included_runs,
                &state,
            )
            .await?;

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
    /// `origin_sync.main_conflicted_runs` and any per-repo fetch errors in
    /// `origin_sync.fetch_errors` (ADR 0078 §4.1).
    pub async fn update_project_from_main(
        &self,
        project: &ProjectId,
    ) -> anyhow::Result<ProjectWorkspaceSnapshot> {
        let repos_for_fetch = self.listed_project_repos(project);
        let mut fetch_errors: Vec<(String, String)> = Vec::new();
        for entry in &repos_for_fetch {
            if entry.slot.local.is_none()
                && self.forge_of(&entry.name).is_some()
                && let Err(err) = self.update_repo(&entry.name).await
            {
                fetch_errors.push((entry.name.clone(), format!("{err:#}")));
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
        *state.fetch_errors.lock().expect("not poisoned") =
            fetch_errors.clone();
        *state.last_notice.lock().expect("not poisoned") =
            if fetch_errors.is_empty() {
                None
            } else {
                let summary: Vec<String> = fetch_errors
                    .iter()
                    .map(|(repo, err)| format!("{repo}: {err}"))
                    .collect();
                Some(format!(
                    "Could not fetch upstream main for {}.",
                    summary.join("; ")
                ))
            };

        self.build_and_publish_snapshot(
            project,
            &state,
            &repos,
            &metas,
            &per_repo,
            Vec::new(),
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
                project,
                &state,
                &repos,
                &metas,
                &per_repo,
                Vec::new(),
            )
            .await?;
        Ok((all_conflicts, snap))
    }

    /// Manually folds a single resolved conflict path (or an explicit
    /// markerless resolution choice) into `M` without requiring an agent or
    /// model sign-in, preserving all unrelated edits and user commits.
    pub async fn apply_manual_workspace_resolution(
        &self,
        project: &ProjectId,
        repo_name: &str,
        path: &str,
        choice: ManualConflictChoice,
    ) -> anyhow::Result<ProjectWorkspaceSnapshot> {
        let state = self.project_state(project);
        let _op = state.op_lock.lock().await;
        let repos = self.listed_project_repos(project);
        let repo_ids: Vec<RepoId> =
            repos.iter().map(|r| r.id.clone()).collect();
        let _permits = self.lock_repos_sorted(&repo_ids).await;
        let (metas, included_runs) =
            self.open_project_root_runs_meta(project).await?;

        let mut per_repo = Vec::with_capacity(repos.len());
        let mut found = false;
        for entry in &repos {
            let repository = entry.slot.repository().await?;
            let status = if entry.name == repo_name {
                found = true;
                repository
                    .resolve_megamerge_from_working_copy(
                        project.clone(),
                        entry.mm_dir.clone(),
                        included_runs.clone(),
                        vec![path.to_owned()],
                        Some(choice),
                    )
                    .await?
            } else {
                repository
                    .snapshot_megamerge(
                        project.clone(),
                        entry.mm_dir.clone(),
                        included_runs.clone(),
                    )
                    .await?
            };
            per_repo.push((entry.clone(), repository, status));
        }
        if !found {
            anyhow::bail!("No repository `{repo_name}` in this project");
        }
        *state.last_notice.lock().expect("not poisoned") = None;
        self.build_and_publish_snapshot(
            project,
            &state,
            &repos,
            &metas,
            &per_repo,
            Vec::new(),
        )
        .await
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
            state.resolving_with_agent.store(false, Ordering::SeqCst);
            return self.snapshot_project_megamerge(project).await;
        }

        let mut conflict_paths_by_repo: BTreeMap<String, Vec<String>> =
            BTreeMap::new();
        for c in &initial.conflicts {
            conflict_paths_by_repo
                .entry(c.repo.clone())
                .or_default()
                .push(c.path.clone());
        }

        let repos = self.listed_project_repos(project);
        let Some(first) = repos.first() else {
            state.resolving_with_agent.store(false, Ordering::SeqCst);
            return self.snapshot_project_megamerge(project).await;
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
        agent = match registered.on_workspace(agent, &plain_ws, &run_ctx).await
        {
            Ok(a) => a,
            Err(err) => {
                state.resolving_with_agent.store(false, Ordering::SeqCst);
                *state.last_notice.lock().expect("not poisoned") =
                    Some(format!(
                        "Could not start conflict resolution agent: {err:#}"
                    ));
                let _ = self.snapshot_project_megamerge(project).await;
                return Err(err);
            }
        };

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
        let outcome = agent
            .start(Input::new(prompt), &ephemeral_store)
            .outcome()
            .await;

        let stop_failure_notice = match outcome {
            Ok(ref out)
                if matches!(out.stop, heiko_agent::event::StopReason::Stop) =>
            {
                None
            }
            Ok(out) => Some(match out.stop {
                heiko_agent::event::StopReason::Cancelled => {
                    "Conflict resolution was cancelled before finishing. Any partial edits remain in Your changes."
                        .to_owned()
                }
                heiko_agent::event::StopReason::Error(msg) => format!(
                    "Conflict resolution stopped with a provider or tool error ({msg}). No resolutions were applied; any partial edits remain in Your changes."
                ),
                heiko_agent::event::StopReason::Limit(limit) => format!(
                    "Conflict resolution stopped at {limit:?} limit before finishing. No resolutions were applied; any partial edits remain in Your changes."
                ),
                other => format!(
                    "Conflict resolution ended early ({other:?}). No resolutions were applied; any partial edits remain in Your changes."
                ),
            }),
            Err(err) => Some(format!(
                "Conflict resolution failed ({err}). No resolutions were applied; any partial edits remain in Your changes."
            )),
        };

        if let Some(notice) = stop_failure_notice {
            state.resolving_with_agent.store(false, Ordering::SeqCst);
            *state.last_notice.lock().expect("not poisoned") = Some(notice);
            return self.snapshot_project_megamerge(project).await;
        }

        // Fold ONLY the initially conflicted paths per repo into `M`,
        // preserving unrelated dirty edits and intermediate user commits.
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
            let repo_paths = conflict_paths_by_repo
                .get(&entry.name)
                .cloned()
                .unwrap_or_default();
            let status = if repo_paths.is_empty() {
                repository
                    .snapshot_megamerge(
                        project.clone(),
                        entry.mm_dir.clone(),
                        included_runs.clone(),
                    )
                    .await?
            } else {
                repository
                    .resolve_megamerge_from_working_copy(
                        project.clone(),
                        entry.mm_dir.clone(),
                        included_runs.clone(),
                        repo_paths,
                        None,
                    )
                    .await?
            };
            per_repo.push((entry.clone(), repository, status));
        }

        state.resolving_with_agent.store(false, Ordering::SeqCst);
        *state.last_notice.lock().expect("not poisoned") = None;
        self.build_and_publish_snapshot(
            project,
            &state,
            &repos,
            &metas,
            &per_repo,
            Vec::new(),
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
        let empty = BTreeMap::new();
        let fp1 = compute_project_workspace_fingerprint(ws, &repos, &empty);
        assert_eq!(
            fp1,
            compute_project_workspace_fingerprint(ws, &repos, &empty)
        );

        // Churn inside every ignored directory must produce zero fingerprint delta.
        for ignored in IGNORED_WATCH_DIRS {
            let dir = api.join(ignored).join("nested");
            std::fs::create_dir_all(&dir).unwrap();
            std::fs::write(dir.join("blob.bin"), vec![42u8; 256]).unwrap();
        }
        let fp_after_ignored =
            compute_project_workspace_fingerprint(ws, &repos, &empty);
        assert_eq!(
            fp1, fp_after_ignored,
            "ignored VCS/build churn must not alter workspace fingerprint"
        );

        // Saving a real source file changes the fingerprint immediately.
        std::fs::write(api.join("src/lib.rs"), "pub fn v() -> u32 { 222 }\n")
            .unwrap();
        let fp2 = compute_project_workspace_fingerprint(ws, &repos, &empty);
        assert_ne!(fp1, fp2);
    }

    #[test]
    fn fingerprint_detects_chmod_symlink_retarget_and_tracked_ignored_dirs() {
        let tmp = tempfile::tempdir().unwrap();
        let ws = tmp.path();
        let api = ws.join("api");
        std::fs::create_dir_all(api.join("build")).unwrap();
        std::fs::write(api.join("run.sh"), "#!/bin/sh\necho hi\n").unwrap();
        std::fs::write(api.join("build/config.toml"), "mode = 1\n").unwrap();
        std::fs::write(api.join("build/untracked.o"), vec![0u8; 64]).unwrap();

        #[cfg(unix)]
        {
            std::os::unix::fs::symlink("target_a", api.join("link")).unwrap();
        }

        let repos = vec!["api".to_owned()];
        let tracked: BTreeMap<String, Vec<String>> =
            [("api".to_owned(), vec!["build/config.toml".to_owned()])]
                .into_iter()
                .collect();

        let fp_base =
            compute_project_workspace_fingerprint(ws, &repos, &tracked);

        // 1. Untracked artifact in build/ must NOT alter fingerprint.
        std::fs::write(api.join("build/untracked.o"), vec![9u8; 128]).unwrap();
        assert_eq!(
            fp_base,
            compute_project_workspace_fingerprint(ws, &repos, &tracked)
        );

        // 2. Tracked file in build/ MUST alter fingerprint.
        std::fs::write(api.join("build/config.toml"), "mode = 2\n").unwrap();
        let fp_tracked_edit =
            compute_project_workspace_fingerprint(ws, &repos, &tracked);
        assert_ne!(fp_base, fp_tracked_edit);

        // 3. Executable bit chmod MUST alter fingerprint on Unix.
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt as _;
            let mut perms =
                std::fs::metadata(api.join("run.sh")).unwrap().permissions();
            perms.set_mode(0o755);
            std::fs::set_permissions(api.join("run.sh"), perms).unwrap();
            let fp_chmod =
                compute_project_workspace_fingerprint(ws, &repos, &tracked);
            assert_ne!(fp_tracked_edit, fp_chmod);

            // 4. Same-length symlink retarget (`target_a` -> `target_b`) MUST alter fingerprint.
            std::fs::remove_file(api.join("link")).unwrap();
            std::os::unix::fs::symlink("target_b", api.join("link")).unwrap();
            let fp_symlink =
                compute_project_workspace_fingerprint(ws, &repos, &tracked);
            assert_ne!(fp_chmod, fp_symlink);
        }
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

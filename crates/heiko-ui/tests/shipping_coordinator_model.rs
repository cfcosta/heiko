//! Fast, production-backed Hegel state-machine model for
//! [`heiko_ui::host::shipping_coordinator::ShippingCoordinator`].
//!
//! Drives the **real** production coordinator against tiny in-memory
//! [`ShipVcs`], [`Forge`], and [`ShippingPort`] fakes with fault injection
//! (partial push failure, HTTP 403 refusal, partial PR-open failure, partial
//! merge failure, crash/restart between repos, stale drafts, concurrent
//! keep-pushing, rewritten published history, and unshipped local work) and
//! verifies every transition against an independent oracle in <2 seconds.

use std::{
    collections::{BTreeMap, BTreeSet},
    path::PathBuf,
    sync::{Arc, Mutex},
};

use hegel::{TestCase, generators as gs};
use heiko_agent::tool::RunId;
use heiko_ui::host::shipping_coordinator::{
    DraftSnapshot,
    FinalizeOutcome,
    OpenPr,
    RepoShipProgress,
    RepoShipState,
    RestoredShipping,
    ShipOutcome,
    ShipRepoHandle,
    ShipRequest,
    ShipResumeState,
    ShippedRecord,
    ShippingCoordinator,
    ShippingPort,
    allocate_local_bookmark,
    restore_from_record,
};
use heiko_ui_plugin::{
    forge::{
        Checks as ForgeChecks,
        Forge,
        ForgeRepo,
        MergeMethod,
        OpenPull,
        Opened,
        PullState,
        PullStatus,
        ReviewDecision,
    },
    registry::HostFuture,
    vcs::{
        After,
        MissingReplayBase,
        Newest,
        PublishedHistoryRewritten,
        Remote,
        Replayed,
        ReplayedCommit,
        ShipVcs,
        StackChange,
        Updated,
    },
};
use heiko_ui_state::pull_request::{
    LocalBookmark,
    PrCommit,
    PrState,
    PullRequest,
    RepoPullRequest,
};

const FORGE_REPOS: [(&str, &str); 2] =
    [("api", "acme/api"), ("web", "acme/web")];
const LOCAL_REPO: &str = "notes";
const ALL_REPOS: [&str; 3] = ["api", "web", "notes"];

// ---------------------------------------------------------------------------
// Tiny in-memory ShipVcs fake
// ---------------------------------------------------------------------------

#[derive(Default, Debug)]
struct FakeVcsInner {
    stack: Vec<StackChange>,
    uncommitted: bool,
    has_upstream: bool,
    /// `branch -> head_sha` on the simulated remote.
    remote_branches: BTreeMap<String, String>,
    /// `bookmark -> target_commit_id` for local `ship/*` bookmarks.
    local_bookmarks: BTreeMap<String, String>,
    /// Fault injection: fail the next `push_branch` call.
    fail_next_push: Option<String>,
    /// Fault injection: fail the next `replay_run` call with an arbitrary error.
    fail_next_replay: Option<String>,
    /// Fault injection: return `MissingReplayBase` on incremental `replay_run`
    /// until `update_repo` fetches it (if `fetch_resolves_missing_base` is true).
    missing_base: bool,
    fetch_resolves_missing_base: bool,
    /// Total `replay_run` invocations.
    replay_calls: usize,
    /// Total `push_branch` invocations (including failed attempts).
    push_attempts: usize,
    /// Count of `push_branch` calls that succeeded per branch.
    push_counts: BTreeMap<String, usize>,
    next_copy_seq: u64,
}

#[derive(Debug)]
struct FakeShipVcs {
    repo_name: String,
    inner: Mutex<FakeVcsInner>,
}

impl FakeShipVcs {
    fn new(repo_name: &str, has_upstream: bool) -> Arc<Self> {
        Arc::new(Self {
            repo_name: repo_name.to_owned(),
            inner: Mutex::new(FakeVcsInner {
                has_upstream,
                fetch_resolves_missing_base: true,
                ..FakeVcsInner::default()
            }),
        })
    }

    fn add_commit(&self, seq: u64) -> StackChange {
        let mut g = self.inner.lock().unwrap();
        let change = StackChange {
            commit_id: format!("{}-c{seq}", self.repo_name),
            change_id: format!("{}-k{seq}", self.repo_name),
            description: format!("commit {seq} in {}", self.repo_name),
            conflict: false,
        };
        g.stack.push(change.clone());
        change
    }

    fn rewrite_tip(&self, seq: u64) -> bool {
        let mut g = self.inner.lock().unwrap();
        if let Some(last) = g.stack.last_mut() {
            last.commit_id = format!("{}-rw{seq}", self.repo_name);
            true
        } else {
            false
        }
    }

    fn set_uncommitted(&self, dirty: bool) {
        self.inner.lock().unwrap().uncommitted = dirty;
    }

    fn set_fail_next_push(&self, err: Option<String>) {
        self.inner.lock().unwrap().fail_next_push = err;
    }

    fn stack(&self) -> Vec<StackChange> {
        self.inner.lock().unwrap().stack.clone()
    }

    fn remote_branches(&self) -> BTreeMap<String, String> {
        self.inner.lock().unwrap().remote_branches.clone()
    }

    fn local_bookmarks_map(&self) -> BTreeMap<String, String> {
        self.inner.lock().unwrap().local_bookmarks.clone()
    }
}

impl ShipVcs for FakeShipVcs {
    fn workspace_dir(&self, name: &str) -> PathBuf {
        PathBuf::from(format!("/mem/{}/{name}", self.repo_name))
    }

    fn trunk_name(&self) -> HostFuture<'_, anyhow::Result<String>> {
        Box::pin(async { Ok("main".to_owned()) })
    }

    fn run_head<'a>(
        &'a self,
        _run: &'a RunId,
    ) -> HostFuture<'a, anyhow::Result<Option<String>>> {
        let head = self
            .inner
            .lock()
            .unwrap()
            .stack
            .last()
            .map(|c| c.commit_id.clone());
        Box::pin(async move { Ok(head) })
    }

    fn run_stack<'a>(
        &'a self,
        _run: &'a RunId,
    ) -> HostFuture<'a, anyhow::Result<Vec<StackChange>>> {
        let stack = self.inner.lock().unwrap().stack.clone();
        Box::pin(async move { Ok(stack) })
    }

    fn has_run_commits<'a>(
        &'a self,
        _run: &'a RunId,
    ) -> HostFuture<'a, anyhow::Result<bool>> {
        let has = !self.inner.lock().unwrap().stack.is_empty();
        Box::pin(async move { Ok(has) })
    }

    fn newest<'a>(
        &'a self,
        _run: &'a RunId,
        _workspace: &'a str,
    ) -> HostFuture<'a, anyhow::Result<Newest>> {
        let g = self.inner.lock().unwrap();
        let res = if g.uncommitted {
            Newest::Uncommitted
        } else {
            Newest::Commit(
                g.stack
                    .last()
                    .map(|c| c.commit_id.clone())
                    .unwrap_or_else(|| "trunk".into()),
            )
        };
        Box::pin(async move { Ok(res) })
    }

    fn update(&self, _from: Remote) -> HostFuture<'_, anyhow::Result<Updated>> {
        Box::pin(async {
            Ok(Updated {
                before: "trunk".into(),
                after: "trunk".into(),
                before_branch: Some("main".into()),
                after_branch: Some("main".into()),
            })
        })
    }

    fn has_upstream(&self) -> HostFuture<'_, anyhow::Result<bool>> {
        let has = self.inner.lock().unwrap().has_upstream;
        Box::pin(async move { Ok(has) })
    }

    fn replay_run<'a>(
        &'a self,
        _run: &'a RunId,
        after: Option<After>,
    ) -> HostFuture<'a, anyhow::Result<Replayed>> {
        let mut g = self.inner.lock().unwrap();
        g.replay_calls += 1;
        let res = (|| -> anyhow::Result<Replayed> {
            if let Some(err) = g.fail_next_replay.take() {
                anyhow::bail!("{err}");
            }
            if let Some(after) = after
                && !after.published_commits.is_empty()
            {
                let expected = &after.published_commits;
                let matched = g
                    .stack
                    .iter()
                    .zip(expected.iter())
                    .take_while(|(c, exp)| c.commit_id == **exp)
                    .count();
                if matched < expected.len() {
                    return Err(anyhow::Error::new(
                        PublishedHistoryRewritten {
                            expected: expected.len(),
                            matched,
                        },
                    ));
                }
                if g.missing_base {
                    return Err(anyhow::Error::new(MissingReplayBase {
                        revision: after.head,
                    }));
                }
                let tail: Vec<StackChange> = g.stack[expected.len()..].to_vec();
                let mut commits = Vec::with_capacity(tail.len());
                for change in tail {
                    g.next_copy_seq += 1;
                    commits.push(ReplayedCommit {
                        change,
                        copy: format!(
                            "{}-replay-{}",
                            self.repo_name, g.next_copy_seq
                        ),
                        added: 1,
                        removed: 0,
                    });
                }
                return Ok(Replayed {
                    onto: after.head,
                    changed: commits.len(),
                    commits,
                });
            }
            if g.stack.is_empty() {
                anyhow::bail!("no commits to replay in {}", self.repo_name);
            }
            let stack_clone = g.stack.clone();
            let mut commits = Vec::with_capacity(stack_clone.len());
            for change in stack_clone {
                g.next_copy_seq += 1;
                commits.push(ReplayedCommit {
                    change,
                    copy: format!(
                        "{}-replay-{}",
                        self.repo_name, g.next_copy_seq
                    ),
                    added: 1,
                    removed: 0,
                });
            }
            Ok(Replayed {
                onto: "trunk".into(),
                changed: commits.len(),
                commits,
            })
        })();
        Box::pin(async move { res })
    }

    fn push_branch(
        &self,
        _to: Remote,
        branch: String,
        expected: Option<String>,
        head: String,
    ) -> HostFuture<'_, anyhow::Result<String>> {
        let mut g = self.inner.lock().unwrap();
        g.push_attempts += 1;
        let res = (|| -> anyhow::Result<String> {
            if let Some(err) = g.fail_next_push.take() {
                anyhow::bail!("{err}");
            }
            let current = g.remote_branches.get(&branch).cloned();
            if expected.is_some() && current != expected {
                anyhow::bail!(
                    "non-fast-forward push to {branch}: expected {expected:?}, remote has {current:?}"
                );
            }
            g.remote_branches.insert(branch.clone(), head.clone());
            *g.push_counts.entry(branch).or_default() += 1;
            Ok(head)
        })();
        Box::pin(async move { res })
    }

    fn local_bookmarks<'a>(
        &'a self,
        prefix: &'a str,
    ) -> HostFuture<'a, anyhow::Result<Vec<String>>> {
        let names = self
            .inner
            .lock()
            .unwrap()
            .local_bookmarks
            .keys()
            .filter(|k| k.starts_with(prefix))
            .cloned()
            .collect();
        Box::pin(async move { Ok(names) })
    }

    fn keep_local_bookmark_cas<'a>(
        &'a self,
        _run: &'a RunId,
        bookmark: &'a str,
        expected: Option<&'a str>,
    ) -> HostFuture<'a, anyhow::Result<Option<String>>> {
        let mut g = self.inner.lock().unwrap();
        let res = (|| -> anyhow::Result<Option<String>> {
            let Some(tip) = g.stack.last().map(|c| c.commit_id.clone()) else {
                return Ok(None);
            };
            let current = g.local_bookmarks.get(bookmark).map(String::as_str);
            if current != expected && current != Some(tip.as_str()) {
                anyhow::bail!(
                    "CAS mismatch on local bookmark {bookmark}: expected {expected:?}, found {current:?}"
                );
            }
            g.local_bookmarks.insert(bookmark.to_owned(), tip.clone());
            Ok(Some(tip))
        })();
        Box::pin(async move { res })
    }

    fn forget_workspaces(
        &self,
        _names: Vec<String>,
    ) -> HostFuture<'_, anyhow::Result<()>> {
        Box::pin(async { Ok(()) })
    }

    fn forget_run<'a>(
        &'a self,
        _run: &'a RunId,
    ) -> HostFuture<'a, anyhow::Result<()>> {
        Box::pin(async { Ok(()) })
    }
}

// ---------------------------------------------------------------------------
// Tiny in-memory Forge fake with fault injection
// ---------------------------------------------------------------------------

#[derive(Debug, Clone)]
struct FakePr {
    repo: String,
    number: u64,
    branch: String,
    body: String,
    state: PullState,
    head_sha: String,
    checks: ForgeChecks,
    review: ReviewDecision,
}

#[derive(Default, Debug)]
struct FakeForgeInner {
    next_number: u64,
    prs: Vec<FakePr>,
    fail_next_open: BTreeMap<String, String>,
    fail_next_merge: BTreeMap<String, String>,
    /// Shared reference to VCS remote heads so `open_pull` reads the pushed SHA.
    vcs_by_forge: BTreeMap<String, Arc<FakeShipVcs>>,
}

struct FakeShipForge {
    inner: Mutex<FakeForgeInner>,
}

impl FakeShipForge {
    fn new(vcs_by_forge: BTreeMap<String, Arc<FakeShipVcs>>) -> Arc<Self> {
        Arc::new(Self {
            inner: Mutex::new(FakeForgeInner {
                next_number: 1,
                vcs_by_forge,
                ..FakeForgeInner::default()
            }),
        })
    }

    fn set_fail_next_open(&self, forge_repo: &str, err: Option<String>) {
        let mut g = self.inner.lock().unwrap();
        match err {
            Some(e) => {
                g.fail_next_open.insert(forge_repo.to_owned(), e);
            }
            None => {
                g.fail_next_open.remove(forge_repo);
            }
        }
    }

    fn set_fail_next_merge(&self, forge_repo: &str, err: Option<String>) {
        let mut g = self.inner.lock().unwrap();
        match err {
            Some(e) => {
                g.fail_next_merge.insert(forge_repo.to_owned(), e);
            }
            None => {
                g.fail_next_merge.remove(forge_repo);
            }
        }
    }

    fn mutate_pr(&self, forge_repo: &str, f: impl FnOnce(&mut FakePr)) -> bool {
        let mut g = self.inner.lock().unwrap();
        if let Some(pr) = g.prs.iter_mut().find(|p| p.repo == forge_repo) {
            f(pr);
            true
        } else {
            false
        }
    }

    fn prs(&self) -> Vec<FakePr> {
        self.inner.lock().unwrap().prs.clone()
    }
}

impl Forge for FakeShipForge {
    fn name(&self) -> &str {
        "FakeGitHub"
    }

    fn id(&self) -> &str {
        "fake-github"
    }

    fn clone_url(&self, full_name: &str) -> String {
        format!("https://fake.example/{full_name}.git")
    }

    fn repository_of(&self, _url: &str) -> Option<String> {
        None
    }

    fn signed_in(&self) -> HostFuture<'_, Option<String>> {
        Box::pin(async { Some("tester".to_owned()) })
    }

    fn remote<'a>(
        &'a self,
        full_name: &'a str,
    ) -> HostFuture<'a, anyhow::Result<Remote>> {
        let url = self.clone_url(full_name);
        Box::pin(async move { Ok(Remote { url, token: None }) })
    }

    fn can_push<'a>(
        &'a self,
        _full_name: &'a str,
    ) -> HostFuture<'a, anyhow::Result<bool>> {
        Box::pin(async { Ok(true) })
    }

    fn repos(&self) -> HostFuture<'_, anyhow::Result<Vec<ForgeRepo>>> {
        Box::pin(async { Ok(Vec::new()) })
    }

    fn open_pull(
        &self,
        pull: OpenPull,
    ) -> HostFuture<'_, anyhow::Result<Opened>> {
        let mut g = self.inner.lock().unwrap();
        let res = (|| -> anyhow::Result<Opened> {
            if let Some(err) = g.fail_next_open.remove(&pull.repo) {
                anyhow::bail!("{err}");
            }
            let head_sha = g
                .vcs_by_forge
                .get(&pull.repo)
                .and_then(|v| v.remote_branches().get(&pull.head).cloned())
                .unwrap_or_default();
            let number = g.next_number;
            g.next_number += 1;
            let url =
                format!("https://fake.example/{}/pull/{number}", pull.repo);
            g.prs.push(FakePr {
                repo: pull.repo,
                number,
                branch: pull.head,
                body: pull.body,
                state: if pull.draft {
                    PullState::Draft
                } else {
                    PullState::Open
                },
                head_sha,
                checks: ForgeChecks::Passed,
                review: ReviewDecision::Approved,
            });
            Ok(Opened { number, url })
        })();
        Box::pin(async move { res })
    }

    fn checks<'a>(
        &'a self,
        _full_name: &'a str,
        _head: &'a str,
    ) -> HostFuture<'a, anyhow::Result<ForgeChecks>> {
        Box::pin(async { Ok(ForgeChecks::Passed) })
    }

    fn pull_status<'a>(
        &'a self,
        full_name: &'a str,
        number: u64,
    ) -> HostFuture<'a, anyhow::Result<PullStatus>> {
        let g = self.inner.lock().unwrap();
        let res = g
            .prs
            .iter()
            .find(|p| p.repo == full_name && p.number == number)
            .map(|p| {
                // Keep head_sha synced with remote branch unless externally overridden.
                let branch_sha = g
                    .vcs_by_forge
                    .get(&p.repo)
                    .and_then(|v| v.remote_branches().get(&p.branch).cloned())
                    .unwrap_or_else(|| p.head_sha.clone());
                let head_sha = if p.head_sha.starts_with("ext-") {
                    p.head_sha.clone()
                } else {
                    branch_sha
                };
                PullStatus {
                    state: p.state,
                    head_sha,
                    mergeable: Some(true),
                    review: p.review,
                    checks: p.checks,
                }
            })
            .ok_or_else(|| {
                anyhow::anyhow!("PR {full_name}#{number} not found")
            });
        Box::pin(async move { res })
    }

    fn merge_pull<'a>(
        &'a self,
        full_name: &'a str,
        number: u64,
        expected_head_sha: &'a str,
        _method: MergeMethod,
    ) -> HostFuture<'a, anyhow::Result<String>> {
        let mut g = self.inner.lock().unwrap();
        let res = (|| -> anyhow::Result<String> {
            if let Some(err) = g.fail_next_merge.remove(full_name) {
                anyhow::bail!("{err}");
            }
            let branch_sha = g
                .prs
                .iter()
                .find(|p| p.repo == full_name && p.number == number)
                .and_then(|p| {
                    if p.head_sha.starts_with("ext-") {
                        Some(p.head_sha.clone())
                    } else {
                        g.vcs_by_forge
                            .get(&p.repo)
                            .and_then(|v| {
                                v.remote_branches().get(&p.branch).cloned()
                            })
                            .or_else(|| Some(p.head_sha.clone()))
                    }
                })
                .ok_or_else(|| {
                    anyhow::anyhow!("PR {full_name}#{number} not found")
                })?;
            if branch_sha != expected_head_sha {
                anyhow::bail!(
                    "stale head SHA for {full_name}#{number}: expected {expected_head_sha}, remote has {branch_sha}"
                );
            }
            let pr = g
                .prs
                .iter_mut()
                .find(|p| p.repo == full_name && p.number == number)
                .expect("checked");
            if pr.state == PullState::Draft {
                anyhow::bail!("cannot merge draft PR");
            }
            pr.state = PullState::Merged;
            Ok(format!("merged-{number}"))
        })();
        Box::pin(async move { res })
    }

    fn update_pull_body<'a>(
        &'a self,
        full_name: &'a str,
        number: u64,
        body: &'a str,
    ) -> HostFuture<'a, anyhow::Result<()>> {
        let mut g = self.inner.lock().unwrap();
        if let Some(pr) = g
            .prs
            .iter_mut()
            .find(|p| p.repo == full_name && p.number == number)
        {
            pr.body = body.to_owned();
        }
        Box::pin(async { Ok(()) })
    }
}

// ---------------------------------------------------------------------------
// Tiny in-memory ShippingPort fake with durable log + crash/restart injection
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Default)]
enum MemShipping {
    #[default]
    Unshipped,
    Drafting {
        draft: PullRequest,
        snapshot: DraftSnapshot,
    },
    Shipping {
        draft: PullRequest,
        snapshot: DraftSnapshot,
        progress: Vec<RepoShipProgress>,
        local_bookmarks: Vec<LocalBookmark>,
    },
    Open(Vec<OpenPr>),
    Merged,
}

#[derive(Default)]
struct PortState {
    running: bool,
    mem: MemShipping,
    durable_log: Vec<ShippedRecord>,
    /// If `Some(n)`, persist_ship_progress succeeds `n` times and then fails
    /// simulating a mid-ship crash right after writing progress.
    crash_after_writes: Option<usize>,
    update_calls: BTreeMap<String, usize>,
    fail_next_update: BTreeMap<String, String>,
}

struct FakeShippingPort {
    vcs_by_name: BTreeMap<String, Arc<FakeShipVcs>>,
    forge_by_name: BTreeMap<String, String>,
    forge: Arc<FakeShipForge>,
    state: Mutex<PortState>,
}

impl FakeShippingPort {
    fn new() -> Self {
        let mut vcs_by_name = BTreeMap::new();
        let mut forge_by_name = BTreeMap::new();
        let mut vcs_by_forge = BTreeMap::new();

        for (name, forge_repo) in FORGE_REPOS {
            let vcs = FakeShipVcs::new(name, true);
            vcs_by_name.insert(name.to_owned(), vcs.clone());
            forge_by_name.insert(name.to_owned(), forge_repo.to_owned());
            vcs_by_forge.insert(forge_repo.to_owned(), vcs);
        }
        vcs_by_name
            .insert(LOCAL_REPO.to_owned(), FakeShipVcs::new(LOCAL_REPO, false));

        let forge = FakeShipForge::new(vcs_by_forge);
        Self {
            vcs_by_name,
            forge_by_name,
            forge,
            state: Mutex::new(PortState::default()),
        }
    }

    fn vcs(&self, name: &str) -> &Arc<FakeShipVcs> {
        &self.vcs_by_name[name]
    }

    fn latest_durable(&self) -> Option<ShippedRecord> {
        self.state.lock().unwrap().durable_log.last().cloned()
    }

    /// Simulates a full process restart: wipes in-memory state and restores
    /// strictly via production `restore_from_record`.
    fn restart(&self) {
        let mut st = self.state.lock().unwrap();
        st.running = false;
        st.crash_after_writes = None;
        let restored = st
            .durable_log
            .last()
            .map(restore_from_record)
            .unwrap_or(RestoredShipping::None);
        st.mem = match restored {
            RestoredShipping::Merged => MemShipping::Merged,
            RestoredShipping::InProgress {
                draft,
                progress,
                local_bookmarks,
            } => MemShipping::Shipping {
                draft: *draft,
                snapshot: DraftSnapshot::new(),
                progress,
                local_bookmarks,
            },
            RestoredShipping::Open(prs) => MemShipping::Open(prs),
            RestoredShipping::None => MemShipping::Unshipped,
        };
    }
}

impl ShippingPort for FakeShippingPort {
    fn is_running(&self, _run: &RunId) -> bool {
        self.state.lock().unwrap().running
    }

    fn mounted_repos<'a>(
        &'a self,
        _run: &'a RunId,
    ) -> HostFuture<'a, anyhow::Result<Vec<ShipRepoHandle>>> {
        let handles = ALL_REPOS
            .iter()
            .map(|name| ShipRepoHandle {
                repo_name: (*name).to_owned(),
                forge_repo: self.forge_by_name.get(*name).cloned(),
                vcs: self.vcs_by_name[*name].clone(),
            })
            .collect();
        Box::pin(async move { Ok(handles) })
    }

    fn resolve_repo<'a>(
        &'a self,
        _run: &'a RunId,
        repo_name: &'a str,
        forge_repo: &'a str,
    ) -> HostFuture<'a, anyhow::Result<ShipRepoHandle>> {
        let resolved_name = if self.vcs_by_name.contains_key(repo_name) {
            repo_name.to_owned()
        } else {
            self.forge_by_name
                .iter()
                .find(|(_, f)| f.as_str() == forge_repo)
                .map(|(n, _)| n.clone())
                .unwrap_or_else(|| "api".to_owned())
        };
        let handle = ShipRepoHandle {
            repo_name: resolved_name.clone(),
            forge_repo: self.forge_by_name.get(&resolved_name).cloned(),
            vcs: self.vcs_by_name[&resolved_name].clone(),
        };
        Box::pin(async move { Ok(handle) })
    }

    fn local_repo<'a>(
        &'a self,
        repo_name: &'a str,
    ) -> HostFuture<'a, anyhow::Result<Option<Arc<dyn ShipVcs>>>> {
        let res = self
            .vcs_by_name
            .get(repo_name)
            .cloned()
            .map(|v| v as Arc<dyn ShipVcs>);
        Box::pin(async move { Ok(res) })
    }

    fn workspace_of<'a>(
        &'a self,
        _run: &'a RunId,
    ) -> HostFuture<'a, Option<String>> {
        Box::pin(async { Some("ws-run".to_owned()) })
    }

    fn workspace_exists(&self, _vcs: &dyn ShipVcs, _workspace: &str) -> bool {
        true
    }

    fn forge(&self) -> Option<Arc<dyn Forge>> {
        Some(self.forge.clone())
    }

    fn forge_remote<'a>(
        &'a self,
        repo_name: &'a str,
    ) -> HostFuture<'a, anyhow::Result<Remote>> {
        let url = format!("https://fake.example/{repo_name}.git");
        Box::pin(async move { Ok(Remote { url, token: None }) })
    }

    fn update_repo<'a>(
        &'a self,
        repo_name: &'a str,
    ) -> HostFuture<'a, anyhow::Result<()>> {
        let res = {
            let mut st = self.state.lock().unwrap();
            *st.update_calls.entry(repo_name.to_owned()).or_insert(0) += 1;
            if let Some(err) = st.fail_next_update.remove(repo_name) {
                Err(anyhow::anyhow!("{err}"))
            } else {
                if let Some(vcs) = self.vcs_by_name.get(repo_name) {
                    let mut g = vcs.inner.lock().unwrap();
                    if g.fetch_resolves_missing_base {
                        g.missing_base = false;
                    }
                }
                Ok(())
            }
        };
        Box::pin(async move { res })
    }

    fn persist_ship_progress<'a>(
        &'a self,
        _run: &'a RunId,
        record: &'a ShippedRecord,
        draft_view: PullRequest,
        snapshot: DraftSnapshot,
        progress: Vec<RepoShipProgress>,
        local_bookmarks: Vec<LocalBookmark>,
    ) -> HostFuture<'a, anyhow::Result<()>> {
        let mut st = self.state.lock().unwrap();
        st.durable_log.push(record.clone());
        st.mem = MemShipping::Shipping {
            draft: draft_view,
            snapshot,
            progress,
            local_bookmarks,
        };
        let crashed = if let Some(rem) = st.crash_after_writes.as_mut() {
            if *rem == 0 {
                st.crash_after_writes = None;
                true
            } else {
                *rem -= 1;
                false
            }
        } else {
            false
        };
        Box::pin(async move {
            if crashed {
                anyhow::bail!("simulated crash after persisting progress");
            }
            Ok(())
        })
    }

    fn persist_open_record<'a>(
        &'a self,
        _run: &'a RunId,
        record: &'a ShippedRecord,
        _wake_watcher: bool,
        _notify_stage: Option<&'a str>,
    ) -> HostFuture<'a, anyhow::Result<()>> {
        let mut st = self.state.lock().unwrap();
        st.durable_log.push(record.clone());
        st.mem = MemShipping::Open(record.prs.clone());
        Box::pin(async { Ok(()) })
    }

    fn persist_finalized_record<'a>(
        &'a self,
        _run: &'a RunId,
        record: &'a ShippedRecord,
        _prs_count: usize,
        _touched_repos: Vec<String>,
    ) -> HostFuture<'a, anyhow::Result<()>> {
        let mut st = self.state.lock().unwrap();
        st.durable_log.push(record.clone());
        st.mem = MemShipping::Merged;
        Box::pin(async { Ok(()) })
    }
}

// ---------------------------------------------------------------------------
// Harness helper: prepare a draft from current VCS state
// ---------------------------------------------------------------------------

async fn prepare_draft(
    port: &FakeShippingPort,
    run: &RunId,
    as_draft: bool,
    keep_pushing: bool,
) -> Option<PullRequest> {
    let coord = ShippingCoordinator::new(port);
    let snapshot = coord.capture_draft_snapshot(run).await.unwrap();

    let mut forge_entries = Vec::new();
    for (name, forge_repo) in FORGE_REPOS {
        let stack = port.vcs(name).stack();
        if stack.is_empty() {
            continue;
        }
        forge_entries.push(RepoPullRequest {
            repo: forge_repo.to_owned(),
            repo_name: name.to_owned(),
            head: format!("heiko/{}", run.0),
            base: "main".to_owned(),
            mergeable: true,
            summary: String::new(),
            tests: None,
            title: format!("PR for {name}"),
            body: format!("Body for {name}"),
            commits: stack
                .iter()
                .map(|c| PrCommit {
                    title: c.description.clone(),
                    added: 1,
                    removed: 0,
                })
                .collect(),
            draft: as_draft,
            push_error: None,
            state: PrState::Draft,
            revisions: Default::default(),
        });
    }

    let mut local_bookmarks = Vec::new();
    if !port.vcs(LOCAL_REPO).stack().is_empty() {
        let existing: Vec<String> = port
            .vcs(LOCAL_REPO)
            .local_bookmarks_map()
            .keys()
            .cloned()
            .collect();
        let bookmark = allocate_local_bookmark("feat", &existing);
        local_bookmarks.push(LocalBookmark {
            repo: LOCAL_REPO.to_owned(),
            bookmark,
            target: None,
        });
    }

    let draft = if let Some((first, rest)) = forge_entries.split_first() {
        PullRequest {
            repo: first.repo.clone(),
            repo_name: first.repo_name.clone(),
            head: first.head.clone(),
            base: first.base.clone(),
            mergeable: true,
            title: first.title.clone(),
            body: first.body.clone(),
            commits: first.commits.clone(),
            draft: as_draft,
            keep_pushing,
            state: PrState::Draft,
            siblings: rest.to_vec(),
            local_bookmarks,
            ..PullRequest::default()
        }
    } else if !local_bookmarks.is_empty() {
        let first = &local_bookmarks[0];
        PullRequest {
            repo: String::new(),
            repo_name: first.repo.clone(),
            head: first.bookmark.clone(),
            base: "local".into(),
            mergeable: true,
            title: format!("Ship {}", first.bookmark),
            draft: false,
            keep_pushing,
            state: PrState::Draft,
            local_bookmarks,
            ..PullRequest::default()
        }
    } else {
        return None;
    };

    let mut st = port.state.lock().unwrap();
    match st.mem {
        MemShipping::Unshipped | MemShipping::Drafting { .. } => {
            st.mem = MemShipping::Drafting {
                draft: draft.clone(),
                snapshot,
            };
            Some(draft)
        }
        _ => None,
    }
}

// ---------------------------------------------------------------------------
// Oracle & invariants checked after every step
// ---------------------------------------------------------------------------

fn assert_invariants(port: &FakeShippingPort, run: &RunId) {
    // 1. No duplicate PRs on the forge for the same (repo, branch).
    let forge_prs = port.forge.prs();
    let mut seen = BTreeSet::new();
    for pr in &forge_prs {
        assert!(
            seen.insert((pr.repo.clone(), pr.branch.clone())),
            "duplicate PR opened for {} branch {}",
            pr.repo,
            pr.branch
        );
    }

    // 2. Untouched repos never receive pushed branches, PRs, or local bookmarks.
    for (name, forge_repo) in FORGE_REPOS {
        if port.vcs(name).stack().is_empty() {
            assert!(
                port.vcs(name).remote_branches().is_empty(),
                "untouched forge repo {name} received a pushed branch"
            );
            assert!(
                !forge_prs.iter().any(|p| p.repo == forge_repo),
                "untouched forge repo {forge_repo} received a PR"
            );
        }
    }
    if port.vcs(LOCAL_REPO).stack().is_empty() {
        assert!(
            port.vcs(LOCAL_REPO).local_bookmarks_map().is_empty(),
            "untouched local repo {LOCAL_REPO} received a ship/* bookmark"
        );
    }

    // 3. Every durably opened PR exists on the forge with matching number.
    if let Some(rec) = port.latest_durable() {
        for pr in &rec.prs {
            assert!(
                forge_prs
                    .iter()
                    .any(|f| f.repo == pr.forge_repo && f.number == pr.number),
                "durable record references missing forge PR {}#{}",
                pr.forge_repo,
                pr.number
            );
        }
        // 4. If durable record is finalized (`merged == true`), every PR in it
        //    must be merged on the forge and progress must be empty.
        if rec.merged {
            assert!(rec.progress.is_empty());
            for pr in &rec.prs {
                let f = forge_prs
                    .iter()
                    .find(|f| f.repo == pr.forge_repo && f.number == pr.number)
                    .expect("checked above");
                assert_eq!(
                    f.state,
                    PullState::Merged,
                    "finalized record for {} has non-merged forge PR {}#{}",
                    run.0,
                    pr.forge_repo,
                    pr.number
                );
            }
        }
    }
}

// ---------------------------------------------------------------------------
// Hegel model (module name `shipping_coordinator_model` ends with `_model`
// so `.config/nextest.toml` picks it up under the `models` profile!)
// ---------------------------------------------------------------------------

#[hegel::test(test_cases = 200)]
#[allow(
    clippy::disallowed_methods,
    reason = "test entry point driving async coordinator"
)]
fn multi_repo_shipping_coordinator_model(tc: TestCase) {
    let rt = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();
    let run = RunId("run-model".into());
    let port = FakeShippingPort::new();
    let coord = ShippingCoordinator::new(&port);

    let steps: usize = tc.draw(gs::integers().min_value(8).max_value(24));
    let mut commit_seq: u64 = 1;
    let mut ext_seq: u64 = 1;

    rt.block_on(async {
            for _ in 0..steps {
                let action: u8 = tc.draw(gs::integers().min_value(0).max_value(9));
                match action {
                    // 0: Add a commit to a random repo
                    0 => {
                        let idx: usize =
                            tc.draw(gs::integers().min_value(0).max_value(2));
                        port.vcs(ALL_REPOS[idx]).add_commit(commit_seq);
                        commit_seq += 1;
                    }
                    // 1: Toggle uncommitted edits in a random repo
                    1 => {
                        let idx: usize =
                            tc.draw(gs::integers().min_value(0).max_value(2));
                        let dirty: bool = tc.draw(gs::booleans());
                        port.vcs(ALL_REPOS[idx]).set_uncommitted(dirty);
                    }
                    // 2: Toggle active-turn running flag
                    2 => {
                        let running: bool = tc.draw(gs::booleans());
                        port.state.lock().unwrap().running = running;
                    }
                    // 3: Prepare draft from current VCS state
                    3 => {
                        let as_draft: bool = tc.draw(gs::booleans());
                        let keep_pushing: bool = tc.draw(gs::booleans());
                        let _ = prepare_draft(&port, &run, as_draft, keep_pushing)
                            .await;
                    }
                    // 4: Ship (or resume shipping) with optional fault injection
                    4 => {
                        let (
                            resuming,
                            draft,
                            progress,
                            local_bookmarks,
                            saved_snapshot,
                        ) = {
                            let st = port.state.lock().unwrap();
                            match &st.mem {
                                MemShipping::Drafting { draft, snapshot } => (
                                    false,
                                    draft.clone(),
                                    Vec::new(),
                                    draft.local_bookmarks.clone(),
                                    snapshot.clone(),
                                ),
                                MemShipping::Shipping {
                                    draft,
                                    snapshot,
                                    progress,
                                    local_bookmarks,
                                } => (
                                    true,
                                    draft.clone(),
                                    progress.clone(),
                                    local_bookmarks.clone(),
                                    snapshot.clone(),
                                ),
                                _ => continue,
                            }
                        };

                        let fault: u8 =
                            tc.draw(gs::integers().min_value(0).max_value(5));
                        let fault_repo_idx: usize =
                            tc.draw(gs::integers().min_value(0).max_value(1));
                        let (fault_name, fault_forge) =
                            FORGE_REPOS[fault_repo_idx];

                        match fault {
                            1 => port.vcs(fault_name).set_fail_next_push(Some(
                                "transient push error".into(),
                            )),
                            2 => port.vcs(fault_name).set_fail_next_push(Some(
                                "The requested URL returned error: 403".into(),
                            )),
                            3 => port.forge.set_fail_next_open(
                                fault_forge,
                                Some("transient open_pull error".into()),
                            ),
                            4 => {
                                port.state.lock().unwrap().crash_after_writes =
                                    Some(0);
                            }
                            _ => {}
                        }

                        let was_running = port.is_running(&run);
                        let current_snap =
                            coord.capture_draft_snapshot(&run).await.unwrap();
                        let stale = !resuming
                            && !saved_snapshot.is_empty()
                            && current_snap != saved_snapshot;
                        let prs_before = port.forge.prs().len();

                        let res = coord
                            .ship_pull_requests(
                                &run,
                                ShipRequest {
                                    draft: &draft,
                                    title: &draft.title,
                                    body: &draft.body,
                                    as_draft: draft.draft,
                                    keep_pushing: draft.keep_pushing,
                                    reviewers: &[],
                                    sibling_edits: &[],
                                },
                                ShipResumeState {
                                    resuming,
                                    progress,
                                    local_bookmarks,
                                    saved_snapshot,
                                },
                            )
                            .await;

                        // Clear leftover unused faults so later steps start clean.
                        for (name, forge_repo) in FORGE_REPOS {
                            port.vcs(name).set_fail_next_push(None);
                            port.forge.set_fail_next_open(forge_repo, None);
                        }
                        port.state.lock().unwrap().crash_after_writes = None;

                        if !resuming && (was_running || stale) {
                            assert!(
                                res.is_err(),
                                "fresh ship must refuse when running={was_running} or stale={stale}"
                            );
                            assert_eq!(
                                port.forge.prs().len(),
                                prs_before,
                                "refused fresh ship must not open any PR"
                            );
                        } else if let Ok(ShipOutcome::Opened {
                            record, ..
                        }) = res
                        {
                            let mut st = port.state.lock().unwrap();
                            st.durable_log.push(record.clone());
                            st.mem = MemShipping::Open(record.prs);
                        }
                    }
                    // 5: Restart (drop all in-memory state and restore from durable log)
                    5 => {
                        port.restart();
                    }
                    // 6: Keep-pushing with optional partial push failure or history rewrite
                    6 => {
                        let open_list = {
                            let st = port.state.lock().unwrap();
                            match &st.mem {
                                MemShipping::Open(prs) => prs.clone(),
                                _ => continue,
                            }
                        };
                        let local_bookmarks = port
                            .latest_durable()
                            .map(|r| r.local_bookmarks)
                            .unwrap_or_default();

                        let mode: u8 =
                            tc.draw(gs::integers().min_value(0).max_value(3));
                        let target_idx: usize =
                            tc.draw(gs::integers().min_value(0).max_value(1));
                        let (target_name, _) = FORGE_REPOS[target_idx];
                        // Whether a commit the PR already published was
                        // rewritten: rewriting a tip that was never pushed
                        // is ordinary new work, which pushes cleanly.
                        let mut rewrote_published = false;
                        match mode {
                            1 => port.vcs(target_name).set_fail_next_push(Some(
                                "keep-push failed".into(),
                            )),
                            2 => {
                                let tip = port
                                    .vcs(target_name)
                                    .stack()
                                    .last()
                                    .map(|c| c.commit_id.clone());
                                let published = tip.is_some_and(|tip| {
                                    open_list.iter().any(|p| {
                                        p.repo_name == target_name
                                            && p.published_commits.contains(&tip)
                                    })
                                });
                                rewrote_published = port
                                    .vcs(target_name)
                                    .rewrite_tip(commit_seq)
                                    && published;
                                commit_seq += 1;
                            }
                            _ => {}
                        }

                        let outcome = coord
                            .push_later_commits(&run, open_list, local_bookmarks)
                            .await
                            .unwrap();

                        port.vcs(target_name).set_fail_next_push(None);

                        if rewrote_published {
                            // If this repo had a live keep_pushing PR with published
                            // commits, it must have surfaced a push_error.
                            if let Some(pr) = outcome.open_list.iter().find(|p| {
                                p.repo_name == target_name
                                    && p.keep_pushing
                                    && p.state.is_live()
                                    && !p.published_commits.is_empty()
                            }) {
                                assert!(
                                    pr.push_error.is_some(),
                                    "rewritten published history must record push_error"
                                );
                            }
                        }
                    }
                    // 7: External forge event (ready draft, external commit, external merge/close/reopen)
                    7 => {
                        let repo_idx: usize =
                            tc.draw(gs::integers().min_value(0).max_value(1));
                        let (_, forge_repo) = FORGE_REPOS[repo_idx];
                        let event: u8 =
                            tc.draw(gs::integers().min_value(0).max_value(4));
                        port.forge.mutate_pr(forge_repo, |pr| {
                            if pr.state == PullState::Merged {
                                return;
                            }
                            match event {
                                0 => pr.state = PullState::Open,
                                1 => {
                                    pr.head_sha = format!("ext-{ext_seq}");
                                    ext_seq += 1;
                                }
                                2 => pr.state = PullState::Merged,
                                3 => pr.state = PullState::Closed,
                                _ => {
                                    if pr.state == PullState::Closed {
                                        pr.state = PullState::Open;
                                    }
                                }
                            }
                        });
                    }
                    // 8: Poll forge status and finalize if all merged
                    8 => {
                        let open_list = {
                            let st = port.state.lock().unwrap();
                            match &st.mem {
                                MemShipping::Open(prs) => prs.clone(),
                                _ => continue,
                            }
                        };
                        let local_bookmarks = port
                            .latest_durable()
                            .map(|r| r.local_bookmarks)
                            .unwrap_or_default();
                        let polled =
                            coord.poll_pull_requests(open_list).await.unwrap();
                        // ADR 0082: checks the forge reported are bound to
                        // the branch head they were reported for.
                        for pr in &polled.open_list {
                            if let PrState::Opened { .. } = pr.state {
                                assert_eq!(
                                    pr.checks_on.as_deref(),
                                    Some(pr.head.as_str()),
                                    "polled checks are bound to the head"
                                );
                                assert_eq!(
                                    pr.revisions().checks_on,
                                    pr.revisions().pushed,
                                );
                            }
                        }
                        if polled.all_merged {
                            let had_unshipped = coord
                                .unshipped_work(
                                    &run,
                                    &polled.open_list,
                                    &local_bookmarks,
                                )
                                .await
                                .unwrap()
                                .is_some();
                            let fin = coord
                                .finalize_merged_run(
                                    &run,
                                    polled.open_list,
                                    local_bookmarks,
                                )
                                .await
                                .unwrap();
                            if had_unshipped {
                                assert!(
                                    matches!(
                                        fin,
                                        FinalizeOutcome::DeferredUnshipped(_)
                                    ),
                                    "unshipped local work must defer finalization"
                                );
                            } else {
                                assert!(
                                    matches!(
                                        fin,
                                        FinalizeOutcome::Finalized { .. }
                                    ),
                                    "clean all-merged PR set must finalize"
                                );
                            }
                        } else if polled.changed {
                            let rec = ShippedRecord {
                                prs: polled.open_list,
                                local_bookmarks,
                                merged: false,
                                progress: Vec::new(),
                            };
                            port.persist_open_record(&run, &rec, false, None)
                                .await
                                .unwrap();
                        }
                    }
                    // 9: Merge PRs with optional partial merge failure
                    _ => {
                        let open_list = {
                            let st = port.state.lock().unwrap();
                            match &st.mem {
                                MemShipping::Open(prs) => prs.clone(),
                                _ => continue,
                            }
                        };
                        let local_bookmarks = port
                            .latest_durable()
                            .map(|r| r.local_bookmarks)
                            .unwrap_or_default();

                        let fail_idx: u8 =
                            tc.draw(gs::integers().min_value(0).max_value(2));
                        if fail_idx < 2 {
                            port.forge.set_fail_next_merge(
                                FORGE_REPOS[fail_idx as usize].1,
                                Some("transient merge error".into()),
                            );
                        }

                        let has_draft = open_list.iter().any(|p| {
                            !matches!(p.state, PrState::Merged { .. })
                                && p.draft
                        });
                        let was_running = port.is_running(&run);
                        let had_unshipped = coord
                            .unshipped_work(&run, &open_list, &local_bookmarks)
                            .await
                            .unwrap()
                            .is_some();

                        let res = coord
                            .merge_pull_requests(
                                &run,
                                open_list,
                                local_bookmarks.clone(),
                                MergeMethod::Squash,
                            )
                            .await;

                        for (_, forge_repo) in FORGE_REPOS {
                            port.forge.set_fail_next_merge(forge_repo, None);
                        }

                        if was_running || has_draft || had_unshipped {
                            assert!(
                                res.is_err(),
                                "merge must refuse when running={was_running}, draft={has_draft}, unshipped={had_unshipped}"
                            );
                        } else if let Ok(outcome) = res
                            && outcome.all_merged
                        {
                            let _ = coord
                                .finalize_merged_run(
                                    &run,
                                    outcome.open_list,
                                    local_bookmarks,
                                )
                                .await
                                .unwrap();
                        }
                    }
                }

                assert_invariants(&port, &run);
            }
        });
}

// ---------------------------------------------------------------------------
// Deterministic unit tests pinning critical failure & recovery edge cases
// ---------------------------------------------------------------------------

#[test]
#[allow(
    clippy::disallowed_methods,
    reason = "test entry point driving async coordinator"
)]
fn partial_ship_push_and_open_failures_resume_after_restart_without_duplicates()
{
    let rt = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();
    let run = RunId("run-resume".into());
    let port = FakeShippingPort::new();
    let coord = ShippingCoordinator::new(&port);

    rt.block_on(async {
        port.vcs("api").add_commit(1);
        port.vcs("web").add_commit(2);
        let draft = prepare_draft(&port, &run, false, true).await.unwrap();
        let snap = coord.capture_draft_snapshot(&run).await.unwrap();

        // Fail `open_pull` on repo 1 (`acme/web`) AFTER repo 0 opens and repo 1 pushes!
        port.forge
            .set_fail_next_open("acme/web", Some("502 Bad Gateway".into()));

        let err = coord
            .ship_pull_requests(
                &run,
                ShipRequest {
                    draft: &draft,
                    title: &draft.title,
                    body: &draft.body,
                    as_draft: false,
                    keep_pushing: true,
                    reviewers: &[],
                    sibling_edits: &[],
                },
                ShipResumeState {
                    resuming: false,
                    progress: Vec::new(),
                    local_bookmarks: Vec::new(),
                    saved_snapshot: snap,
                },
            )
            .await
            .unwrap_err();
        assert!(format!("{err:#}").contains("502 Bad Gateway"));

        // Simulate full process crash & restart.
        port.restart();
        let (resumed_draft, progress, locals) =
            match &port.state.lock().unwrap().mem {
                MemShipping::Shipping {
                    draft,
                    progress,
                    local_bookmarks,
                    ..
                } => (draft.clone(), progress.clone(), local_bookmarks.clone()),
                other => {
                    panic!("expected Shipping after restart, got {other:?}")
                }
            };
        assert!(matches!(progress[0].state, RepoShipState::Opened(_)));
        assert!(matches!(progress[1].state, RepoShipState::Pushed { .. }));

        // Resume shipping: repo 0 must NOT be re-opened, repo 1 opens cleanly.
        let ShipOutcome::Opened { record, .. } = coord
            .ship_pull_requests(
                &run,
                ShipRequest {
                    draft: &resumed_draft,
                    title: &resumed_draft.title,
                    body: &resumed_draft.body,
                    as_draft: false,
                    keep_pushing: true,
                    reviewers: &[],
                    sibling_edits: &[],
                },
                ShipResumeState {
                    resuming: true,
                    progress,
                    local_bookmarks: locals,
                    saved_snapshot: DraftSnapshot::new(),
                },
            )
            .await
            .unwrap()
        else {
            panic!("expected Opened");
        };

        assert_eq!(record.prs.len(), 2);
        assert_eq!(port.forge.prs().len(), 2);
        assert_invariants(&port, &run);
    });
}

#[test]
#[allow(
    clippy::disallowed_methods,
    reason = "test entry point driving async coordinator"
)]
fn partial_merge_persists_first_repo_and_resumes_second_after_restart() {
    let rt = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();
    let run = RunId("run-partial-merge".into());
    let port = FakeShippingPort::new();
    let coord = ShippingCoordinator::new(&port);

    rt.block_on(async {
        port.vcs("api").add_commit(1);
        port.vcs("web").add_commit(2);
        let draft = prepare_draft(&port, &run, false, true).await.unwrap();
        let snap = coord.capture_draft_snapshot(&run).await.unwrap();
        let ShipOutcome::Opened { record, .. } = coord
            .ship_pull_requests(
                &run,
                ShipRequest {
                    draft: &draft,
                    title: &draft.title,
                    body: &draft.body,
                    as_draft: false,
                    keep_pushing: true,
                    reviewers: &[],
                    sibling_edits: &[],
                },
                ShipResumeState {
                    resuming: false,
                    progress: Vec::new(),
                    local_bookmarks: Vec::new(),
                    saved_snapshot: snap,
                },
            )
            .await
            .unwrap()
        else {
            panic!("expected Opened");
        };
        port.persist_open_record(&run, &record, false, None)
            .await
            .unwrap();

        // Fail merge on repo 1 (`acme/web`) after repo 0 (`acme/api`) merges.
        port.forge
            .set_fail_next_merge("acme/web", Some("branch protection".into()));
        let err = coord
            .merge_pull_requests(
                &run,
                record.prs.clone(),
                Vec::new(),
                MergeMethod::Squash,
            )
            .await
            .unwrap_err();
        assert!(format!("{err:#}").contains("branch protection"));

        // Restart: repo 0 is durably Merged, repo 1 is still Opened.
        port.restart();
        let restored_prs = match &port.state.lock().unwrap().mem {
            MemShipping::Open(prs) => prs.clone(),
            other => panic!("expected Open after partial merge, got {other:?}"),
        };
        assert!(matches!(restored_prs[0].state, PrState::Merged { .. }));
        assert!(matches!(restored_prs[1].state, PrState::Opened { .. }));

        // Retry merge: skips repo 0, merges repo 1, and finalizes!
        let outcome = coord
            .merge_pull_requests(
                &run,
                restored_prs,
                Vec::new(),
                MergeMethod::Squash,
            )
            .await
            .unwrap();
        assert!(outcome.all_merged);
        let fin = coord
            .finalize_merged_run(&run, outcome.open_list, Vec::new())
            .await
            .unwrap();
        assert!(matches!(
            fin,
            FinalizeOutcome::Finalized { prs_count: 2, .. }
        ));
        assert_invariants(&port, &run);
    });
}

#[test]
#[allow(
    clippy::disallowed_methods,
    reason = "test entry point driving async coordinator"
)]
fn stale_draft_and_unshipped_work_are_refused_and_defer_finalization() {
    let rt = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();
    let run = RunId("run-guards".into());
    let port = FakeShippingPort::new();
    let coord = ShippingCoordinator::new(&port);

    rt.block_on(async {
        port.vcs("api").add_commit(1);
        let draft = prepare_draft(&port, &run, false, true).await.unwrap();
        let snap = coord.capture_draft_snapshot(&run).await.unwrap();

        // Add another commit after preparing draft -> stale draft refused!
        port.vcs("api").add_commit(2);
        let err = coord
            .ship_pull_requests(
                &run,
                ShipRequest {
                    draft: &draft,
                    title: &draft.title,
                    body: &draft.body,
                    as_draft: false,
                    keep_pushing: true,
                    reviewers: &[],
                    sibling_edits: &[],
                },
                ShipResumeState {
                    resuming: false,
                    progress: Vec::new(),
                    local_bookmarks: Vec::new(),
                    saved_snapshot: snap,
                },
            )
            .await
            .unwrap_err();
        assert!(format!("{err:#}").contains("changed since"));
        assert!(port.forge.prs().is_empty());

        // Re-prepare and ship cleanly.
        let draft2 = prepare_draft(&port, &run, false, true).await.unwrap();
        let snap2 = coord.capture_draft_snapshot(&run).await.unwrap();
        let ShipOutcome::Opened { record, .. } = coord
            .ship_pull_requests(
                &run,
                ShipRequest {
                    draft: &draft2,
                    title: &draft2.title,
                    body: &draft2.body,
                    as_draft: false,
                    keep_pushing: true,
                    reviewers: &[],
                    sibling_edits: &[],
                },
                ShipResumeState {
                    resuming: false,
                    progress: Vec::new(),
                    local_bookmarks: Vec::new(),
                    saved_snapshot: snap2,
                },
            )
            .await
            .unwrap()
        else {
            panic!("expected Opened");
        };
        port.persist_open_record(&run, &record, false, None)
            .await
            .unwrap();

        // Add unshipped commit, then externally merge the PR on the forge:
        // finalize_merged_run MUST defer finalization!
        port.vcs("api").add_commit(3);
        port.forge
            .mutate_pr("acme/api", |pr| pr.state = PullState::Merged);
        let polled = coord.poll_pull_requests(record.prs).await.unwrap();
        assert!(polled.all_merged);
        let fin = coord
            .finalize_merged_run(&run, polled.open_list, Vec::new())
            .await
            .unwrap();
        assert!(matches!(fin, FinalizeOutcome::DeferredUnshipped(_)));
        assert!(!port.latest_durable().unwrap().merged);
        assert_invariants(&port, &run);
    });
}

/// Pin: rewriting a run's tip that was never pushed is new work, which
/// keep-pushing publishes cleanly; rewriting a commit the pull request
/// already published is refused with a push error (#18). The model once
/// demanded a push error for any rewrite while commits were published.
#[test]
fn rewriting_an_unpublished_tip_pushes_and_a_published_one_is_refused() {
    let run = RunId("run-rewrite-tip".into());
    let port = FakeShippingPort::new();
    let coord = ShippingCoordinator::new(&port);

    heiko_testing::block_on(async {
        port.vcs("api").add_commit(1);
        let draft = prepare_draft(&port, &run, false, true).await.unwrap();
        let snap = coord.capture_draft_snapshot(&run).await.unwrap();
        let ShipOutcome::Opened { record, .. } = coord
            .ship_pull_requests(
                &run,
                ShipRequest {
                    draft: &draft,
                    title: &draft.title,
                    body: &draft.body,
                    as_draft: false,
                    keep_pushing: true,
                    reviewers: &[],
                    sibling_edits: &[],
                },
                ShipResumeState {
                    resuming: false,
                    progress: Vec::new(),
                    local_bookmarks: Vec::new(),
                    saved_snapshot: snap,
                },
            )
            .await
            .unwrap()
        else {
            panic!("expected Opened");
        };

        // A later commit, rewritten before it was ever pushed.
        port.vcs("api").add_commit(2);
        assert!(port.vcs("api").rewrite_tip(1));
        let pushed = coord
            .push_later_commits(&run, record.prs, Vec::new())
            .await
            .unwrap();
        let api = pushed
            .open_list
            .iter()
            .find(|p| p.repo_name == "api")
            .unwrap();
        assert!(pushed.any_pushed);
        assert_eq!(api.push_error, None);
        assert_eq!(api.published_commits.len(), 2);

        // Now the tip is published: rewriting it is refused.
        assert!(port.vcs("api").rewrite_tip(2));
        let refused = coord
            .push_later_commits(&run, pushed.open_list, Vec::new())
            .await
            .unwrap();
        let api = refused
            .open_list
            .iter()
            .find(|p| p.repo_name == "api")
            .unwrap();
        assert!(api.push_error.is_some());
    });
}

/// Pin (ADR 0082): the checks the forge reported for a branch head stop
/// vouching once a later turn pushes a new head, until the forge reports
/// for the new one.
#[test]
fn checks_stay_bound_to_the_head_they_ran_on_across_a_push() {
    let run = RunId("run-bound-checks".into());
    let port = FakeShippingPort::new();
    let coord = ShippingCoordinator::new(&port);

    heiko_testing::block_on(async {
        port.vcs("api").add_commit(1);
        let draft = prepare_draft(&port, &run, false, true).await.unwrap();
        let snap = coord.capture_draft_snapshot(&run).await.unwrap();
        let ShipOutcome::Opened { record, .. } = coord
            .ship_pull_requests(
                &run,
                ShipRequest {
                    draft: &draft,
                    title: &draft.title,
                    body: &draft.body,
                    as_draft: false,
                    keep_pushing: true,
                    reviewers: &[],
                    sibling_edits: &[],
                },
                ShipResumeState {
                    resuming: false,
                    progress: Vec::new(),
                    local_bookmarks: Vec::new(),
                    saved_snapshot: snap,
                },
            )
            .await
            .unwrap()
        else {
            panic!("expected Opened");
        };
        assert_eq!(record.prs[0].checks_on, None, "nothing reported yet");

        let polled = coord.poll_pull_requests(record.prs).await.unwrap();
        let checked = polled.open_list[0].head.clone();
        assert_eq!(
            polled.open_list[0].checks_on.as_deref(),
            Some(checked.as_str())
        );

        port.vcs("api").add_commit(2);
        let pushed = coord
            .push_later_commits(&run, polled.open_list, Vec::new())
            .await
            .unwrap();
        assert!(pushed.any_pushed);
        let after = pushed.open_list[0].revisions();
        assert_ne!(after.pushed.as_deref(), Some(checked.as_str()));
        assert_eq!(after.checks_on.as_deref(), Some(checked.as_str()));
        assert_eq!(
            after.revision,
            pushed.open_list[0].published_commits.last().cloned()
        );

        let repolled =
            coord.poll_pull_requests(pushed.open_list).await.unwrap();
        let after = repolled.open_list[0].revisions();
        assert_eq!(after.checks_on, after.pushed);
    });
}

/// Pin (#92): `push_later_commits` scopes repository fetch + single retry
/// strictly to `MissingReplayBase` (preserving the original missing-base error
/// if fetching fails). Replay conflicts, rewritten published history (#18),
/// and unrelated backend failures trigger zero fetches and zero retries.
#[test]
fn push_later_commits_scopes_fetch_and_retry_strictly_to_missing_replay_base() {
    #[derive(Clone, Copy, Debug)]
    enum Case {
        Normal,
        MissingBaseRecovered,
        MissingBaseFetchFailed,
        Conflict,
        RewrittenHistory,
        UnrelatedError,
    }

    let cases = [
        (Case::Normal, (0usize, 1usize, 1usize), true, None),
        (Case::MissingBaseRecovered, (1, 2, 1), true, None),
        (
            Case::MissingBaseFetchFailed,
            (1, 1, 0),
            false,
            Some("not present in the local checkout"),
        ),
        (Case::Conflict, (0, 1, 0), false, Some("would conflict")),
        (
            Case::RewrittenHistory,
            (0, 1, 0),
            false,
            Some("Published pull request history was rewritten"),
        ),
        (
            Case::UnrelatedError,
            (0, 1, 0),
            false,
            Some("backend io timeout"),
        ),
    ];

    heiko_testing::block_on(async {
        for (case, expected_counts, expect_pushed, expected_err_substr) in cases
        {
            let port = FakeShippingPort::new();
            let run = RunId(format!("run-{case:?}").into());
            port.vcs("api").add_commit(1);
            let draft = prepare_draft(&port, &run, false, true).await.unwrap();
            let coord = ShippingCoordinator::new(&port);
            let snap = coord.capture_draft_snapshot(&run).await.unwrap();
            let ShipOutcome::Opened { record, .. } = coord
                .ship_pull_requests(
                    &run,
                    ShipRequest {
                        draft: &draft,
                        title: &draft.title,
                        body: &draft.body,
                        as_draft: false,
                        keep_pushing: true,
                        reviewers: &[],
                        sibling_edits: &[],
                    },
                    ShipResumeState {
                        resuming: false,
                        progress: Vec::new(),
                        local_bookmarks: Vec::new(),
                        saved_snapshot: snap,
                    },
                )
                .await
                .unwrap()
            else {
                panic!("expected Opened");
            };
            port.persist_open_record(&run, &record, false, None)
                .await
                .unwrap();

            // Reset counters before the incremental push_later_commits call.
            {
                let mut g = port.vcs("api").inner.lock().unwrap();
                g.replay_calls = 0;
                g.push_attempts = 0;
            }
            port.state.lock().unwrap().update_calls.clear();

            match case {
                Case::Normal => {
                    port.vcs("api").add_commit(2);
                }
                Case::MissingBaseRecovered => {
                    port.vcs("api").add_commit(2);
                    port.vcs("api").inner.lock().unwrap().missing_base = true;
                }
                Case::MissingBaseFetchFailed => {
                    port.vcs("api").add_commit(2);
                    port.vcs("api").inner.lock().unwrap().missing_base = true;
                    port.state
                        .lock()
                        .unwrap()
                        .fail_next_update
                        .insert("api".into(), "network down".into());
                }
                Case::Conflict => {
                    port.vcs("api").add_commit(2);
                    port.vcs("api").inner.lock().unwrap().fail_next_replay =
                        Some(
                            "would conflict on origin/main: src/lib.rs".into(),
                        );
                }
                Case::RewrittenHistory => {
                    port.vcs("api").rewrite_tip(99);
                    port.vcs("api").add_commit(2);
                }
                Case::UnrelatedError => {
                    port.vcs("api").add_commit(2);
                    port.vcs("api").inner.lock().unwrap().fail_next_replay =
                        Some("backend io timeout".into());
                }
            }

            let open_list = record.prs.clone();
            let outcome = coord
                .push_later_commits(&run, open_list, Vec::new())
                .await
                .unwrap();
            assert_eq!(outcome.any_pushed, expect_pushed, "case={case:?}");

            let fetch_calls = port
                .state
                .lock()
                .unwrap()
                .update_calls
                .get("api")
                .copied()
                .unwrap_or(0);
            let (replay_calls, push_attempts) = {
                let g = port.vcs("api").inner.lock().unwrap();
                (g.replay_calls, g.push_attempts)
            };
            assert_eq!(
                (fetch_calls, replay_calls, push_attempts),
                expected_counts,
                "case={case:?} call counts mismatch"
            );

            if let Some(substr) = expected_err_substr {
                let err_msg = outcome.open_list[0]
                    .push_error
                    .as_deref()
                    .expect("expected push_error");
                assert!(
                    err_msg.contains(substr),
                    "case={case:?}: expected `{substr}` in `{err_msg}`"
                );
                if matches!(case, Case::MissingBaseFetchFailed) {
                    assert!(
                        err_msg.contains("network down"),
                        "expected fetch failure context in `{err_msg}`"
                    );
                }
            } else {
                assert_eq!(outcome.open_list[0].push_error, None);
            }
        }
    });
}

/// Property (#92): across all incremental replay outcomes (normal, missing
/// base resolved by fetch, missing base with failed fetch, missing base still
/// absent after fetch, conflict, rewritten history, unrelated error), fetch
/// and retry happen ONLY on `MissingReplayBase` and are bounded to 1 retry.
#[hegel::test(test_cases = 60)]
fn push_later_commits_retry_policy_is_bounded_and_scoped(tc: TestCase) {
    let mode = tc.draw(gs::integers::<u8>().min_value(0).max_value(6));
    heiko_testing::block_on(async {
        let port = FakeShippingPort::new();
        let run = RunId(format!("prop-92-{mode}").into());
        port.vcs("api").add_commit(1);
        let draft = prepare_draft(&port, &run, false, true).await.unwrap();
        let coord = ShippingCoordinator::new(&port);
        let snap = coord.capture_draft_snapshot(&run).await.unwrap();
        let ShipOutcome::Opened { record, .. } = coord
            .ship_pull_requests(
                &run,
                ShipRequest {
                    draft: &draft,
                    title: &draft.title,
                    body: &draft.body,
                    as_draft: false,
                    keep_pushing: true,
                    reviewers: &[],
                    sibling_edits: &[],
                },
                ShipResumeState {
                    resuming: false,
                    progress: Vec::new(),
                    local_bookmarks: Vec::new(),
                    saved_snapshot: snap,
                },
            )
            .await
            .unwrap()
        else {
            panic!("expected Opened");
        };
        port.persist_open_record(&run, &record, false, None)
            .await
            .unwrap();

        {
            let mut g = port.vcs("api").inner.lock().unwrap();
            g.replay_calls = 0;
            g.push_attempts = 0;
        }
        port.state.lock().unwrap().update_calls.clear();

        let (expected_fetch, expected_replay, expected_push, expect_ok) =
            match mode {
                0 => {
                    port.vcs("api").add_commit(2);
                    (0, 1, 1, true)
                }
                1 => {
                    port.vcs("api").add_commit(2);
                    port.vcs("api").inner.lock().unwrap().missing_base = true;
                    (1, 2, 1, true)
                }
                2 => {
                    port.vcs("api").add_commit(2);
                    port.vcs("api").inner.lock().unwrap().missing_base = true;
                    port.state
                        .lock()
                        .unwrap()
                        .fail_next_update
                        .insert("api".into(), "fetch refused".into());
                    (1, 1, 0, false)
                }
                3 => {
                    port.vcs("api").add_commit(2);
                    let mut g = port.vcs("api").inner.lock().unwrap();
                    g.missing_base = true;
                    g.fetch_resolves_missing_base = false;
                    (1, 2, 0, false)
                }
                4 => {
                    port.vcs("api").add_commit(2);
                    port.vcs("api").inner.lock().unwrap().fail_next_replay =
                        Some("would conflict on origin/main: a.rs".into());
                    (0, 1, 0, false)
                }
                5 => {
                    port.vcs("api").rewrite_tip(55);
                    port.vcs("api").add_commit(2);
                    (0, 1, 0, false)
                }
                _ => {
                    port.vcs("api").add_commit(2);
                    port.vcs("api").inner.lock().unwrap().fail_next_replay =
                        Some("storage offline".into());
                    (0, 1, 0, false)
                }
            };

        let outcome = coord
            .push_later_commits(&run, record.prs, Vec::new())
            .await
            .unwrap();
        let fetch_calls = port
            .state
            .lock()
            .unwrap()
            .update_calls
            .get("api")
            .copied()
            .unwrap_or(0);
        let (replay_calls, push_attempts) = {
            let g = port.vcs("api").inner.lock().unwrap();
            (g.replay_calls, g.push_attempts)
        };
        assert_eq!(
            (fetch_calls, replay_calls, push_attempts),
            (expected_fetch, expected_replay, expected_push),
            "mode={mode}"
        );
        assert_eq!(outcome.any_pushed, expect_ok, "mode={mode}");
        assert_eq!(outcome.open_list[0].push_error.is_none(), expect_ok);
    });
}

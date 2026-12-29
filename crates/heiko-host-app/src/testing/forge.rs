//! A forge for tests, in place of GitHub: it clones and pushes at a
//! `file://` folder of bare repositories, says who is signed in and
//! where the sign-in can push, opens pull requests, tracks statuses and
//! cross-linked bodies, and merges pull requests onto bare `refs/heads/*`.

use std::{
    collections::HashMap,
    path::PathBuf,
    sync::{Arc, Mutex},
};

use heiko_testing::git;
use heiko_ui_plugin::{
    forge::{
        Checks,
        Forge,
        ForgeId,
        ForgeIssue,
        ForgeRepo,
        MergeMethod,
        OpenPull,
        Opened,
        PullState,
        PullStatus,
        RepositoryName,
        ReviewDecision,
    },
    registry::HostFuture,
    vcs::Remote,
};

/// Creates a bare Git repository at `<remote_root>/<full_name>.git` seeded
/// with one commit containing `init_file` (`init_content`).
#[allow(dead_code)]
pub fn make_bare(
    remote_root: &std::path::Path,
    full_name: &str,
    init_file: &str,
    init_content: &str,
) -> PathBuf {
    let src = remote_root.join(format!("src-{}", full_name.replace('/', "-")));
    std::fs::create_dir_all(&src).unwrap();
    git::git(&src, &["init", "--quiet"]);
    std::fs::write(src.join(init_file), init_content).unwrap();
    git::git(&src, &["add", init_file]);
    git::git(&src, &["commit", "--quiet", "-m", "initial"]);
    let bare = remote_root.join(format!("{full_name}.git"));
    std::fs::create_dir_all(bare.parent().unwrap()).unwrap();
    git::git(
        remote_root,
        &[
            "clone",
            "--quiet",
            "--bare",
            src.to_str().unwrap(),
            bare.to_str().unwrap(),
        ],
    );
    bare
}

/// Returns whether `rev` in `bare` contains `path`.
#[allow(dead_code)]
pub fn bare_has(bare: &std::path::Path, rev: &str, path: &str) -> bool {
    git::output(bare, &["cat-file", "-e", &format!("{rev}:{path}")])
        .status
        .success()
}

/// Returns the commit SHA of `refs/heads/<branch>` in `bare`.
#[allow(dead_code)]
pub fn bare_branch(bare: &std::path::Path, branch: &str) -> String {
    git::git(bare, &["rev-parse", &format!("refs/heads/{branch}")])
}

/// The token a signed-in fake hands out with its remotes.
pub const TOKEN: &str = "ghu_token";

#[derive(Clone)]
struct StoredPull {
    number: u64,
    pull: OpenPull,
    state: PullState,
    review: ReviewDecision,
    checks: Checks,
    mergeable: Option<bool>,
}

/// Pause one forge reply while the host receives another command.
#[derive(Default)]
struct Gate(Mutex<Option<Pause>>);

pub type Pause = (Arc<tokio::sync::Notify>, Arc<tokio::sync::Notify>);

impl Gate {
    fn hold(&self) -> Pause {
        let pause = Pause::default();
        *self.0.lock().unwrap() = Some(pause.clone());
        pause
    }

    async fn wait(&self) {
        let pause = self.0.lock().unwrap().take();
        if let Some((entered, release)) = pause {
            entered.notify_one();
            release.notified().await;
        }
    }
}

/// A fake GitHub whose repositories are `<web>/<owner>/<name>.git`.
pub struct FakeForge {
    id: ForgeId,
    web: String,
    user: Mutex<Option<String>>,
    /// Whether the sign-in can push to each repository.
    push: bool,
    /// The pull requests it opened, in order.
    pulls: Mutex<Vec<StoredPull>>,
    /// What it was asked that reaches GitHub's API, in order.
    asked: Mutex<Vec<String>>,
    /// One-shot injected failures keyed by `full_name`.
    fail_open: Mutex<HashMap<String, String>>,
    fail_merge: Mutex<HashMap<String, String>>,
    fail_status: Mutex<HashMap<String, String>>,
    /// Optional pause gate for the next `pull_status` call (post-read).
    status_gate: Gate,
    agent_review_gate: Gate,
    merge_gate: Gate,
    drop_reply: std::sync::atomic::AtomicBool,
    drop_merge_reply: std::sync::atomic::AtomicBool,
}

impl FakeForge {
    /// Signed out, its repositories under `web`; the sign-in, once there
    /// is one, can push to them.
    pub fn at(web: impl Into<String>) -> Self {
        Self {
            id: ForgeId::try_from("github".to_owned()).unwrap(),
            web: web.into(),
            user: Mutex::new(None),
            push: true,
            pulls: Mutex::default(),
            asked: Mutex::default(),
            fail_open: Mutex::default(),
            fail_merge: Mutex::default(),
            fail_status: Mutex::default(),
            status_gate: Gate::default(),
            agent_review_gate: Gate::default(),
            merge_gate: Gate::default(),
            drop_reply: Default::default(),
            drop_merge_reply: Default::default(),
        }
    }

    #[allow(dead_code)]
    pub fn with_id(mut self, id: &str) -> Self {
        self.id = ForgeId::try_from(id.to_owned()).unwrap();
        self
    }

    /// Injects a one-shot failure on the next `open_pull` for `full_name`.
    #[allow(dead_code)]
    pub fn fail_next_open_pull(&self, full_name: &str, msg: &str) {
        self.fail_open
            .lock()
            .unwrap()
            .insert(full_name.to_owned(), msg.to_owned());
    }

    /// Injects a one-shot failure on the next `merge_pull` for `full_name`.
    #[allow(dead_code)]
    pub fn fail_next_merge_pull(&self, full_name: &str, msg: &str) {
        self.fail_merge
            .lock()
            .unwrap()
            .insert(full_name.to_owned(), msg.to_owned());
    }

    /// Injects a one-shot failure on the next `pull_status` for
    /// `full_name`.
    #[allow(dead_code)]
    pub fn fail_next_pull_status(&self, full_name: &str, msg: &str) {
        self.fail_status
            .lock()
            .unwrap()
            .insert(full_name.to_owned(), msg.to_owned());
    }

    fn with_pull_mut(
        &self,
        full_name: &str,
        number: u64,
        update: impl FnOnce(&mut StoredPull),
    ) {
        if let Some(stored) = self
            .pulls
            .lock()
            .unwrap()
            .iter_mut()
            .find(|s| s.pull.repo == full_name && s.number == number)
        {
            update(stored);
        }
    }

    fn find_pull_cloned(
        &self,
        full_name: &str,
        number: u64,
    ) -> anyhow::Result<StoredPull> {
        self.pulls
            .lock()
            .unwrap()
            .iter()
            .find(|s| s.pull.repo == full_name && s.number == number)
            .cloned()
            .ok_or_else(|| anyhow::anyhow!("No pull #{number} in {full_name}"))
    }

    /// Mutates a stored PR's `PullState` (e.g. Draft -> Open, Open -> Closed,
    /// Closed -> Open, Open -> Merged) to simulate external GitHub events.
    #[allow(dead_code)]
    pub fn set_pull_state(
        &self,
        full_name: &str,
        number: u64,
        state: PullState,
    ) {
        self.with_pull_mut(full_name, number, |stored| {
            stored.state = state;
            stored.pull.draft = state == PullState::Draft;
        });
    }

    /// Mutates a stored PR's `Checks` state.
    #[allow(dead_code)]
    pub fn set_pull_checks(
        &self,
        full_name: &str,
        number: u64,
        checks: Checks,
    ) {
        self.with_pull_mut(full_name, number, |stored| {
            stored.checks = checks;
        });
    }

    /// Mutates a stored PR's `ReviewDecision`.
    #[allow(dead_code)]
    pub fn set_pull_review(
        &self,
        full_name: &str,
        number: u64,
        review: ReviewDecision,
    ) {
        self.with_pull_mut(full_name, number, |stored| {
            stored.review = review;
        });
    }

    /// Installs a one-shot barrier on the next `pull_status` call: it reads
    /// the current status, notifies `entered`, and waits on `release` before
    /// returning the stale status (issue #50).
    #[allow(dead_code)]
    pub fn hold_next_pull_status(&self) -> Pause {
        self.status_gate.hold()
    }

    /// A background watcher must not release a merge preflight.
    pub fn hold_agent_review(&self) -> Pause {
        self.agent_review_gate.hold()
    }

    pub fn lose_next_open_reply(&self) {
        self.drop_reply
            .store(true, std::sync::atomic::Ordering::SeqCst);
    }

    pub fn lose_next_merge_and_status(&self) {
        self.drop_merge_reply
            .store(true, std::sync::atomic::Ordering::SeqCst);
    }

    pub fn hold_next_merge(&self) -> Pause {
        self.merge_gate.hold()
    }

    /// Returns `(repo, number, state)` for all stored pulls.
    #[allow(dead_code)]
    pub fn pull_records(&self) -> Vec<(String, u64, PullState)> {
        self.pulls
            .lock()
            .unwrap()
            .iter()
            .map(|s| (s.pull.repo.clone(), s.number, s.state))
            .collect()
    }

    /// Signed in as `user`.
    pub fn signed_in(self, user: &str) -> Self {
        self.sign_in(user);
        self
    }

    /// Whether the sign-in can push.
    #[allow(dead_code)]
    pub fn pushing(mut self, push: bool) -> Self {
        self.push = push;
        self
    }

    /// Signs in as `user`, from now on.
    pub fn sign_in(&self, user: &str) {
        *self.user.lock().unwrap() = Some(user.to_owned());
    }

    /// The pull requests it opened (with any updated bodies).
    pub fn pulls(&self) -> Vec<OpenPull> {
        self.pulls
            .lock()
            .unwrap()
            .iter()
            .map(|s| s.pull.clone())
            .collect()
    }

    /// What it was asked of GitHub's API: `open_pull owner/name`,
    /// `checks owner/name head`, …
    pub fn asked(&self) -> Vec<String> {
        self.asked.lock().unwrap().clone()
    }

    fn ask(&self, what: String) {
        self.asked.lock().unwrap().push(what);
    }

    fn user(&self) -> Option<String> {
        self.user.lock().unwrap().clone()
    }

    fn token(&self) -> anyhow::Result<String> {
        self.user()
            .map(|_| TOKEN.to_owned())
            .ok_or_else(|| anyhow::anyhow!("Sign in to GitHub first"))
    }

    fn bare_path(&self, full_name: &str) -> Option<PathBuf> {
        let dir = self.web.strip_prefix("file://")?;
        let path = PathBuf::from(dir).join(format!("{full_name}.git"));
        path.exists().then_some(path)
    }

    fn head_sha_on_disk(&self, full_name: &str, branch: &str) -> String {
        let Some(bare) = self.bare_path(full_name) else {
            return String::new();
        };
        let out =
            git::output(&bare, &["rev-parse", &format!("refs/heads/{branch}")]);
        if out.status.success() {
            String::from_utf8_lossy(&out.stdout).trim().to_owned()
        } else {
            String::new()
        }
    }
}

/// `owner/name` of a GitHub URL, SSH or HTTPS, with or without `.git`.
fn github_repository(url: &str) -> Option<String> {
    let path = url
        .strip_prefix("git@github.com:")
        .or_else(|| url.strip_prefix("ssh://git@github.com/"))
        .or_else(|| url.strip_prefix("https://github.com/"))?;
    let path = path.trim_end_matches('/');
    let path = path.strip_suffix(".git").unwrap_or(path);
    let (owner, name) = path.split_once('/')?;
    (!owner.is_empty() && !name.is_empty() && !name.contains('/'))
        .then(|| format!("{owner}/{name}"))
}

impl Forge for FakeForge {
    fn name(&self) -> &str {
        "GitHub"
    }

    fn id(&self) -> &ForgeId {
        &self.id
    }

    fn permits_agent_requests(&self) -> bool {
        self.id.is_github()
    }

    fn clone_url(&self, full_name: &RepositoryName) -> String {
        format!("{}/{full_name}.git", self.web)
    }

    fn repository_of(&self, url: &str) -> Option<RepositoryName> {
        let own = url
            .strip_prefix(&format!("{}/", self.web))
            .and_then(|path| path.strip_suffix(".git"))
            .map(str::to_owned);
        own.or_else(|| github_repository(url))?.try_into().ok()
    }

    fn signed_in(&self) -> HostFuture<'_, Option<String>> {
        Box::pin(async move { self.user() })
    }

    fn remote<'a>(
        &'a self,
        full_name: &'a RepositoryName,
    ) -> HostFuture<'a, anyhow::Result<Remote>> {
        Box::pin(async move {
            Ok(Remote {
                url: self.clone_url(full_name),
                token: Some(self.token()?),
            })
        })
    }

    fn can_push<'a>(
        &'a self,
        full_name: &'a RepositoryName,
    ) -> HostFuture<'a, anyhow::Result<bool>> {
        Box::pin(async move {
            self.ask(format!("can_push {full_name}"));
            Ok(self.user().is_some() && self.push)
        })
    }

    fn repos(&self) -> HostFuture<'_, anyhow::Result<Vec<ForgeRepo>>> {
        Box::pin(async move {
            self.token()?;
            Ok(Vec::new())
        })
    }

    fn find_pull<'a>(
        &'a self,
        pull: &'a OpenPull,
    ) -> HostFuture<'a, anyhow::Result<Option<Opened>>> {
        Box::pin(async move {
            self.token()?;
            self.ask(format!("find_pull {}", pull.repo));
            let head = self.head_sha_on_disk(&pull.repo, &pull.head);
            anyhow::ensure!(head == pull.expected_head, "Branch moved");
            let pulls = self.pulls.lock().unwrap();
            let found = pulls.iter().find(|entry| {
                entry.pull.repo == pull.repo
                    && entry.pull.head == pull.head
                    && entry.pull.base == pull.base
            });
            found
                .map(|entry| {
                    Ok(Opened {
                        number: entry.number.try_into()?,
                        url: format!(
                            "https://github.com/{}/pull/{}",
                            pull.repo, entry.number
                        ),
                    })
                })
                .transpose()
        })
    }
    fn open_pull(
        &self,
        pull: OpenPull,
    ) -> HostFuture<'_, anyhow::Result<Opened>> {
        Box::pin(async move {
            self.token()?;
            self.ask(format!("open_pull {}", pull.repo));
            if let Some(msg) = self.fail_open.lock().unwrap().remove(&pull.repo)
            {
                anyhow::bail!("{msg}");
            }
            let mut pulls = self.pulls.lock().unwrap();
            let number = 6 + pulls.len() as u64 + 1;
            let state = if pull.draft {
                PullState::Draft
            } else {
                PullState::Open
            };
            let review = if pull.reviewers.is_empty() {
                ReviewDecision::None
            } else {
                ReviewDecision::Pending
            };
            pulls.push(StoredPull {
                number,
                pull: pull.clone(),
                state,
                review,
                checks: Checks::Passed,
                mergeable: Some(true),
            });
            if self
                .drop_reply
                .swap(false, std::sync::atomic::Ordering::SeqCst)
            {
                anyhow::bail!("lost creation reply");
            }
            Ok(Opened {
                number: number.try_into()?,
                url: format!("https://github.com/{}/pull/{number}", pull.repo),
            })
        })
    }

    fn pull_status<'a>(
        &'a self,
        full_name: &'a str,
        number: u64,
        expected: Option<heiko_ui_plugin::forge::ExpectedPull<'a>>,
    ) -> HostFuture<'a, anyhow::Result<PullStatus>> {
        Box::pin(async move {
            self.token()?;
            self.ask(format!("pull_status {full_name} #{number}"));
            if let Some(msg) =
                self.fail_status.lock().unwrap().remove(full_name)
            {
                anyhow::bail!("{msg}");
            }
            let entry = self.find_pull_cloned(full_name, number)?;
            let head_sha = self.head_sha_on_disk(full_name, &entry.pull.head);
            if let Some(target) = expected {
                anyhow::ensure!(
                    target.branch == entry.pull.head
                        && target.base == entry.pull.base
                        && target.sha == head_sha,
                    "Pull request has been retargeted"
                );
            }
            let status = PullStatus {
                state: entry.state,
                head_sha,
                mergeable: entry.mergeable,
                review: entry.review,
                checks: entry.checks,
            };
            if expected.is_some() {
                self.agent_review_gate.wait().await;
            }
            self.status_gate.wait().await;
            Ok(status)
        })
    }

    fn merge_pull<'a>(
        &'a self,
        full_name: &'a str,
        number: u64,
        expected_head_sha: &'a str,
        method: MergeMethod,
    ) -> HostFuture<'a, anyhow::Result<String>> {
        Box::pin(async move {
            self.token()?;
            self.ask(format!(
                "merge_pull {full_name} #{number} {}",
                method.as_str()
            ));
            self.merge_gate.wait().await;
            if let Some(msg) = self.fail_merge.lock().unwrap().remove(full_name)
            {
                anyhow::bail!("{msg}");
            }
            let entry = self.find_pull_cloned(full_name, number)?;
            if entry.state == PullState::Draft {
                anyhow::bail!("Pull request #{number} in {full_name} is draft");
            }
            let disk_sha = self.head_sha_on_disk(full_name, &entry.pull.head);
            if !expected_head_sha.is_empty()
                && !disk_sha.is_empty()
                && disk_sha != expected_head_sha
            {
                anyhow::bail!(
                    "Head branch was modified (expected {expected_head_sha}, \
                     found {disk_sha})"
                );
            }
            let target_sha = if disk_sha.is_empty() {
                expected_head_sha.to_owned()
            } else {
                disk_sha
            };
            if let Some(bare) = self.bare_path(full_name)
                && !target_sha.is_empty()
            {
                git::git(
                    &bare,
                    &[
                        "update-ref",
                        &format!("refs/heads/{}", entry.pull.base),
                        &target_sha,
                    ],
                );
            }
            self.with_pull_mut(full_name, number, |stored| {
                stored.state = PullState::Merged;
            });
            if self
                .drop_merge_reply
                .swap(false, std::sync::atomic::Ordering::SeqCst)
            {
                self.fail_next_pull_status(
                    full_name,
                    "offline during confirmation",
                );
                anyhow::bail!("lost merge reply");
            }
            Ok(target_sha)
        })
    }

    fn fetch_issue<'a>(
        &'a self,
        full_name: &'a str,
        number: u64,
    ) -> HostFuture<'a, anyhow::Result<ForgeIssue>> {
        Box::pin(async move {
            self.token()?;
            Ok(ForgeIssue {
                number,
                title: format!("Issue #{number} in {full_name}"),
                body: String::new(),
                state: "open".into(),
                url: format!("https://github.com/{full_name}/issues/{number}"),
            })
        })
    }
}

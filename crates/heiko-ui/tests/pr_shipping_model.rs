//! Stateful model for multi-repository pull request shipping, live
//! iteration, restart restoration, stale-SHA merge refusal, and merge
//! finalization (ADR 0023, ADR 0077).
//!
//! A project mounts 2 GitHub-backed repositories (`cfcosta/api`,
//! `cfcosta/web`) and 1 local-only repository (`notes`) over real bare
//! Git remotes, a real SQLite store, and [`FakeForge`].
//!
//! Laws:
//! - Untouched repositories never receive pushed branches, PRs, or
//!   `ship/*` bookmarks.
//! - Local `main` (`trunk()`) NEVER moves during edits, follow-ups,
//!   stacked fork folds, PR shipping, restarts, or failed merges — it
//!   only advances via `fetch` from `origin/main` after a PR merges.
//! - A shipped run with live PRs keeps `ending == None` across restarts
//!   (`heiko-shipped` restored from SQLite) and accepts follow-up turns
//!   and folded forks onto its open PR branches.
//! - A stale head SHA on the remote causes `merge_pull_requests` to
//!   refuse without marking the run `Ending::Merged` or moving `main`.
//! - Once all PRs in the set merge, `ending == Some(Ending::Merged { prs })`,
//!   `open_prs == 0`, and local `main` in merged repos matches `origin/main`.

#![allow(
    clippy::disallowed_methods,
    reason = "a test is a synchronous entry point (ADR 0028)"
)]

use std::{
    collections::BTreeSet,
    path::{Path, PathBuf},
    sync::Arc,
    time::{Duration, Instant},
};

use hegel::{HealthCheck, TestCase, generators as gs};
use heiko_agent::{agent::Agent, event::RunEvent, tool::RunId};
use heiko_testing::{
    git::{self, git},
    scripted::ScriptedModel,
};
use heiko_ui::{
    accounts::Credentials,
    host::{Host, HostConfig},
};
use heiko_ui_plugin::forge::{
    Checks as ForgeChecks,
    MergeMethod,
    PullState,
    ReviewDecision,
};
use heiko_ui_state::{
    models::ModelChoice,
    pull_request::{Checks, PrState, Review},
    view::Ending,
    workspace::AddTo,
};
use tokio::sync::mpsc::UnboundedReceiver;

use crate::common::{self, LuauSettings as _, forge::FakeForge};

const WAIT: Duration = Duration::from_secs(30);
const REPO_NAMES: [&str; 3] = ["api", "web", "notes"];

fn open_host(
    llm: ScriptedModel,
    forge: Arc<FakeForge>,
    data: &Path,
) -> (Host, UnboundedReceiver<RunEvent>) {
    let runtime = tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()
        .unwrap();
    let db = data.join("runs.db");
    let store = runtime
        .block_on(heiko_store_sqlite::SqliteStore::open(&db))
        .unwrap();
    let config = HostConfig {
        credentials: Credentials::new(data.join("config")),
        model: Some("gpt-6-luna".into()),
        store: db,
        repos: data.join("repos"),
        settings: data.join("models.json"),
        project_list: data.join("projects.json"),
        home: Some(data.join("home")),
        services: Default::default(),
    };
    let agent = Agent::new(llm).name("coder");
    heiko::install();
    let (host, events) =
        Host::with_agent_no_jobs(runtime, agent, Arc::new(store), config);
    let host = host
        .with_luau_settings(
            heiko_luau_plugins::names::MEMORY,
            serde_json::json!({ "after_each_run": false }),
        )
        .with_forge(forge)
        .with_listed_repos()
        .unwrap();
    (host, events)
}

fn until_end(events: &mut UnboundedReceiver<RunEvent>) {
    let deadline = Instant::now() + WAIT;
    while Instant::now() < deadline {
        match events.try_recv() {
            Ok(RunEvent::RunEnd { .. }) => return,
            Ok(_) => {}
            Err(_) => std::thread::sleep(Duration::from_millis(5)),
        }
    }
    panic!("no RunEnd within {WAIT:?}");
}

fn wait_until_done(host: &Host, run: &RunId) {
    let deadline = Instant::now() + WAIT;
    while host.is_running(run) && Instant::now() < deadline {
        std::thread::sleep(Duration::from_millis(5));
    }
    assert!(!host.is_running(run));
}

fn bare_has(bare: &Path, rev: &str, path: &str) -> bool {
    git::output(bare, &["cat-file", "-e", &format!("{rev}:{path}")])
        .status
        .success()
}

fn make_bare(remote_root: &Path, full: &str, init_file: &str) -> PathBuf {
    let src = remote_root.join(format!("src-{}", full.replace('/', "-")));
    std::fs::create_dir_all(&src).unwrap();
    git(&src, &["init", "--quiet"]);
    std::fs::write(src.join(init_file), "v0\n").unwrap();
    git(&src, &["add", init_file]);
    git(&src, &["commit", "--quiet", "-m", "initial"]);
    let bare = remote_root.join(format!("{full}.git"));
    std::fs::create_dir_all(bare.parent().unwrap()).unwrap();
    git(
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

struct ShippedPr {
    repo_idx: usize,
    branch: String,
}

struct PrShippingMachine {
    _remote_root: tempfile::TempDir,
    data: tempfile::TempDir,
    bares: [PathBuf; 2],
    local_folder: PathBuf,
    forge: Arc<FakeForge>,
    llm: ScriptedModel,
    host: Option<Host>,
    events: UnboundedReceiver<RunEvent>,
    run: RunId,
    main_0: [String; 3],
    touched: [bool; 3],
    shipped: bool,
    merged: bool,
    open_prs: Vec<ShippedPr>,
    local_bookmark: Option<String>,
    expected_files: [BTreeSet<String>; 3],
    seq: usize,
}

impl PrShippingMachine {
    fn new() -> Self {
        let remote_root = tempfile::tempdir().unwrap();
        let api_bare = make_bare(remote_root.path(), "cfcosta/api", "api.txt");
        let web_bare = make_bare(remote_root.path(), "cfcosta/web", "web.txt");
        let local_folder = remote_root.path().join("notes");
        std::fs::create_dir_all(&local_folder).unwrap();
        git(&local_folder, &["init", "--quiet"]);
        std::fs::write(local_folder.join("notes.md"), "init\n").unwrap();
        git(&local_folder, &["add", "notes.md"]);
        git(&local_folder, &["commit", "--quiet", "-m", "initial notes"]);

        let web_url = format!("file://{}", remote_root.path().display());
        let forge = Arc::new(FakeForge::at(web_url).signed_in("cfcosta"));
        let llm = ScriptedModel::new().turn(|t| t.text("ready"));
        let data = tempfile::tempdir().unwrap();
        let (host, mut events) =
            open_host(llm.clone(), forge.clone(), data.path());

        let project = host.block_on(host.create_project("platform")).unwrap();
        host.block_on(host.clone_from_forge_into(
            "cfcosta/api",
            &AddTo::Project(project.clone()),
        ))
        .unwrap();
        host.block_on(host.clone_from_forge_into(
            "cfcosta/web",
            &AddTo::Project(project.clone()),
        ))
        .unwrap();
        host.block_on(host.add_local_into(
            &local_folder,
            AddTo::Project(project.clone()),
            |_| std::ops::ControlFlow::Continue(()),
        ))
        .unwrap();

        let main_0 = [
            common::checkout(&host, "api").blocking().trunk().unwrap(),
            common::checkout(&host, "web").blocking().trunk().unwrap(),
            common::checkout(&host, "notes").blocking().trunk().unwrap(),
        ];

        let run = host
            .block_on(host.start_in_project(
                "start multi-repo work",
                &ModelChoice::default(),
                &project,
                None,
            ))
            .unwrap();
        until_end(&mut events);
        wait_until_done(&host, &run.id);

        Self {
            _remote_root: remote_root,
            data,
            bares: [api_bare, web_bare],
            local_folder,
            forge,
            llm,
            host: Some(host),
            events,
            run: run.id,
            main_0,
            touched: [false; 3],
            shipped: false,
            merged: false,
            open_prs: Vec::new(),
            local_bookmark: None,
            expected_files: Default::default(),
            seq: 0,
        }
    }

    fn host(&self) -> &Host {
        self.host.as_ref().unwrap()
    }

    fn check_invariants(&self) {
        let host = self.host();
        let ending = host.block_on(host.ending_of(&self.run)).unwrap();

        if self.merged {
            assert_eq!(
                ending,
                Some(Ending::Merged {
                    prs: self.open_prs.len()
                }),
                "merged run must record Ending::Merged"
            );
            for i in 0..2 {
                let trunk = common::checkout(host, REPO_NAMES[i])
                    .blocking()
                    .trunk()
                    .unwrap();
                if self.open_prs.iter().any(|p| p.repo_idx == i) {
                    let remote_main =
                        git(&self.bares[i], &["rev-parse", "refs/heads/main"]);
                    assert_eq!(
                        trunk, remote_main,
                        "merged repo {} local main must match origin/main",
                        REPO_NAMES[i]
                    );
                } else {
                    assert_eq!(
                        trunk, self.main_0[i],
                        "untouched repo {} local main must never move",
                        REPO_NAMES[i]
                    );
                }
            }
            assert_eq!(
                common::checkout(host, "notes").blocking().trunk().unwrap(),
                self.main_0[2],
                "local-only notes main must never move"
            );
        } else {
            // Before merge, local `main` in ALL 3 repos MUST stay at `main_0`.
            for (i, name) in REPO_NAMES.iter().enumerate() {
                let trunk =
                    common::checkout(host, name).blocking().trunk().unwrap();
                assert_eq!(
                    trunk, self.main_0[i],
                    "local main in {name} must never move before merge"
                );
            }
            if !self.open_prs.is_empty() {
                assert_eq!(
                    ending, None,
                    "run with live PRs must stay resumable (ending == None)"
                );
            }
        }
    }
}

#[hegel::state_machine]
impl PrShippingMachine {
    /// Commits a new file in one of the 3 repos (`api`, `web`, or `notes`).
    /// If PRs are already open on that GitHub repo, pushes the follow-up
    /// commit onto the open PR branch.
    #[rule(weight = 5)]
    fn edit_and_commit(&mut self, tc: TestCase) {
        if self.merged || (self.shipped && self.open_prs.is_empty()) {
            return;
        }
        let repo_idx = tc.draw(gs::integers::<usize>().max_value(2));
        let repo_name = REPO_NAMES[repo_idx];
        self.seq += 1;
        let file = format!("f{}.txt", self.seq);
        let path = format!("@{repo_name}/{file}");
        let msg = format!("feat({repo_name}): add {file}");
        let _ = self
            .llm
            .clone()
            .turn(move |t| {
                t.tool_call(
                    "write",
                    serde_json::json!({ "path": path, "content": "ok\n" }),
                )
            })
            .turn(move |t| {
                t.tool_call(
                    "codemode",
                    crate::common::script_call(
                        "vcs_commit",
                        &serde_json::json!({
                            "repository": repo_name,
                            "message": msg,
                        }),
                    ),
                )
            })
            .turn(|t| t.text("committed"));

        let run = self.run.clone();
        self.host()
            .block_on(self.host().resume(
                &run,
                "make an edit",
                &ModelChoice::default(),
            ))
            .unwrap();
        until_end(&mut self.events);
        wait_until_done(self.host(), &run);

        self.touched[repo_idx] = true;
        self.expected_files[repo_idx].insert(file.clone());

        if self.shipped
            && let Some(open) =
                self.open_prs.iter().find(|p| p.repo_idx == repo_idx)
        {
            assert!(
                self.host()
                    .block_on(self.host().push_later_commits(&run))
                    .unwrap(),
                "follow-up commit on open PR repo must push"
            );
            let head = git(
                &self.bares[repo_idx],
                &["rev-parse", &format!("refs/heads/{}", open.branch)],
            );
            assert!(
                bare_has(&self.bares[repo_idx], &head, &file),
                "follow-up file {file} missing on remote PR branch"
            );
        }
        self.check_invariants();
    }

    /// Forks the run, commits a file in one repo, and folds the fork back
    /// into the root run via `land_all_atomic`.
    #[rule(weight = 3)]
    fn fork_and_fold(&mut self, tc: TestCase) {
        if self.merged
            || !self.touched.iter().any(|&t| t)
            || (self.shipped && self.open_prs.is_empty())
        {
            return;
        }
        let repo_idx = tc.draw(gs::integers::<usize>().max_value(2));
        let repo_name = REPO_NAMES[repo_idx];
        self.seq += 1;
        let file = format!("fork_{}.txt", self.seq);
        let path = format!("@{repo_name}/{file}");
        let msg = format!("feat({repo_name}): fork {file}");
        let _ = self
            .llm
            .clone()
            .turn(move |t| {
                t.tool_call(
                    "write",
                    serde_json::json!({ "path": path, "content": "fork\n" }),
                )
            })
            .turn(move |t| {
                t.tool_call(
                    "codemode",
                    crate::common::script_call(
                        "vcs_commit",
                        &serde_json::json!({
                            "repository": repo_name,
                            "message": msg,
                        }),
                    ),
                )
            })
            .turn(|t| t.text("fork committed"));

        let run = self.run.clone();
        let fork = self
            .host()
            .block_on(self.host().fork(
                &run,
                None,
                "fork work",
                &ModelChoice::default(),
            ))
            .unwrap();
        until_end(&mut self.events);
        wait_until_done(self.host(), &fork.id);

        self.host()
            .block_on(self.host().land_all_atomic(&fork.id, &[]))
            .unwrap();
        assert!(matches!(
            self.host().block_on(self.host().ending_of(&fork.id)).unwrap(),
            Some(Ending::Landed { ref on, .. }) if on == &run
        ));

        self.touched[repo_idx] = true;
        self.expected_files[repo_idx].insert(file.clone());

        if self.shipped
            && let Some(open) =
                self.open_prs.iter().find(|p| p.repo_idx == repo_idx)
        {
            let head = git(
                &self.bares[repo_idx],
                &["rev-parse", &format!("refs/heads/{}", open.branch)],
            );
            assert!(
                bare_has(&self.bares[repo_idx], &head, &file),
                "folded fork file {file} missing on remote PR branch"
            );
        }
        self.check_invariants();
    }

    /// Prepares and ships the multi-repo PR set + local bookmarks,
    /// optionally injecting a fault on the second repo's `open_pull` to
    /// verify resumable shipping (#1).
    #[rule(weight = 4)]
    fn ship_set(&mut self, tc: TestCase) {
        if self.shipped || !self.touched.iter().any(|&t| t) {
            return;
        }
        let inject_open_fault = tc.draw(gs::booleans());
        let run = self.run.clone();
        let draft = self
            .host()
            .block_on(self.host().prepare_pull_request(&run))
            .unwrap();

        let expected_gh_count =
            usize::from(self.touched[0]) + usize::from(self.touched[1]);
        assert_eq!(
            draft.total_prs(),
            expected_gh_count,
            "draft must include ONLY touched GitHub repos"
        );
        assert_eq!(
            draft.local_bookmarks.len(),
            usize::from(self.touched[2]),
            "draft must include local bookmark iff notes was touched"
        );

        let shipped = if inject_open_fault && expected_gh_count >= 1 {
            let fault_repo = if self.touched[1] {
                "cfcosta/web"
            } else {
                "cfcosta/api"
            };
            self.forge
                .fail_next_open_pull(fault_repo, "injected transient 502");
            let first_try =
                self.host().block_on(self.host().ship_pull_requests(
                    &run,
                    &draft,
                    &draft.title,
                    &draft.body,
                    false,
                    true,
                    &[],
                    &[],
                ));
            assert!(first_try.is_err(), "injected open_pull fault must fail");
            // Retry resumes without duplicating already-opened PRs or
            // re-pushing already-pushed branches.
            let (shipped, _) = self
                .host()
                .block_on(self.host().ship_pull_requests(
                    &run,
                    &draft,
                    &draft.title,
                    &draft.body,
                    false,
                    true,
                    &[],
                    &[],
                ))
                .unwrap();
            assert_eq!(
                self.forge.pulls().len(),
                expected_gh_count,
                "resumed ship must not create duplicate PRs"
            );
            shipped
        } else {
            let (shipped, _) = self
                .host()
                .block_on(self.host().ship_pull_requests(
                    &run,
                    &draft,
                    &draft.title,
                    &draft.body,
                    false,
                    true,
                    &[],
                    &[],
                ))
                .unwrap();
            shipped
        };
        self.shipped = true;

        for (repo, _, head, _, _, _) in shipped.all_states() {
            let repo_idx = if repo == "cfcosta/api" { 0 } else { 1 };
            assert!(
                self.touched[repo_idx],
                "untouched repo {repo} must never get a PR"
            );
            self.open_prs.push(ShippedPr {
                repo_idx,
                branch: head.to_owned(),
            });
            let tip = git(
                &self.bares[repo_idx],
                &["rev-parse", &format!("refs/heads/{head}")],
            );
            for f in &self.expected_files[repo_idx] {
                assert!(
                    bare_has(&self.bares[repo_idx], &tip, f),
                    "shipped PR in {repo} missing committed file {f}"
                );
            }
        }

        if let Some(local) = draft.local_bookmarks.first() {
            assert!(local.bookmark.starts_with("ship/"));
            let ref_name = format!("refs/heads/{}", local.bookmark);
            let sha = git(&self.local_folder, &["rev-parse", &ref_name]);
            assert!(!sha.is_empty());
            self.local_bookmark = Some(local.bookmark.clone());
        }

        // Catalog open_prs matches touched GitHub repos.
        let catalog = self.host().block_on(self.host().catalog());
        for i in 0..2 {
            let expected = u32::from(self.touched[i]);
            assert_eq!(
                catalog.repo(REPO_NAMES[i]).unwrap().open_prs,
                expected,
                "catalog open_prs mismatch for {}",
                REPO_NAMES[i]
            );
        }
        self.check_invariants();
    }

    /// Simulates a full host restart from the persisted SQLite store and
    /// verifies `restore_shipped_pull_requests` restores the live PR set.
    #[rule(weight = 3)]
    fn restart_host(&mut self, _tc: TestCase) {
        if !self.shipped || self.merged || self.open_prs.is_empty() {
            return;
        }
        self.host.take();
        let (reopened, events) =
            open_host(self.llm.clone(), self.forge.clone(), self.data.path());
        let restored =
            reopened.block_on(reopened.restore_shipped_pull_requests());
        assert!(
            restored.iter().any(|(id, _)| id == &self.run),
            "restarted host must restore live heiko-shipped PR set"
        );
        self.host = Some(reopened);
        self.events = events;
        self.check_invariants();
    }

    /// Mutates a bare remote PR branch externally to create a stale head SHA,
    /// asserts `merge_pull_requests` refuses without marking the run Merged,
    /// then refreshes PR status to resync the head SHA.
    #[rule(weight = 2)]
    fn stale_sha_merge_refusal(&mut self, _tc: TestCase) {
        if !self.shipped || self.merged || self.open_prs.is_empty() {
            return;
        }
        let target = &self.open_prs[0];
        let bare = &self.bares[target.repo_idx];
        // Advance the bare PR branch with an external commit (different SHA).
        let scratch = tempfile::tempdir().unwrap();
        git(
            scratch.path(),
            &[
                "clone",
                "--quiet",
                "-b",
                &target.branch,
                bare.to_str().unwrap(),
                "work",
            ],
        );
        let work = scratch.path().join("work");
        self.seq += 1;
        let ext_file = format!("external_{}.txt", self.seq);
        std::fs::write(work.join(&ext_file), "ext\n").unwrap();
        git(&work, &["add", &ext_file]);
        git(
            &work,
            &["commit", "--quiet", "-m", "external review commit"],
        );
        git(&work, &["push", "--quiet", "origin", &target.branch]);

        let run = self.run.clone();
        let res = self.host().block_on(
            self.host().merge_pull_requests(&run, MergeMethod::Squash),
        );
        assert!(
            res.is_err(),
            "merge_pull_requests must refuse when remote head SHA changed"
        );
        assert_eq!(
            self.host().block_on(self.host().ending_of(&run)).unwrap(),
            None,
            "failed stale-SHA merge must not mark run Merged"
        );

        // Refreshing picks up the new head SHA so a future merge can proceed.
        let _ = self
            .host()
            .block_on(self.host().refresh_pull_requests(&run))
            .unwrap();
        self.check_invariants();
    }

    /// Merges the open PR set (optionally injecting a failure on the second
    /// PR to verify partial merge persistence & resume — #28) and verifies
    /// clean finalization.
    #[rule(weight = 3)]
    fn merge_set(&mut self, tc: TestCase) {
        if !self.shipped || self.merged || self.open_prs.is_empty() {
            return;
        }
        let run = self.run.clone();
        // If a repo was edited after shipping without a PR, skip merge_set
        // in the random model (issue #4 intentionally refuses merging with
        // unshipped work in untouched repos).
        for idx in 0..2 {
            if self.touched[idx]
                && !self.open_prs.iter().any(|p| p.repo_idx == idx)
            {
                return;
            }
        }
        if self.touched[2] && self.local_bookmark.is_none() {
            return;
        }
        if self.open_prs.len() >= 2 && tc.draw(gs::booleans()) {
            let second_repo = if self.open_prs[1].repo_idx == 0 {
                "cfcosta/api"
            } else {
                "cfcosta/web"
            };
            self.forge
                .fail_next_merge_pull(second_repo, "injected merge failure");
            let partial = self.host().block_on(
                self.host().merge_pull_requests(&run, MergeMethod::Squash),
            );
            assert!(partial.is_err(), "injected second-PR merge must fail");
            assert_eq!(
                self.host().block_on(self.host().ending_of(&run)).unwrap(),
                None,
                "partial merge must not finalize run"
            );
        }
        let count = self
            .host()
            .block_on(
                self.host().merge_pull_requests(&run, MergeMethod::Squash),
            )
            .unwrap();
        assert_eq!(count, self.open_prs.len());
        self.merged = true;
        let catalog = self.host().block_on(self.host().catalog());
        for name in &REPO_NAMES[..2] {
            assert_eq!(catalog.repo(name).unwrap().open_prs, 0);
        }
        self.check_invariants();
    }
}

#[hegel::test(test_cases = 5, suppress_health_check = [HealthCheck::TooSlow])]
fn multi_repo_pr_shipping_lifecycle_model(tc: TestCase) {
    hegel::stateful::machine(PrShippingMachine::new())
        .steps(8)
        .run(tc);
}

/// Pinned from `multi_repo_pr_shipping_lifecycle_model`: when an external
/// commit is pushed to an open PR branch and `refresh_pull_requests` picks
/// up its new head SHA, a subsequent `push_later_commits` fetches the
/// remote PR branch before replaying instead of failing with a missing
/// commit error.
#[test]
fn follow_up_push_after_external_pr_commit_and_refresh_fetches_before_replaying()
 {
    let mut m = PrShippingMachine::new();

    // 1. Commit in `api` and ship its PR.
    m.seq += 1;
    let _ = m
        .llm
        .clone()
        .turn(|t| {
            t.tool_call(
                "write",
                serde_json::json!({ "path": "@api/first.txt", "content": "v1\n" }),
            )
        })
        .turn(|t| {
            t.tool_call(
                "codemode",
                crate::common::script_call(
                    "vcs_commit",
                    &serde_json::json!({
                        "repository": "api",
                        "message": "feat(api): first",
                    }),
                ),
            )
        })
        .turn(|t| t.text("committed"));
    let run = m.run.clone();
    m.host()
        .block_on(m.host().resume(&run, "first", &ModelChoice::default()))
        .unwrap();
    until_end(&mut m.events);
    wait_until_done(m.host(), &run);
    m.touched[0] = true;
    m.expected_files[0].insert("first.txt".into());

    let draft = m
        .host()
        .block_on(m.host().prepare_pull_request(&run))
        .unwrap();
    let (shipped, _) = m
        .host()
        .block_on(m.host().ship_pull_requests(
            &run,
            &draft,
            &draft.title,
            &draft.body,
            false,
            true,
            &[],
            &[],
        ))
        .unwrap();
    m.shipped = true;
    let branch = shipped.head.clone();
    m.open_prs.push(ShippedPr {
        repo_idx: 0,
        branch: branch.clone(),
    });

    // 2. Push an external commit to the remote PR branch and refresh status.
    let scratch = tempfile::tempdir().unwrap();
    git(
        scratch.path(),
        &[
            "clone",
            "--quiet",
            "-b",
            &branch,
            m.bares[0].to_str().unwrap(),
            "work",
        ],
    );
    let work = scratch.path().join("work");
    std::fs::write(work.join("review_suggestion.txt"), "ok\n").unwrap();
    git(&work, &["add", "review_suggestion.txt"]);
    git(&work, &["commit", "--quiet", "-m", "apply suggestion"]);
    git(&work, &["push", "--quiet", "origin", &branch]);

    let _ = m
        .host()
        .block_on(m.host().refresh_pull_requests(&run))
        .unwrap();

    // 3. Follow-up turn commits in `api` and pushes on top of the remote SHA.
    let _ = m
        .llm
        .clone()
        .turn(|t| {
            t.tool_call(
                "write",
                serde_json::json!({ "path": "@api/second.txt", "content": "v2\n" }),
            )
        })
        .turn(|t| {
            t.tool_call(
                "codemode",
                crate::common::script_call(
                    "vcs_commit",
                    &serde_json::json!({
                        "repository": "api",
                        "message": "feat(api): second",
                    }),
                ),
            )
        })
        .turn(|t| t.text("committed second"));
    m.host()
        .block_on(m.host().resume(&run, "second", &ModelChoice::default()))
        .unwrap();
    until_end(&mut m.events);
    wait_until_done(m.host(), &run);

    assert!(
        m.host()
            .block_on(m.host().push_later_commits(&run))
            .unwrap()
    );
    let head =
        git(&m.bares[0], &["rev-parse", &format!("refs/heads/{branch}")]);
    assert!(bare_has(&m.bares[0], &head, "review_suggestion.txt"));
    assert!(bare_has(&m.bares[0], &head, "second.txt"));
    m.check_invariants();
}

fn commit_file(
    m: &mut PrShippingMachine,
    repo_idx: usize,
    file: &str,
    content: &str,
) {
    let repo_name = REPO_NAMES[repo_idx];
    let path = format!("@{repo_name}/{file}");
    let msg = format!("feat({repo_name}): add {file}");
    let body = content.to_owned();
    let _ = m
        .llm
        .clone()
        .turn(move |t| {
            t.tool_call(
                "write",
                serde_json::json!({ "path": path, "content": body }),
            )
        })
        .turn(move |t| {
            t.tool_call(
                "codemode",
                crate::common::script_call(
                    "vcs_commit",
                    &serde_json::json!({
                        "repository": repo_name,
                        "message": msg,
                    }),
                ),
            )
        })
        .turn(|t| t.text("committed"));
    let run = m.run.clone();
    m.host()
        .block_on(m.host().resume(&run, "commit", &ModelChoice::default()))
        .unwrap();
    until_end(&mut m.events);
    wait_until_done(m.host(), &run);
    m.touched[repo_idx] = true;
    m.expected_files[repo_idx].insert(file.to_owned());
}

fn push_external_commit(
    bare: &Path,
    branch: &str,
    file: &str,
    content: &str,
) -> String {
    let scratch = tempfile::tempdir().unwrap();
    git(
        scratch.path(),
        &[
            "clone",
            "--quiet",
            "-b",
            branch,
            bare.to_str().unwrap(),
            "work",
        ],
    );
    let work = scratch.path().join("work");
    std::fs::write(work.join(file), content).unwrap();
    git(&work, &["add", file]);
    git(&work, &["commit", "--quiet", "-m", "external commit"]);
    git(&work, &["push", "--quiet", "origin", branch]);
    git(bare, &["rev-parse", &format!("refs/heads/{branch}")])
}

/// Issue #1: PR creation persists progress after each push and each PR open so
/// failures mid-batch resume cleanly (even across a host restart) without
/// duplicate PRs or lease rejections on already-pushed branches.
#[test]
fn issue_01_resumable_pr_creation_after_push_and_sibling_open_and_restart() {
    let mut m = PrShippingMachine::new();
    commit_file(&mut m, 0, "a.txt", "a\n");
    commit_file(&mut m, 1, "b.txt", "b\n");
    let run = m.run.clone();

    let draft = m
        .host()
        .block_on(m.host().prepare_pull_request(&run))
        .unwrap();
    assert_eq!(draft.total_prs(), 2);

    // 1. Fail `open_pull` on repo A AFTER its branch push succeeded.
    m.forge
        .fail_next_open_pull("cfcosta/api", "transient 502 on api");
    let err1 = m.host().block_on(m.host().ship_pull_requests(
        &run,
        &draft,
        &draft.title,
        &draft.body,
        false,
        true,
        &[],
        &[],
    ));
    assert!(err1.is_err());
    assert!(m.forge.pulls().is_empty());

    // 2. Restart host! Partial progress (api=Pushed, web=Pending) must restore.
    m.host.take();
    let (reopened, events) =
        open_host(m.llm.clone(), m.forge.clone(), m.data.path());
    let restored = reopened.block_on(reopened.restore_shipped_pull_requests());
    assert!(restored.iter().any(|(id, _)| id == &run));
    m.host = Some(reopened);
    m.events = events;

    // 3. Fail `open_pull` on repo B AFTER repo A opened and repo B pushed.
    m.forge
        .fail_next_open_pull("cfcosta/web", "transient 502 on web");
    let err2 = m.host().block_on(m.host().ship_pull_requests(
        &run,
        &draft,
        &draft.title,
        &draft.body,
        false,
        true,
        &[],
        &[],
    ));
    assert!(err2.is_err());
    assert_eq!(m.forge.pulls().len(), 1);
    assert_eq!(m.forge.pulls()[0].repo, "cfcosta/api");

    // 4. Restart host again and finish shipping: must open ONLY web, zero duplicates.
    m.host.take();
    let (reopened, events) =
        open_host(m.llm.clone(), m.forge.clone(), m.data.path());
    let _ = reopened.block_on(reopened.restore_shipped_pull_requests());
    m.host = Some(reopened);
    m.events = events;

    let (shipped, _) = m
        .host()
        .block_on(m.host().ship_pull_requests(
            &run,
            &draft,
            &draft.title,
            &draft.body,
            false,
            true,
            &[],
            &[],
        ))
        .unwrap();
    assert_eq!(shipped.total_prs(), 2);
    assert_eq!(m.forge.pulls().len(), 2, "must not create duplicate PRs");
}

/// Issue #2: `refresh_pull_requests` persists head-only and draft-only changes
/// to RunTable and SQLite even when checks/review/mergeability are unchanged.
#[test]
fn issue_02_refresh_persists_head_only_and_draft_only_changes_across_restart() {
    let mut m = PrShippingMachine::new();
    commit_file(&mut m, 0, "a.txt", "v1\n");
    let run = m.run.clone();

    let draft = m
        .host()
        .block_on(m.host().prepare_pull_request(&run))
        .unwrap();
    let (shipped, _) = m
        .host()
        .block_on(m.host().ship_pull_requests(
            &run,
            &draft,
            &draft.title,
            &draft.body,
            true, // start as draft
            true,
            &[],
            &[],
        ))
        .unwrap();
    let branch = shipped.head.clone();
    let number = shipped.state.number_and_url().unwrap().0;

    // First refresh settles checks Running -> Passed while still draft.
    let (pr1, _) = m
        .host()
        .block_on(m.host().refresh_pull_requests(&run))
        .unwrap();
    assert!(pr1.unwrap().draft);

    // 1. Draft-only change (Draft -> Open, checks/review/mergeable unchanged).
    m.forge
        .set_pull_state("cfcosta/api", number, PullState::Open);
    let (pr2, _) = m
        .host()
        .block_on(m.host().refresh_pull_requests(&run))
        .unwrap();
    assert!(!pr2.unwrap().draft);

    // 2. Head-only change (external commit on PR branch, checks/review unchanged).
    let _new_sha =
        push_external_commit(&m.bares[0], &branch, "ext.txt", "ext\n");
    let _ = m
        .host()
        .block_on(m.host().refresh_pull_requests(&run))
        .unwrap();

    // 3. Restart host and verify BOTH draft=false AND the new head SHA persisted:
    //    `merge_pull_requests` must succeed against FakeForge's expected-SHA guard!
    m.host.take();
    let (reopened, events) =
        open_host(m.llm.clone(), m.forge.clone(), m.data.path());
    let restored = reopened.block_on(reopened.restore_shipped_pull_requests());
    let restored_pr = restored
        .iter()
        .find(|(id, _)| id == &run)
        .map(|(_, pr)| pr.clone())
        .expect("restored PR");
    assert!(!restored_pr.draft, "draft=false must survive restart");
    m.host = Some(reopened);
    m.events = events;

    let merged = m
        .host()
        .block_on(m.host().merge_pull_requests(&run, MergeMethod::Squash))
        .unwrap();
    assert_eq!(merged, 1);
}

/// Issue #3: When a follow-up push advances repo A and repo B rejects, repo A's
/// new head/cursor is persisted immediately and repo B surfaces `push_error`
/// so each repo is independently retryable.
#[test]
fn issue_03_partial_followup_push_persists_sibling_and_surfaces_failed_repo() {
    let mut m = PrShippingMachine::new();
    commit_file(&mut m, 0, "a1.txt", "a1\n");
    commit_file(&mut m, 1, "b1.txt", "b1\n");
    let run = m.run.clone();

    let draft = m
        .host()
        .block_on(m.host().prepare_pull_request(&run))
        .unwrap();
    let (shipped, _) = m
        .host()
        .block_on(m.host().ship_pull_requests(
            &run,
            &draft,
            &draft.title,
            &draft.body,
            false,
            true,
            &[],
            &[],
        ))
        .unwrap();
    let api_branch = shipped.head.clone();
    let web_branch = shipped.siblings[0].head.clone();

    // Add a follow-up commit in both repos.
    commit_file(&mut m, 0, "a2.txt", "a2\n");
    commit_file(&mut m, 1, "b2.txt", "b2\n");

    // Advance web's remote branch externally so ONLY web's push lease rejects!
    let _ = push_external_commit(&m.bares[1], &web_branch, "ext_b.txt", "x\n");

    let err = m.host().block_on(m.host().push_later_commits(&run));
    assert!(err.is_err(), "web lease rejection must return error");

    // Api's follow-up commit must already be on the remote.
    let api_head = git(
        &m.bares[0],
        &["rev-parse", &format!("refs/heads/{api_branch}")],
    );
    assert!(bare_has(&m.bares[0], &api_head, "a2.txt"));

    // Restart host: restored PR must keep api's updated cursor AND surface web's push_error.
    m.host.take();
    let (reopened, events) =
        open_host(m.llm.clone(), m.forge.clone(), m.data.path());
    let restored = reopened.block_on(reopened.restore_shipped_pull_requests());
    let restored_pr = restored
        .iter()
        .find(|(id, _)| id == &run)
        .map(|(_, pr)| pr.clone())
        .unwrap();
    assert!(restored_pr.push_error.is_none());
    assert!(
        restored_pr.siblings[0].push_error.is_some(),
        "failed sibling must record push_error"
    );
    assert!(
        restored_pr
            .needs_attention()
            .as_deref()
            .is_some_and(|s| s.contains("cfcosta/web")),
        "UI attention must identify failing repo"
    );
    m.host = Some(reopened);
    m.events = events;

    // Refresh picks up web's external SHA; retrying push_later_commits succeeds
    // for web without duplicating api's commit!
    let _ = m
        .host()
        .block_on(m.host().refresh_pull_requests(&run))
        .unwrap();
    assert!(
        m.host()
            .block_on(m.host().push_later_commits(&run))
            .unwrap()
    );
    let web_head = git(
        &m.bares[1],
        &["rev-parse", &format!("refs/heads/{web_branch}")],
    );
    assert!(bare_has(&m.bares[1], &web_head, "b2.txt"));
    assert!(bare_has(&m.bares[1], &web_head, "ext_b.txt"));
}

/// Issue #4: Unshipped local commits refuse `merge_pull_requests` before any
/// forge call, and an externally observed merge skips destructive cleanup so
/// unshipped work survives restart.
#[test]
fn issue_04_unshipped_local_work_blocks_merge_and_preserves_workspace_on_external_merge()
 {
    let mut m = PrShippingMachine::new();
    commit_file(&mut m, 0, "before.txt", "v1\n");
    let run = m.run.clone();

    let draft = m
        .host()
        .block_on(m.host().prepare_pull_request(&run))
        .unwrap();
    let (shipped, _) = m
        .host()
        .block_on(m.host().ship_pull_requests(
            &run,
            &draft,
            &draft.title,
            &draft.body,
            false,
            false, // keep_pushing off
            &[],
            &[],
        ))
        .unwrap();
    let number = shipped.state.number_and_url().unwrap().0;

    // Commit unshipped local work in `api`.
    commit_file(&mut m, 0, "unpublished.txt", "important\n");

    // 1. Explicit merge must refuse BEFORE calling forge.merge_pull.
    let before_asked = m.forge.asked().len();
    let merge_err = m
        .host()
        .block_on(m.host().merge_pull_requests(&run, MergeMethod::Squash));
    assert!(merge_err.is_err(), "unshipped work must block merge");
    assert_eq!(
        m.forge.asked().len(),
        before_asked,
        "must not call forge when unshipped work exists"
    );

    // 2. Externally merge the PR on GitHub, then refresh.
    m.forge
        .set_pull_state("cfcosta/api", number, PullState::Merged);
    let (view, finalized) = m
        .host()
        .block_on(m.host().refresh_pull_requests(&run))
        .unwrap();
    assert!(view.unwrap().all_merged());
    assert_eq!(
        finalized, None,
        "external merge with unshipped work must not finalize run"
    );
    assert_eq!(
        m.host().block_on(m.host().ending_of(&run)).unwrap(),
        None,
        "ending must stay None when unshipped local work remains"
    );
    // Run head must still exist locally!
    let head = common::checkout(m.host(), "api")
        .blocking()
        .head(&heiko_vcs_host::Head::Run(run.clone()))
        .unwrap();
    assert!(
        head.is_some(),
        "local run head must be preserved when unshipped work exists"
    );

    // 3. Restart host and verify the run is still non-finalized and can prepare
    //    a follow-up PR!
    m.host.take();
    let (reopened, events) =
        open_host(m.llm.clone(), m.forge.clone(), m.data.path());
    let _ = reopened.block_on(reopened.restore_shipped_pull_requests());
    assert_eq!(reopened.block_on(reopened.ending_of(&run)).unwrap(), None);
    let follow_up = reopened
        .block_on(reopened.prepare_pull_request(&run))
        .unwrap();
    assert_eq!(follow_up.total_prs(), 1);
    m.host = Some(reopened);
    m.events = events;
}

/// Issue #5: Local shipping allocates unique `ship/<tail>` names (`-2`, ...)
/// and CAS-guards against overwriting another run's or user's bookmark.
#[test]
fn issue_05_local_shipping_allocates_unique_bookmarks_and_cas_guards_overwrite()
{
    let mut m = PrShippingMachine::new();
    let project = m.host().block_on(m.host().project_of_run(&m.run)).unwrap();

    // Run 1 commits in local-only `notes` and ships.
    commit_file(&mut m, 2, "r1.txt", "run1\n");
    let run1 = m.run.clone();
    let draft1 = m
        .host()
        .block_on(m.host().prepare_pull_request(&run1))
        .unwrap();
    assert_eq!(draft1.local_bookmarks.len(), 1);
    let bm1 = draft1.local_bookmarks[0].bookmark.clone();
    let _ = m
        .host()
        .block_on(m.host().ship_pull_requests(
            &run1,
            &draft1,
            &draft1.title,
            &draft1.body,
            false,
            false,
            &[],
            &[],
        ))
        .unwrap();
    let sha1 = git(
        &m.local_folder,
        &["rev-parse", &format!("refs/heads/{bm1}")],
    );

    // Run 2 starts with the SAME prompt (same slug!) and commits in `notes`.
    let _ = m.llm.clone().turn(|t| t.text("ready"));
    let run2 = m
        .host()
        .block_on(m.host().start_in_project(
            "start multi-repo work",
            &ModelChoice::default(),
            &project,
            None,
        ))
        .unwrap();
    until_end(&mut m.events);
    wait_until_done(m.host(), &run2.id);

    let _ = m
        .llm
        .clone()
        .turn(|t| {
            t.tool_call(
                "write",
                serde_json::json!({ "path": "@notes/r2.txt", "content": "run2\n" }),
            )
        })
        .turn(|t| {
            t.tool_call(
                "codemode",
                crate::common::script_call(
                    "vcs_commit",
                    &serde_json::json!({
                        "repository": "notes",
                        "message": "feat(notes): run2",
                    }),
                ),
            )
        })
        .turn(|t| t.text("committed"));
    m.host()
        .block_on(m.host().resume(&run2.id, "work", &ModelChoice::default()))
        .unwrap();
    until_end(&mut m.events);
    wait_until_done(m.host(), &run2.id);

    // Direct CAS guard: trying to overwrite `bm1` with run2's head must fail!
    let notes_repo = common::checkout(m.host(), "notes");
    let run2_head = notes_repo
        .blocking()
        .head(&heiko_vcs_host::Head::Run(run2.id.clone()))
        .unwrap()
        .unwrap();
    assert!(
        notes_repo
            .blocking()
            .set_bookmark(&bm1, &run2_head)
            .is_err(),
        "set_bookmark must refuse overwriting another run's bookmark"
    );

    // `prepare_pull_request` for run2 allocates a unique `-2` bookmark and preserves `bm1`!
    let draft2 = m
        .host()
        .block_on(m.host().prepare_pull_request(&run2.id))
        .unwrap();
    let bm2 = draft2.local_bookmarks[0].bookmark.clone();
    assert_ne!(bm1, bm2);
    assert!(bm2.ends_with("-2"), "expected -2 suffix, got {bm2}");
    let _ = m
        .host()
        .block_on(m.host().ship_pull_requests(
            &run2.id,
            &draft2,
            &draft2.title,
            &draft2.body,
            false,
            false,
            &[],
            &[],
        ))
        .unwrap();
    assert_eq!(
        git(
            &m.local_folder,
            &["rev-parse", &format!("refs/heads/{bm1}")]
        ),
        sha1,
        "first run's bookmark must remain untouched"
    );
    let sha2 = git(
        &m.local_folder,
        &["rev-parse", &format!("refs/heads/{bm2}")],
    );
    assert_ne!(sha1, sha2);
}

/// Issue #6: `prepare_pull_request` and `ship_pull_requests` both propagate
/// upstream fetch failures visibly instead of silently using cached trunk.
#[test]
fn issue_06_preflight_and_ship_fail_visibly_when_upstream_fetch_fails() {
    let mut m = PrShippingMachine::new();
    commit_file(&mut m, 0, "a.txt", "v1\n");
    let run = m.run.clone();

    // Prepare succeeds while remote is reachable.
    let draft = m
        .host()
        .block_on(m.host().prepare_pull_request(&run))
        .unwrap();

    // Make the bare remote unreachable by moving it aside.
    let moved = m.bares[0].with_extension("git.offline");
    std::fs::rename(&m.bares[0], &moved).unwrap();

    // 1. `ship_pull_requests` Phase 1 must fail visibly before pushing.
    let ship_err = m.host().block_on(m.host().ship_pull_requests(
        &run,
        &draft,
        &draft.title,
        &draft.body,
        false,
        true,
        &[],
        &[],
    ));
    assert!(ship_err.is_err(), "ship must fail visibly when fetch fails");
    assert!(
        m.forge.pulls().is_empty(),
        "no PR may open when upstream fetch fails"
    );

    // 2. `prepare_pull_request` must also fail visibly.
    let prep_err = m.host().block_on(m.host().prepare_pull_request(&run));
    assert!(
        prep_err.is_err(),
        "prepare must fail visibly when fetch fails"
    );

    // Restore remote for clean drop.
    std::fs::rename(&moved, &m.bares[0]).unwrap();
}

/// Issue #17: Lifecycle-scoped PR watcher keeps polling after CI goes idle,
/// backs off on transient errors without exiting, observes Closed -> Open
/// reopens, and resumes automatically after restart.
#[test]
fn issue_17_pr_watcher_survives_idle_transient_error_reopen_and_restart() {
    let mut m = PrShippingMachine::new();
    commit_file(&mut m, 0, "a.txt", "v1\n");
    let run = m.run.clone();

    let draft = m
        .host()
        .block_on(m.host().prepare_pull_request(&run))
        .unwrap();
    let (shipped, _) = m
        .host()
        .block_on(m.host().ship_pull_requests(
            &run,
            &draft,
            &draft.title,
            &draft.body,
            false,
            true,
            &[],
            &[],
        ))
        .unwrap();
    let number = shipped.state.number_and_url().unwrap().0;

    // 1. Verify Closed -> Open reopen is observed by `refresh_pull_requests`.
    m.forge
        .set_pull_state("cfcosta/api", number, PullState::Closed);
    let (closed_view, _) = m
        .host()
        .block_on(m.host().refresh_pull_requests(&run))
        .unwrap();
    assert!(matches!(closed_view.unwrap().state, PrState::Closed { .. }));

    m.forge
        .set_pull_state("cfcosta/api", number, PullState::Open);
    let (reopened_view, _) = m
        .host()
        .block_on(m.host().refresh_pull_requests(&run))
        .unwrap();
    assert!(matches!(
        reopened_view.unwrap().state,
        PrState::Opened { .. }
    ));

    // 2. Restart host with fast poll cadence and drive() it: watcher must start
    //    automatically for the restored non-merged PR, survive a transient
    //    pull_status error, and observe an external review approval after CI is
    //    already idle (`Checks::Passed`).
    m.host.take();
    let (reopened, events) =
        open_host(m.llm.clone(), m.forge.clone(), m.data.path());
    let reopened = reopened.with_pr_poll_cadence(
        Duration::from_millis(20),
        Duration::from_millis(30),
    );
    m.forge
        .set_pull_checks("cfcosta/api", number, ForgeChecks::Passed);
    m.forge
        .fail_next_pull_status("cfcosta/api", "transient 503");

    let (host, mut channels) = reopened.drive(events);

    // Wait briefly for the watcher to hit the transient 503 and recover, then
    // set review=Approved externally (with no Heiko push!).
    std::thread::sleep(Duration::from_millis(120));
    m.forge
        .set_pull_review("cfcosta/api", number, ReviewDecision::Approved);

    let deadline = Instant::now() + Duration::from_secs(5);
    let mut saw_approved = false;
    while Instant::now() < deadline {
        if let Ok((
            heiko_ui::host::HostOut::Update(
                heiko_ui_state::update::HostUpdate::PullRequest { run: r, pr },
            ),
            _,
        )) = channels.updates_rx.try_recv()
            && r == run
            && matches!(
                pr.state,
                PrState::Opened {
                    checks: Checks::Passed,
                    review: Review::Approved,
                    ..
                }
            )
        {
            saw_approved = true;
            break;
        }
        std::thread::sleep(Duration::from_millis(10));
    }
    assert!(
        saw_approved,
        "boot watcher must survive transient errors and observe external \
         approval while CI is idle"
    );
    channels.closed.cancel();
    host.detach();
}

/// Issue #18: Amending/rewriting an already-published commit is detected via
/// `PublishedHistoryRewritten` instead of silently skipping or replaying only
/// the suffix.
#[test]
fn issue_18_detects_rewritten_published_commit_instead_of_silently_skipping() {
    let mut m = PrShippingMachine::new();
    commit_file(&mut m, 0, "a.txt", "v1\n");
    let run = m.run.clone();

    let draft = m
        .host()
        .block_on(m.host().prepare_pull_request(&run))
        .unwrap();
    let _ = m
        .host()
        .block_on(m.host().ship_pull_requests(
            &run,
            &draft,
            &draft.title,
            &draft.body,
            false,
            true,
            &[],
            &[],
        ))
        .unwrap();

    // Rewrite the published commit in place using `jj describe @-` (preserves
    // change_id while changing commit_id!).
    let jj = std::env::var("HEIKO_TEST_JJ").unwrap_or_else(|_| "jj".into());
    let api_checkout = common::checkout(m.host(), "api");
    let workspaces = api_checkout.blocking().workspaces().unwrap();
    let ws = workspaces
        .iter()
        .find(|w| !w.starts_with("heiko-megamerge-"))
        .expect("run workspace exists");
    let api_ws_dir = api_checkout.blocking().workspace_dir(ws);
    let head_before = api_checkout
        .blocking()
        .head(&heiko_vcs_host::Head::Run(run.clone()))
        .unwrap()
        .unwrap();
    let status = std::process::Command::new(&jj)
        .current_dir(&api_ws_dir)
        .args(["describe", "@-", "-m", "rewritten published commit"])
        .status()
        .unwrap();
    assert!(status.success(), "jj describe @- must succeed");
    let head_after = api_checkout
        .blocking()
        .head(&heiko_vcs_host::Head::Run(run.clone()))
        .unwrap()
        .unwrap();
    assert_ne!(
        head_before, head_after,
        "rewriting published commit must change its commit_id"
    );

    let err = m.host().block_on(m.host().push_later_commits(&run));
    assert!(
        err.is_err(),
        "push_later_commits must fail when published commit was rewritten"
    );
    let msg = format!("{:#}", err.unwrap_err());
    assert!(
        msg.contains("rewritten") || msg.contains("Published"),
        "expected PublishedHistoryRewritten diagnostic, got: {msg}"
    );
}

/// Issue #28: Merging a multi-repo PR set persists each successful merge
/// immediately so a failure on repo B leaves repo A recorded as Merged and
/// retrying (even after restart) merges only repo B.
#[test]
fn issue_28_partial_merge_persists_and_resumes_remaining_repo_across_restart() {
    let mut m = PrShippingMachine::new();
    commit_file(&mut m, 0, "a.txt", "a\n");
    commit_file(&mut m, 1, "b.txt", "b\n");
    let run = m.run.clone();

    let draft = m
        .host()
        .block_on(m.host().prepare_pull_request(&run))
        .unwrap();
    let _ = m
        .host()
        .block_on(m.host().ship_pull_requests(
            &run,
            &draft,
            &draft.title,
            &draft.body,
            false,
            true,
            &[],
            &[],
        ))
        .unwrap();

    // Fail ONLY repo B's merge after repo A merges.
    m.forge
        .fail_next_merge_pull("cfcosta/web", "temporary 409 on web");
    let err = m
        .host()
        .block_on(m.host().merge_pull_requests(&run, MergeMethod::Squash));
    assert!(err.is_err());
    assert_eq!(m.host().block_on(m.host().ending_of(&run)).unwrap(), None);

    // Restart host: api must be restored as Merged, web still Opened.
    m.host.take();
    let (reopened, events) =
        open_host(m.llm.clone(), m.forge.clone(), m.data.path());
    let restored = reopened.block_on(reopened.restore_shipped_pull_requests());
    let pr = restored
        .iter()
        .find(|(id, _)| id == &run)
        .map(|(_, pr)| pr.clone())
        .unwrap();
    assert!(matches!(pr.state, PrState::Merged { .. }));
    assert!(matches!(pr.siblings[0].state, PrState::Opened { .. }));
    m.host = Some(reopened);
    m.events = events;

    // Retry merge: must NOT call merge_pull on api again; only merges web!
    let before = m.forge.asked().len();
    let count = m
        .host()
        .block_on(m.host().merge_pull_requests(&run, MergeMethod::Squash))
        .unwrap();
    assert_eq!(count, 2);
    let new_calls = &m.forge.asked()[before..];
    assert!(
        new_calls.iter().all(|c| !c.contains("cfcosta/api")),
        "already-merged api must not be merged again: {new_calls:?}"
    );
    assert!(
        new_calls
            .iter()
            .any(|c| c.contains("merge_pull cfcosta/web")),
        "remaining web PR must be merged"
    );
}

/// Issue #29: If a sibling PR is still draft while the primary is ready,
/// `ready_to_merge()` is false and `merge_pull_requests` refuses BEFORE any
/// forge merge call.
#[test]
fn issue_29_sibling_draft_blocks_merge_before_any_forge_call() {
    let mut m = PrShippingMachine::new();
    commit_file(&mut m, 0, "a.txt", "a\n");
    commit_file(&mut m, 1, "b.txt", "b\n");
    let run = m.run.clone();

    let draft = m
        .host()
        .block_on(m.host().prepare_pull_request(&run))
        .unwrap();
    let (shipped, _) = m
        .host()
        .block_on(m.host().ship_pull_requests(
            &run,
            &draft,
            &draft.title,
            &draft.body,
            false,
            true,
            &[],
            &[],
        ))
        .unwrap();
    let web_num = shipped.siblings[0].state.number_and_url().unwrap().0;

    // Externally convert ONLY the sibling (`web`) to Draft, then refresh.
    m.forge
        .set_pull_state("cfcosta/web", web_num, PullState::Draft);
    let (refreshed, _) = m
        .host()
        .block_on(m.host().refresh_pull_requests(&run))
        .unwrap();
    let refreshed = refreshed.unwrap();
    assert!(!refreshed.draft);
    assert!(refreshed.siblings[0].draft);
    assert!(!refreshed.ready_to_merge());

    // `merge_pull_requests` must refuse before calling `merge_pull` on api!
    let before = m.forge.asked().len();
    let err = m
        .host()
        .block_on(m.host().merge_pull_requests(&run, MergeMethod::Squash));
    assert!(err.is_err(), "draft sibling must block merge");
    assert_eq!(
        m.forge.asked().len(),
        before,
        "must not merge primary when sibling is draft"
    );
}

/// Issue #33: Keep-pushing triggers on post-`RunEnd` `commit_pending` commits
/// via `on_commit` and surfaces failed automatic pushes on the PR state.
#[test]
fn issue_33_keep_pushing_triggers_after_finish_commit_and_surfaces_failure() {
    let mut m = PrShippingMachine::new();
    commit_file(&mut m, 0, "a1.txt", "v1\n");
    let run = m.run.clone();

    let draft = m
        .host()
        .block_on(m.host().prepare_pull_request(&run))
        .unwrap();
    let (shipped, _) = m
        .host()
        .block_on(m.host().ship_pull_requests(
            &run,
            &draft,
            &draft.title,
            &draft.body,
            false,
            true,
            &[],
            &[],
        ))
        .unwrap();
    let branch = shipped.head.clone();

    // Drive the host so the coalesced keep-pushing worker is active.
    let (host, mut channels) = m.host.take().unwrap().drive(m.events);

    // Run a turn that writes a file WITHOUT calling `vcs_commit` — so only
    // `RunWorkspace::finish`'s `commit_pending` (after `RunEnd`) commits it!
    // Provide two text turns so `before_stop`'s single nudge completes with
    // `StopReason::Stop` instead of exhausting the scripted model.
    let _ = m
        .llm
        .clone()
        .turn(|t| {
            t.tool_call(
                "write",
                serde_json::json!({
                    "path": "@api/pending_finish.txt",
                    "content": "from finish\n"
                }),
            )
        })
        .turn(|t| t.text("wrote without explicit commit"))
        .turn(|t| t.text("leaving pending for finish"))
        .turn(|t| t.text("chore: commit pending file"));
    host.block_on(host.resume(&run, "write pending", &ModelChoice::default()))
        .unwrap();
    wait_until_done(&host, &run);

    // Wait for keep-pushing worker to push the post-finish commit automatically!
    let deadline = Instant::now() + Duration::from_secs(10);
    let mut pushed = false;
    while Instant::now() < deadline {
        let head =
            git(&m.bares[0], &["rev-parse", &format!("refs/heads/{branch}")]);
        if bare_has(&m.bares[0], &head, "pending_finish.txt") {
            pushed = true;
            break;
        }
        std::thread::sleep(Duration::from_millis(25));
    }
    assert!(
        pushed,
        "keep-pushing must push commits created by RunWorkspace::finish"
    );

    // Now advance the remote branch externally so the next automatic push
    // fails its lease, and verify the failure is surfaced on HostUpdate::PullRequest!
    let _ = push_external_commit(&m.bares[0], &branch, "conflict.txt", "c\n");
    let _ = m
        .llm
        .clone()
        .turn(|t| {
            t.tool_call(
                "write",
                serde_json::json!({
                    "path": "@api/after_ext.txt",
                    "content": "v3\n"
                }),
            )
        })
        .turn(|t| t.text("wrote another"))
        .turn(|t| t.text("leaving second pending for finish"))
        .turn(|t| t.text("chore: commit second pending file"));
    host.block_on(host.resume(&run, "write again", &ModelChoice::default()))
        .unwrap();
    wait_until_done(&host, &run);

    let deadline = Instant::now() + Duration::from_secs(10);
    let mut saw_push_error = false;
    while Instant::now() < deadline {
        if let Ok((
            heiko_ui::host::HostOut::Update(
                heiko_ui_state::update::HostUpdate::PullRequest { run: r, pr },
            ),
            _,
        )) = channels.updates_rx.try_recv()
            && r == run
            && pr.push_error.is_some()
        {
            saw_push_error = true;
            break;
        }
        std::thread::sleep(Duration::from_millis(25));
    }
    assert!(
        saw_push_error,
        "failed automatic keep-push must surface push_error on PullRequest"
    );
    channels.closed.cancel();
    host.detach();
}

/// Issue #37: If the run adds commits to an existing target OR touches a new
/// repository after `prepare_pull_request`, `ship_pull_requests` rejects the
/// stale draft before any push or bookmark write.
#[test]
fn issue_37_stale_draft_rejected_when_run_or_touched_repos_change() {
    let mut m = PrShippingMachine::new();
    commit_file(&mut m, 0, "a1.txt", "v1\n");
    let run = m.run.clone();

    // Prepare draft when only `api` has a1.txt.
    let draft = m
        .host()
        .block_on(m.host().prepare_pull_request(&run))
        .unwrap();
    assert_eq!(draft.total_prs(), 1);

    // 1. Add a commit to the existing target (`api`) while draft is open.
    commit_file(&mut m, 0, "a2.txt", "v2\n");
    let err1 = m.host().block_on(m.host().ship_pull_requests(
        &run,
        &draft,
        &draft.title,
        &draft.body,
        false,
        true,
        &[],
        &[],
    ));
    assert!(
        err1.is_err(),
        "stale draft after new commit must be rejected"
    );
    assert!(m.forge.pulls().is_empty());

    // 2. Re-prepare, then touch a NEW repo (`web`) while draft is open.
    let draft2 = m
        .host()
        .block_on(m.host().prepare_pull_request(&run))
        .unwrap();
    commit_file(&mut m, 1, "b1.txt", "b1\n");
    let err2 = m.host().block_on(m.host().ship_pull_requests(
        &run,
        &draft2,
        &draft2.title,
        &draft2.body,
        false,
        true,
        &[],
        &[],
    ));
    assert!(
        err2.is_err(),
        "stale draft after touching additional repo must be rejected"
    );
    assert!(m.forge.pulls().is_empty());
}

/// Issue #48: When a GitHub-backed repository has no base branch on the remote
/// (unborn/empty repo or deleted base branch), both `prepare_pull_request` and
/// `ship_pull_requests` refuse with an actionable error BEFORE pushing any
/// branch.
#[test]
fn issue_48_empty_github_remote_without_base_branch_refused_before_push() {
    let remote_root = tempfile::tempdir().unwrap();
    let empty_bare = remote_root.path().join("cfcosta/empty.git");
    std::fs::create_dir_all(&empty_bare).unwrap();
    git(&empty_bare, &["init", "--quiet", "--bare"]);

    let web_url = format!("file://{}", remote_root.path().display());
    let forge = Arc::new(FakeForge::at(web_url).signed_in("cfcosta"));
    let llm = ScriptedModel::new().turn(|t| t.text("ready"));
    let data = tempfile::tempdir().unwrap();
    let (host, mut events) = open_host(llm.clone(), forge.clone(), data.path());

    let project = host.block_on(host.create_project("empty-proj")).unwrap();
    host.block_on(host.clone_from_forge_into(
        "cfcosta/empty",
        &AddTo::Project(project.clone()),
    ))
    .unwrap();
    let run = host
        .block_on(host.start_in_project(
            "init work",
            &ModelChoice::default(),
            &project,
            None,
        ))
        .unwrap();
    until_end(&mut events);
    wait_until_done(&host, &run.id);

    let _ = llm
        .clone()
        .turn(|t| {
            t.tool_call(
                "write",
                serde_json::json!({ "path": "@empty/init.txt", "content": "hi\n" }),
            )
        })
        .turn(|t| {
            t.tool_call(
                "codemode",
                crate::common::script_call(
                    "vcs_commit",
                    &serde_json::json!({
                        "repository": "empty",
                        "message": "feat: initial file",
                    }),
                ),
            )
        })
        .turn(|t| t.text("committed"));
    host.block_on(host.resume(&run.id, "add file", &ModelChoice::default()))
        .unwrap();
    until_end(&mut events);
    wait_until_done(&host, &run.id);

    // 1. `prepare_pull_request` must refuse with an actionable error.
    let err = host
        .block_on(host.prepare_pull_request(&run.id))
        .unwrap_err();
    let msg = format!("{err:#}");
    assert!(
        msg.contains("base branch") || msg.contains("does not exist"),
        "expected missing-base error, got: {msg}"
    );
    // No branch was pushed to the empty bare remote!
    let refs = git(&empty_bare, &["for-each-ref"]);
    assert!(
        refs.trim().is_empty(),
        "must not push orphan branch to empty remote: {refs}"
    );
}

/// Issue #50: A stale `refresh_pull_requests` response held across a
/// successful `push_later_commits` (or `merge_pull_requests`) must be
/// discarded without moving the stored head SHA backwards or reopening Merged.
#[test]
fn issue_50_stale_status_refresh_does_not_overwrite_push_cursor_or_reopen_merged()
 {
    let mut m = PrShippingMachine::new();
    commit_file(&mut m, 0, "a1.txt", "v1\n");
    let run = m.run.clone();

    let draft = m
        .host()
        .block_on(m.host().prepare_pull_request(&run))
        .unwrap();
    let _ = m
        .host()
        .block_on(m.host().ship_pull_requests(
            &run,
            &draft,
            &draft.title,
            &draft.body,
            false,
            true,
            &[],
            &[],
        ))
        .unwrap();

    // Commit a follow-up locally so `push_later_commits` has work to push.
    commit_file(&mut m, 0, "a2.txt", "v2\n");

    let host = Arc::new(m.host.take().unwrap());
    let (entered, release) = m.forge.hold_next_pull_status();

    // Start `refresh_pull_requests` in the background; it reads the OLD SHA
    // and then pauses at `release`.
    let host_refresh = host.clone();
    let run_refresh = run.clone();
    let refresh_task = host.spawn(async move |_| {
        host_refresh.refresh_pull_requests(&run_refresh).await
    });

    // Wait until `pull_status` has read the stale SHA.
    host.block_on(entered.notified());

    // While the stale refresh is held, successfully push `a2.txt`!
    assert!(
        host.block_on(host.push_later_commits(&run)).unwrap(),
        "follow-up push must succeed while refresh is held"
    );

    // Release the stale refresh and let it complete.
    release.notify_one();
    let _ = host.block_on(refresh_task).unwrap().unwrap();

    // Now merge! If the stale refresh overwrote the stored head SHA with the
    // old SHA, FakeForge's expected-SHA guard would reject with "Head branch
    // was modified"!
    let merged = host
        .block_on(host.merge_pull_requests(&run, MergeMethod::Squash))
        .unwrap();
    assert_eq!(merged, 1, "merge must succeed with the newer pushed SHA");
    assert_eq!(
        host.block_on(host.ending_of(&run)).unwrap(),
        Some(Ending::Merged { prs: 1 })
    );
}

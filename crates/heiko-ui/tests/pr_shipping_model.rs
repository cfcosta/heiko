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
use heiko_ui_plugin::forge::MergeMethod;
use heiko_ui_remote::{models::ModelChoice, view::Ending, workspace::AddTo};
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

    /// Prepares and ships the multi-repo PR set + local bookmarks.
    /// Verifies untouched repos are excluded and local `main` is untouched.
    #[rule(weight = 4)]
    fn ship_set(&mut self, _tc: TestCase) {
        if self.shipped || !self.touched.iter().any(|&t| t) {
            return;
        }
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

    /// Merges the open PR set and verifies clean finalization.
    #[rule(weight = 3)]
    fn merge_set(&mut self, _tc: TestCase) {
        if !self.shipped || self.merged || self.open_prs.is_empty() {
            return;
        }
        let run = self.run.clone();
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

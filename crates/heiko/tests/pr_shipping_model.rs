//! One change publishes one branch. Exercise the real store and bare Git
//! remote against a forge that can fail before or after a push.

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
use heiko_agent::{agent::Agent, tool::RunId};
use heiko_testing::{git::git, scripted::ScriptedModel};
use heiko_ui::host::Host;
use heiko_ui_plugin::forge::{
    Checks as ForgeChecks,
    MergeMethod,
    PullState,
    ReviewDecision,
};
use heiko_ui_state::{
    models::ModelChoice,
    pull_request::{
        ChangeReview,
        Checks,
        PrState,
        Publish,
        PullRequest,
        Review,
    },
    view::Ending,
};

use crate::common::{
    self,
    forge::{FakeForge, bare_branch, bare_has, make_bare},
    host::{
        disable_memory_after_run,
        finish_run,
        host_config,
        resume_and_finish,
        runtime,
        wait_until_done,
    },
};

fn open_host(
    llm: ScriptedModel,
    forge: Arc<FakeForge>,
    data: &Path,
) -> (Host, heiko_ui::host::HostWiring) {
    let rt = runtime();
    let store = rt
        .block_on(heiko_store_sqlite::SqliteStore::open(data.join("runs.db")))
        .unwrap();
    let agent = Agent::new(llm).name("coder");
    heiko::install();
    let (host, events) =
        Host::with_agent_no_jobs(rt, agent, Arc::new(store), host_config(data))
            .unwrap();
    let host = disable_memory_after_run(host).with_forge(forge);
    (host, events)
}

fn queue_repo_commit(
    llm: &ScriptedModel,
    file: &str,
    content: &str,
    message: String,
) {
    let path = file.to_owned();
    let content = content.to_owned();
    let _ = llm
        .clone()
        .turn(move |t| {
            t.tool_call(
                "write",
                serde_json::json!({ "path": path, "content": content }),
            )
        })
        .turn(move |t| {
            t.tool_call(
                "codemode",
                crate::common::script_call(
                    "vcs_commit",
                    &serde_json::json!({
                        "message": message,
                    }),
                ),
            )
        })
        .turn(|t| t.text("committed"));
}

struct PrShippingMachine {
    root: tempfile::TempDir,
    data: tempfile::TempDir,
    upstream: PathBuf,
    destination: Destination,
    name: &'static str,
    forge: Arc<FakeForge>,
    llm: ScriptedModel,
    host: Option<Host>,
    events: heiko_ui::host::HostWiring,
    run: RunId,
    original_main: String,
}
#[derive(Clone, Copy)]
enum Destination {
    GitHub,
    Local,
}

impl Destination {
    fn checkout(
        self,
        host: &Host,
        name: &str,
        source: &Path,
    ) -> heiko_vcs::Checkout {
        match self {
            Self::GitHub => common::checkout(host, name),
            Self::Local => {
                let repo = host.repo(name).unwrap();
                let layout = heiko_vcs::LocalLayout::local(
                    source,
                    repo.dir.parent().unwrap(),
                    repo.id.0.parse().unwrap(),
                );
                heiko_vcs::CheckoutRepo::open_local(
                    layout,
                    heiko_vcs::Identity::default(),
                )
                .unwrap()
                .into()
            }
        }
    }
}

impl PrShippingMachine {
    fn checkout(&self) -> heiko_vcs::Checkout {
        self.destination
            .checkout(self.host(), self.name, &self.upstream)
    }

    fn new() -> Self {
        Self::fixture(Destination::GitHub)
    }

    fn fixture(destination: Destination) -> Self {
        let root = tempfile::tempdir().unwrap();
        let url = format!("file://{}", root.path().display());
        let forge = Arc::new(FakeForge::at(url).signed_in("cfcosta"));
        let llm = ScriptedModel::new().turn(|t| t.text("ready"));
        let data = tempfile::tempdir().unwrap();
        let (host, mut events) =
            open_host(llm.clone(), forge.clone(), data.path());
        let (name, upstream) = match destination {
            Destination::GitHub => {
                let bare =
                    make_bare(root.path(), "cfcosta/api", "api.txt", "v0\n");
                host.block_on(host.clone_from_forge("cfcosta/api")).unwrap();
                ("api", bare)
            }
            Destination::Local => {
                let notes = root.path().join("notes");
                std::fs::create_dir_all(&notes).unwrap();
                git(&notes, &["init", "--quiet"]);
                std::fs::write(notes.join("notes.md"), "init\n").unwrap();
                git(&notes, &["add", "notes.md"]);
                git(&notes, &["commit", "--quiet", "-m", "initial notes"]);
                host.block_on(host.add_local(&notes, |_| {
                    std::ops::ControlFlow::Continue(())
                }))
                .unwrap();
                ("notes", notes)
            }
        };
        let original_main = destination
            .checkout(&host, name, &upstream)
            .blocking()
            .trunk()
            .unwrap();
        let run = host
            .block_on(host.start("start work", &ModelChoice::default(), name))
            .unwrap();
        finish_run(&host, &mut events, &run.id);
        Self {
            root,
            data,
            upstream,
            destination,
            name,
            forge,
            llm,
            host: Some(host),
            events,
            run: run.id,
            original_main,
        }
    }

    fn host(&self) -> &Host {
        self.host.as_ref().unwrap()
    }

    fn prepare(&self, run: &RunId) -> ChangeReview {
        self.host()
            .block_on(self.host().prepare_review(run))
            .unwrap()
    }

    fn try_ship(
        &self,
        run: &RunId,
        draft: &ChangeReview,
        as_draft: bool,
        keep_pushing: bool,
    ) -> anyhow::Result<ChangeReview> {
        let mut request = draft.publish().unwrap();
        if let Publish::Open(edits) = &mut request {
            edits.draft = as_draft;
            edits.keep_pushing = keep_pushing;
        }
        self.host().block_on(self.host().publish(run, request))
    }

    fn prepare_and_ship(
        &self,
        run: &RunId,
        as_draft: bool,
        keep_pushing: bool,
    ) -> PullRequest {
        let draft = self.prepare(run);
        self.try_ship(run, &draft, as_draft, keep_pushing)
            .unwrap()
            .pull()
            .unwrap()
            .clone()
    }

    fn refresh(&self, run: &RunId) -> PullRequest {
        self.host()
            .block_on(self.host().refresh_review(run))
            .unwrap()
            .unwrap()
            .pull()
            .unwrap()
            .clone()
    }
    fn try_merge(&self, run: &RunId) -> anyhow::Result<ChangeReview> {
        let target = self.host().review(run).unwrap().pull().unwrap().target();
        self.host().block_on(self.host().merge_pull_request(
            run,
            &target,
            MergeMethod::Squash,
        ))
    }

    fn select_forge(&mut self, forge: &Arc<FakeForge>) {
        self.forge.clone_from(forge);
        self.host = Some(self.host.take().unwrap().with_forge(forge.clone()));
    }

    fn restart_and_restore(&mut self) -> Vec<(RunId, ChangeReview)> {
        self.host.take();
        let (reopened, events) =
            open_host(self.llm.clone(), self.forge.clone(), self.data.path());
        let restored = reopened.block_on(reopened.restore_reviews()).unwrap();
        self.host = Some(reopened);
        self.events = events;
        restored
    }

    fn resume(&mut self, run: &RunId, prompt: &str) {
        let host = self.host.as_ref().unwrap();
        resume_and_finish(host, &mut self.events, run, prompt);
    }

    fn check_open(&self) {
        let host = self.host();
        assert_eq!(host.block_on(host.ending_of(&self.run)).unwrap(), None);
        assert_eq!(
            self.checkout().blocking().trunk().unwrap(),
            self.original_main
        );
        assert_eq!(
            host.block_on(host.catalog())
                .repo(self.name)
                .unwrap()
                .open_prs,
            1
        );
        assert_eq!(self.forge.pulls().len(), 1);
    }
}

#[test]
fn publication_stays_with_the_original_forge_across_switches_and_restarts() {
    let mut m = PrShippingMachine::new();
    let run = m.run.clone();
    commit_file(&mut m, "one.txt", "one\n");
    let draft = m.prepare(&run);
    let github = m.forge.clone();
    // Even the same URL, full name and Git history cannot stand in for
    // the provider the person selected when cloning the checkout.
    let other = Arc::new(
        FakeForge::at(format!("file://{}", m.root.path().display()))
            .signed_in("cfcosta")
            .with_id("another"),
    );
    m.select_forge(&other);
    let host = m.host();
    let second = host.block_on(host.clone_from_forge("cfcosta/api")).unwrap();
    let before = other.asked();
    assert!(host.block_on(host.update_repo(m.name)).is_err());
    assert!(host.block_on(host.prepare_review(&run)).is_err());
    assert!(m.try_ship(&run, &draft, false, true).is_err());
    assert_eq!(other.asked(), before);
    assert_eq!(host.review(&run).unwrap(), draft);

    m.select_forge(&github);
    github.lose_next_open_reply();
    assert!(m.try_ship(&run, &draft, false, true).is_err());
    m.select_forge(&other);
    let pending = m.restart_and_restore().remove(0).1;
    assert!(m.try_ship(&run, &pending, false, true).is_err());
    assert_eq!(other.asked(), before);

    m.select_forge(&github);
    let tracked = m.try_ship(&run, &pending, false, true).unwrap();
    m.check_open();
    m.select_forge(&other);
    let host = m.host();
    let catalog = host.block_on(host.catalog());
    assert_eq!(catalog.repo(&second.name).unwrap().open_prs, 0);
    assert_eq!(catalog.repo(m.name).unwrap().open_prs, 1);
    assert!(host.block_on(host.refresh_review(&run)).is_err());
    assert!(m.try_merge(&run).is_err());
    commit_file(&mut m, "two.txt", "two\n");
    let host = m.host();
    assert!(host.block_on(host.push_later_commits(&run)).is_err());
    assert!(
        host.block_on(host.publish(&run, manual_update(&m)))
            .is_err()
    );
    assert_eq!(other.asked(), before);
    assert_eq!(host.review(&run).unwrap(), tracked);

    m.select_forge(&github);
    assert!(
        m.host()
            .block_on(m.host().push_later_commits(&run))
            .unwrap()
    );
    m.check_open();
}

/// Every generated sequence begins with a real published branch. Check
/// the same file set through follow-ups, review commits and restarts.
struct ReviewModel {
    change: PrShippingMachine,
    branch: String,
    expected: BTreeSet<String>,
}

impl ReviewModel {
    fn published() -> Self {
        let mut change = PrShippingMachine::new();
        commit_file(&mut change, "first.txt", "first\n");
        let pr = change.prepare_and_ship(&change.run, false, true);
        let review = Self {
            change,
            branch: pr.proposal.branch,
            expected: BTreeSet::from(["first.txt".to_owned()]),
        };
        review.check();
        review
    }

    fn check(&self) {
        self.change.check_open();
        let remote = &self.change.upstream;
        let tip = bare_branch(remote, &self.branch);
        for file in &self.expected {
            assert!(
                bare_has(remote, &tip, file),
                "lost {file} on {}",
                self.branch
            );
        }
    }
}

#[hegel::state_machine]
impl ReviewModel {
    #[rule(weight = 4)]
    fn commit_and_push(&mut self, _tc: TestCase) {
        let file = format!("change-{}.txt", self.expected.len());
        let m = &mut self.change;
        commit_file(m, &file, "follow-up\n");
        assert!(
            m.host()
                .block_on(m.host().push_later_commits(&m.run))
                .unwrap()
        );
        self.expected.insert(file);
        self.check();
    }

    #[rule(weight = 2)]
    fn restart(&mut self, _tc: TestCase) {
        let restored = self.change.restart_and_restore();
        assert_eq!(restored.len(), 1);
        let (run, pr) = &restored[0];
        assert_eq!(run, &self.change.run);
        assert_eq!(pr.proposal().unwrap().branch, self.branch);
        self.check();
    }

    #[rule(weight = 2)]
    fn new_review_commit(&mut self, tc: TestCase) {
        let m = &self.change;
        let file = format!("review-{}.txt", self.expected.len());
        push_external_commit(&m.upstream, &self.branch, &file, "review\n");
        if tc.draw(gs::booleans()) {
            assert!(m.try_merge(&m.run).is_err(), "an unseen head was merged");
        }
        let _ = m.refresh(&m.run);
        self.expected.insert(file);
        self.check();
    }

    #[rule]
    fn reject_merge(&mut self, _tc: TestCase) {
        let m = &self.change;
        m.forge
            .fail_next_merge_pull("cfcosta/api", "review incomplete");
        assert!(m.try_merge(&m.run).is_err());
        self.check();
    }
}

#[hegel::test(test_cases = 5, suppress_health_check = [HealthCheck::TooSlow])]
fn single_change_review_model(tc: TestCase) {
    hegel::stateful::machine(ReviewModel::published())
        .steps(6)
        .run(tc);
}

/// Pinned from `single_change_review_model`: when an external
/// commit is pushed to an open PR branch and `refresh_review` picks
/// up its new head SHA, a subsequent `push_later_commits` fetches the
/// remote PR branch before replaying instead of failing with a missing
/// commit error.
#[test]
fn follow_up_push_after_external_pr_commit_and_refresh_fetches_before_replaying()
 {
    let mut m = PrShippingMachine::new();
    let run = m.run.clone();

    // 1. Commit in `api` and ship its PR.
    commit_file(&mut m, "first.txt", "v1\n");
    let shipped = m.prepare_and_ship(&run, false, true);
    let branch = shipped.proposal.branch.clone();

    // 2. Push an external commit to the remote PR branch and refresh status.
    let _ = push_external_commit(
        &m.upstream,
        &branch,
        "review_suggestion.txt",
        "ok\n",
    );
    let _ = m.refresh(&run);

    // 3. Follow-up turn commits in `api` and pushes on top of the remote SHA.
    commit_file(&mut m, "second.txt", "v2\n");

    assert!(
        m.host()
            .block_on(m.host().push_later_commits(&run))
            .unwrap()
    );
    let head = bare_branch(&m.upstream, &branch);
    assert!(bare_has(&m.upstream, &head, "review_suggestion.txt"));
    assert!(bare_has(&m.upstream, &head, "second.txt"));
    m.check_open();
}

fn commit_file(m: &mut PrShippingMachine, file: &str, content: &str) {
    let repo_name = m.name;
    queue_repo_commit(
        &m.llm,
        file,
        content,
        format!("feat({repo_name}): add {file}"),
    );
    let run = m.run.clone();
    m.resume(&run, "commit");
}

fn manual_update(m: &PrShippingMachine) -> Publish {
    let host = m.host();
    let revision = host.block_on(host.revision(&m.run)).unwrap().unwrap();
    host.review(&m.run).unwrap().update(&revision).unwrap()
}

#[test]
fn manual_update_requires_the_reviewed_draft_head_and_revision() {
    let mut m = PrShippingMachine::new();
    let run = m.run.clone();
    commit_file(&mut m, "one.txt", "one\n");
    let pull = m.prepare_and_ship(&run, false, false);
    let branch = &pull.proposal.branch;
    let original = ChangeReview::Pull(pull.clone());
    assert!(original.update(&pull.revision).is_none());

    commit_file(&mut m, "two.txt", "two\n");
    let stale = manual_update(&m);
    commit_file(&mut m, "three.txt", "three\n");
    let host = m.host();
    assert!(host.block_on(host.publish(&run, stale)).is_err());
    let mut wrong_draft = manual_update(&m);
    let Publish::Update { id, .. } = &mut wrong_draft else {
        unreachable!()
    };
    *id = heiko_ui_state::pull_request::DraftId::fresh();
    assert!(host.block_on(host.publish(&run, wrong_draft)).is_err());
    assert_eq!(bare_branch(&m.upstream, branch), pull.head);

    let stale = manual_update(&m);
    let external =
        push_external_commit(&m.upstream, branch, "review.txt", "review\n");
    assert!(host.block_on(host.publish(&run, stale.clone())).is_err());
    m.refresh(&run);
    assert!(host.block_on(host.publish(&run, stale)).is_err());
    assert_eq!(bare_branch(&m.upstream, branch), external);

    let updated = host
        .block_on(host.publish(&run, manual_update(&m)))
        .unwrap();
    let after = updated.pull().unwrap();
    assert_eq!(after.head, bare_branch(&m.upstream, branch));
    for path in ["two.txt", "three.txt", "review.txt"] {
        assert!(bare_has(&m.upstream, &after.head, path));
    }
    assert!(!after.ready_to_merge());
    assert!(!host.keeps_pushing(&run));
}

#[test]
fn failed_manual_update_cannot_push_later_edits_after_restart() {
    let mut m = PrShippingMachine::new();
    let run = m.run.clone();
    commit_file(&mut m, "one.txt", "one\n");
    let pull = m.prepare_and_ship(&run, true, false);
    let branch = &pull.proposal.branch;
    commit_file(&mut m, "two.txt", "two\n");
    let request = manual_update(&m);

    // The fake forge still reports the correct head, but Git refuses
    // delivery after the host checkpoints the prepared push.
    git(&m.upstream, &["config", "receive.hideRefs", "refs/heads/"]);
    assert!(
        m.host()
            .block_on(m.host().publish(&run, request.clone()))
            .is_err()
    );
    git(&m.upstream, &["config", "--unset", "receive.hideRefs"]);
    let (_, restored) = m.restart_and_restore().pop().unwrap();
    assert!(restored.pull().unwrap().needs_attention().is_some());
    assert!(
        !m.host()
            .block_on(m.host().push_later_commits(&run))
            .unwrap()
    );
    commit_file(&mut m, "three.txt", "three\n");
    let host = m.host();
    assert!(!host.block_on(host.push_later_commits(&run)).unwrap());
    assert!(host.block_on(host.publish(&run, request)).is_err());
    assert_eq!(bare_branch(&m.upstream, branch), pull.head);

    let updated = host
        .block_on(host.publish(&run, manual_update(&m)))
        .unwrap();
    assert!(bare_has(
        &m.upstream,
        &updated.pull().unwrap().head,
        "three.txt"
    ));
    assert!(!host.keeps_pushing(&run));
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

#[test]
fn lost_creation_reply_recovers_the_original_pr_after_restart() {
    let mut m = PrShippingMachine::new();
    commit_file(&mut m, "file.txt", "checked in\n");
    let run = m.run.clone();
    let draft = m.prepare(&run);
    m.forge.lose_next_open_reply();
    let error = m.try_ship(&run, &draft, false, true).unwrap_err();
    assert!(error.to_string().contains("lost creation reply"));
    assert_eq!(m.forge.pulls().len(), 1);
    let restored = m.restart_and_restore();
    let (_, pending) = restored.into_iter().find(|(id, _)| id == &run).unwrap();
    assert!(
        matches!(pending.publish(),Some(Publish::Reconcile(id)) if id==draft.id())
    );
    // A delayed form submission must not overwrite a saved request.
    let before = m.forge.asked();
    assert!(m.host().block_on(m.host().prepare_review(&run)).is_err());
    assert!(m.try_ship(&run, &draft, true, false).is_err());
    assert_eq!(m.forge.asked(), before);
    let recovered = m.try_ship(&run, &pending, false, true).unwrap();
    assert_eq!(
        recovered.proposal().unwrap().branch,
        draft.proposal().unwrap().branch
    );
    m.check_open();
    assert_eq!(
        m.forge
            .asked()
            .iter()
            .filter(|s| s.starts_with("open_pull "))
            .count(),
        1
    );
    let number = recovered.pull().unwrap().pull.number;
    let restored = m.restart_and_restore();
    assert_eq!(restored[0].1.pull().unwrap().pull.number, number);
}

#[test]
fn a_moved_branch_cannot_be_claimed_after_a_lost_reply() {
    let mut m = PrShippingMachine::new();
    commit_file(&mut m, "a.txt", "original\n");
    let run = m.run.clone();
    let draft = m.prepare(&run);
    m.forge.lose_next_open_reply();
    assert!(m.try_ship(&run, &draft, false, false).is_err());
    let changed = push_external_commit(
        &m.upstream,
        &draft.proposal().unwrap().branch,
        "review.txt",
        "unreviewed\n",
    );
    let (_, pending) = m.restart_and_restore().pop().unwrap();
    let error = m.try_ship(&run, &pending, false, false).unwrap_err();
    assert!(error.to_string().contains("moved"), "{error:#}");
    assert_eq!(
        bare_branch(&m.upstream, &draft.proposal().unwrap().branch),
        changed
    );
    assert_eq!(m.forge.pulls().len(), 1);
    assert_eq!(m.host().block_on(m.host().ending_of(&run)).unwrap(), None);
}

#[test]
fn issue_01_resume_after_push_and_failed_creation_across_restart() {
    let mut m = PrShippingMachine::new();
    commit_file(&mut m, "first.txt", "v1\n");
    let run = m.run.clone();
    let draft = m.prepare(&run);
    m.forge.fail_next_open_pull("cfcosta/api", "transient 502");
    assert!(m.try_ship(&run, &draft, false, true).is_err());
    assert!(m.forge.pulls().is_empty());
    let pushed = bare_branch(&m.upstream, &draft.proposal().unwrap().branch);
    assert!(bare_has(&m.upstream, &pushed, "first.txt"));
    let restored = m.restart_and_restore();
    assert!(restored.iter().any(|(id, _)| id == &run));
    let shipped = m.try_ship(&run, &restored[0].1, false, true).unwrap();
    let branch = &shipped.proposal().unwrap().branch;
    assert_eq!(branch, &draft.proposal().unwrap().branch);
    assert_eq!(branch, &format!("heiko/{}", run.storage_key()));
    assert_eq!(bare_branch(&m.upstream, branch), pushed);
    m.check_open();
}

/// Issue #2: `refresh_review` persists head-only and draft-only changes
/// to RunTable and SQLite even when checks/review/mergeability are unchanged.
#[test]
fn issue_02_refresh_persists_head_only_and_draft_only_changes_across_restart() {
    let mut m = PrShippingMachine::new();
    commit_file(&mut m, "a.txt", "v1\n");
    let run = m.run.clone();

    let shipped = m.prepare_and_ship(&run, true, true);
    let branch = shipped.proposal.branch.clone();
    let number = shipped.pull.number.get();

    // First refresh settles checks Running -> Passed while still draft.
    assert!(matches!(
        m.refresh(&run).state,
        PrState::Open { draft: true, .. }
    ));

    // 1. Draft-only change (Draft -> Open, checks/review/mergeable unchanged).
    m.forge
        .set_pull_state("cfcosta/api", number, PullState::Open);
    assert!(matches!(
        m.refresh(&run).state,
        PrState::Open { draft: false, .. }
    ));

    // 2. Head-only change (external commit on PR branch, checks/review unchanged).
    let new_sha =
        push_external_commit(&m.upstream, &branch, "ext.txt", "ext\n");
    let latest = m.refresh(&run);
    assert_eq!(latest.head, new_sha);
    assert_ne!(latest.target(), shipped.target());
    let before = m.forge.asked();
    let stale = m
        .host()
        .block_on(m.host().merge_pull_request(
            &run,
            &shipped.target(),
            MergeMethod::Squash,
        ))
        .unwrap_err();
    assert!(stale.to_string().contains("head changed"), "{stale:#}");
    assert_eq!(m.forge.asked(), before);

    // 3. Restart host and verify BOTH draft=false AND the new head SHA persisted:
    //    `merge_pull_request` must succeed against FakeForge's expected-SHA guard!
    let restored = m.restart_and_restore();
    let restored_pr = restored
        .iter()
        .find(|(id, _)| id == &run)
        .map(|(_, pr)| pr.clone())
        .expect("restored PR");
    assert!(matches!(
        restored_pr.pull().unwrap().state,
        PrState::Open { draft: false, .. }
    ));

    assert_eq!(m.try_merge(&run).unwrap().ending(), Some(Ending::Merged));
}

#[test]
fn issue_03_failed_push_is_visible_after_restart_and_retries_on_review_head() {
    let mut m = PrShippingMachine::new();
    commit_file(&mut m, "a1.txt", "a1\n");
    let run = m.run.clone();
    let branch = m.prepare_and_ship(&run, false, true).proposal.branch;
    commit_file(&mut m, "a2.txt", "a2\n");
    let review =
        push_external_commit(&m.upstream, &branch, "review.txt", "review\n");
    assert!(
        m.host()
            .block_on(m.host().push_later_commits(&run))
            .is_err()
    );
    assert_eq!(bare_branch(&m.upstream, &branch), review);
    let restored = m.restart_and_restore();
    let (_, pr) = restored.iter().find(|(id, _)| id == &run).unwrap();
    let pr = pr.pull().unwrap();
    assert!(matches!(
        pr.state,
        PrState::Open {
            push_error: Some(_),
            ..
        }
    ));
    assert!(pr.needs_attention().is_some());
    let _ = m.refresh(&run);
    assert!(
        m.host()
            .block_on(m.host().push_later_commits(&run))
            .unwrap()
    );
    let head = bare_branch(&m.upstream, &branch);
    for file in ["a1.txt", "a2.txt", "review.txt"] {
        assert!(bare_has(&m.upstream, &head, file));
    }
    m.check_open();
}

/// Issue #4: Unshipped local commits refuse `merge_pull_request` before any
/// forge call, and an externally observed merge skips destructive cleanup so
/// unshipped work survives restart.
#[test]
fn issue_04_unshipped_local_work_blocks_merge_and_preserves_workspace_on_external_merge()
 {
    let mut m = PrShippingMachine::new();
    commit_file(&mut m, "before.txt", "v1\n");
    let run = m.run.clone();

    let shipped = m.prepare_and_ship(&run, false, false);
    let number = shipped.pull.number.get();

    // Commit unshipped local work in `api`.
    commit_file(&mut m, "unpublished.txt", "important\n");

    // 1. Explicit merge must refuse BEFORE calling forge.merge_pull.
    let before_asked = m.forge.asked().len();
    assert!(
        m.try_merge(&run).is_err(),
        "unshipped work must block merge"
    );
    assert_eq!(
        m.forge.asked().len(),
        before_asked,
        "must not call forge when unshipped work exists"
    );

    // 2. Externally merge the PR on GitHub, then refresh.
    m.forge
        .set_pull_state("cfcosta/api", number, PullState::Merged);
    assert_eq!(m.refresh(&run).state, PrState::FollowUp);
    assert_eq!(
        m.host().block_on(m.host().ending_of(&run)).unwrap(),
        None,
        "ending must stay None when unshipped local work remains"
    );
    // Run head must still exist locally!
    let head = common::checkout(m.host(), "api")
        .blocking()
        .head(&heiko_vcs::Head::Run(run.clone()))
        .unwrap();
    assert!(
        head.is_some(),
        "local run head must be preserved when unshipped work exists"
    );

    // 3. Restart host and verify the run is still non-finalized and can prepare
    //    a follow-up PR!
    let _ = m.restart_and_restore();
    assert_eq!(m.host().block_on(m.host().ending_of(&run)).unwrap(), None);
    let follow_up = m.prepare(&run);
    assert!(matches!(follow_up, ChangeReview::Draft(_)));
}

#[test]
fn a_status_outage_cannot_reopen_a_closed_pull_or_authorize_a_merge() {
    let mut m = PrShippingMachine::new();
    commit_file(&mut m, "change.txt", "review\n");
    let run = m.run.clone();
    let shipped = m.prepare_and_ship(&run, false, false);
    let number = shipped.pull.number.get();
    m.forge
        .set_pull_state("cfcosta/api", number, PullState::Closed);
    assert_eq!(m.refresh(&run).state, PrState::Closed);
    m.forge
        .fail_next_pull_status("cfcosta/api", "transient 503");
    let before = m.forge.asked().len();
    let error = m
        .host()
        .block_on(m.host().refresh_review(&run))
        .unwrap_err();
    assert!(error.to_string().contains("transient 503"));
    assert_eq!(
        m.forge.asked().len(),
        before + 1,
        "a checks reply cannot establish PR status"
    );
    let restored = m.restart_and_restore();
    assert_eq!(restored[0].1.pull().unwrap().state, PrState::Closed);
    let before = m.forge.asked().len();
    assert!(m.try_merge(&run).is_err());
    assert_eq!(m.forge.asked().len(), before);
    m.forge
        .set_pull_state("cfcosta/api", number, PullState::Open);
    assert!(matches!(m.refresh(&run).state, PrState::Open { .. }));
}

#[test]
fn a_merged_replacement_head_cannot_confirm_the_requested_merge() {
    let mut m = PrShippingMachine::new();
    commit_file(&mut m, "change.txt", "reviewed\n");
    let run = m.run.clone();
    let shipped = m.prepare_and_ship(&run, false, false);
    let host = Arc::new(m.host.take().unwrap());
    let (entered, release) = m.forge.hold_next_merge();
    let target = shipped.target();
    let task = host.spawn(move |host| async move {
        host.merge_pull_request(&run, &target, MergeMethod::Squash)
            .await
    });
    host.block_on(entered.notified());
    // Another writer replaces the branch before our guarded PUT.
    let branch = format!("refs/heads/{}", shipped.proposal.branch);
    git(&m.upstream, &["update-ref", &branch, &m.original_main]);
    m.forge.set_pull_state(
        "cfcosta/api",
        shipped.pull.number.get(),
        PullState::Merged,
    );
    release.notify_one();
    assert!(host.block_on(task).unwrap().is_err());
    let observed = host.block_on(host.refresh_review(&m.run)).unwrap().unwrap();
    assert_eq!(observed.pull().unwrap().head, m.original_main);
    assert_eq!(observed.pull().unwrap().state, PrState::FollowUp);
    assert_eq!(host.block_on(host.ending_of(&m.run)).unwrap(), None);
}

#[test]
fn merge_reserves_the_session_until_the_forge_replies() {
    let mut m = PrShippingMachine::new();
    commit_file(&mut m, "change.txt", "merge me\n");
    let run = m.run.clone();
    m.prepare_and_ship(&run, false, false);
    let host = Arc::new(m.host.take().unwrap());
    let (entered, release) = m.forge.hold_next_merge();
    let task = host.spawn({
        let host = Arc::clone(&host);
        let run = run.clone();
        async move |_| {
            let target = host.review(&run).unwrap().pull().unwrap().target();
            host.merge_pull_request(&run, &target, MergeMethod::Squash)
                .await
        }
    });
    host.block_on(entered.notified());
    let resume =
        host.block_on(host.resume(&run, "race", &ModelChoice::default()));
    release.notify_one();
    host.block_on(task).unwrap().unwrap();
    assert!(resume.unwrap_err().to_string().contains("still going"));
    assert!(host.block_on(host.ending_of(&run)).unwrap().is_some());
}

#[test]
fn publication_releases_the_session_and_preserves_local_files_and_head() {
    let mut m = PrShippingMachine::fixture(Destination::Local);
    commit_file(&mut m, ".gitignore", "scratch.txt\n");
    let run = m.run.clone();
    let dir = m.host().block_on(m.host().workspace(&run)).unwrap();
    let draft = m.prepare(&run);
    let head = heiko_vcs::Head::Run(run.clone());
    let checkout = m.checkout();
    let before = checkout.blocking().head(&head).unwrap().unwrap();
    drop(checkout);
    let scratch = dir.join("scratch.txt");
    std::fs::write(&scratch, "after review").unwrap();
    let completed = m.try_ship(&run, &draft, false, false).unwrap();
    assert_eq!(completed.ending(), Some(Ending::Bookmarked));
    assert!(m.host().block_on(m.host().workspace(&run)).is_none());
    m.restart_and_restore();
    assert!(!m.host().block_on(m.host().wakeable(&run)).unwrap());
    assert!(
        m.host()
            .block_on(m.host().ending_of(&run))
            .unwrap()
            .is_some()
    );
    assert_eq!(std::fs::read_to_string(scratch).unwrap(), "after review");
    assert_eq!(m.checkout().blocking().head(&head).unwrap(), Some(before));
}

/// Issue #5: Local shipping allocates one bookmark per session
/// and CAS-guards against overwriting another run's or user's bookmark.
#[test]
fn issue_05_local_shipping_allocates_unique_bookmarks_and_cas_guards_overwrite()
{
    let mut m = PrShippingMachine::fixture(Destination::Local);

    // Run 1 commits in local-only `notes` and ships.
    commit_file(&mut m, "r1.txt", "run1\n");
    let run1 = m.run.clone();
    let draft1 = m.prepare(&run1);
    let ChangeReview::Local(local) = &draft1 else {
        panic!("expected a bookmark")
    };
    let bm1 = local.bookmark.clone();
    let saved = m.try_ship(&run1, &draft1, false, false).unwrap();
    assert!(matches!(&saved, ChangeReview::Bookmarked(_)));
    assert_eq!(saved.ending(), Some(Ending::Bookmarked));
    assert_eq!(m.restart_and_restore(), vec![(run1.clone(), saved)]);
    assert!(!m.host().block_on(m.host().wakeable(&run1)).unwrap());
    let sha1 = bare_branch(&m.upstream, &bm1);

    // A second session can have exactly the same prompt.
    let _ = m.llm.clone().turn(|t| t.text("ready"));
    let run2 = m
        .host()
        .block_on(m.host().start(
            "start work",
            &ModelChoice::default(),
            "notes",
        ))
        .unwrap();
    let host = m.host.as_ref().unwrap();
    finish_run(host, &mut m.events, &run2.id);

    queue_repo_commit(&m.llm, "r2.txt", "run2\n", "feat(notes): run2".into());
    m.resume(&run2.id, "work");

    let notes_repo = m.checkout();
    let run2_head = notes_repo
        .blocking()
        .head(&heiko_vcs::Head::Run(run2.id.clone()))
        .unwrap()
        .unwrap();
    let mismatch = notes_repo
        .blocking()
        .record_bookmark(&run1, &run2_head)
        .unwrap_err();
    assert!(
        mismatch.to_string().contains("no longer matches"),
        "{mismatch:#}"
    );

    let draft2 = m.prepare(&run2.id);
    let ChangeReview::Local(local) = &draft2 else {
        panic!("expected a bookmark")
    };
    let bm2 = local.bookmark.clone();
    assert_ne!(bm1, bm2);
    assert_eq!(bm2, format!("ship/{}", run2.id.storage_key()));
    let _ = m.try_ship(&run2.id, &draft2, false, false).unwrap();
    assert_eq!(
        bare_branch(&m.upstream, &bm1),
        sha1,
        "first run's bookmark must remain untouched"
    );
    let sha2 = bare_branch(&m.upstream, &bm2);
    assert_ne!(sha1, sha2);
}

/// Issue #6: `prepare_review` and `publish` both propagate
/// upstream fetch failures visibly instead of silently using cached trunk.
#[test]
fn issue_06_preflight_and_ship_fail_visibly_when_upstream_fetch_fails() {
    let mut m = PrShippingMachine::new();
    commit_file(&mut m, "a.txt", "v1\n");
    let run = m.run.clone();

    // Prepare succeeds while remote is reachable.
    let draft = m.prepare(&run);

    // Make the bare remote unreachable by moving it aside.
    let moved = m.upstream.with_extension("git.offline");
    std::fs::rename(&m.upstream, &moved).unwrap();

    // 1. `publish` Phase 1 must fail visibly before pushing.
    assert!(
        m.try_ship(&run, &draft, false, true).is_err(),
        "ship must fail visibly when fetch fails"
    );
    assert!(
        m.forge.pulls().is_empty(),
        "no PR may open when upstream fetch fails"
    );

    // 2. `prepare_review` must also fail visibly.
    let prep_err = m.host().block_on(m.host().prepare_review(&run));
    assert!(
        prep_err.is_err(),
        "prepare must fail visibly when fetch fails"
    );

    // Restore remote for clean drop.
    std::fs::rename(&moved, &m.upstream).unwrap();
}

/// Issue #17: Lifecycle-scoped PR watcher keeps polling after CI goes idle,
/// backs off on transient errors without exiting, observes Closed -> Open
/// reopens, and resumes automatically after restart.
#[test]
fn issue_17_pr_watcher_survives_idle_transient_error_reopen_and_restart() {
    let mut m = PrShippingMachine::new();
    commit_file(&mut m, "a.txt", "v1\n");
    let run = m.run.clone();

    let shipped = m.prepare_and_ship(&run, false, true);
    let number = shipped.pull.number.get();

    // 1. Verify Closed -> Open reopen is observed by `refresh_review`.
    m.forge
        .set_pull_state("cfcosta/api", number, PullState::Closed);
    assert_eq!(m.refresh(&run).state, PrState::Closed);

    m.forge
        .set_pull_state("cfcosta/api", number, PullState::Open);
    let reopened_view = m.refresh(&run);
    assert!(matches!(reopened_view.state, PrState::Open { .. }));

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
                heiko_ui_state::update::HostUpdate::Review { run: r, review },
            ),
            _,
        )) = channels.updates_rx.try_recv()
            && r == run
            && let Some(pr) = review.pull()
            && matches!(
                pr.state,
                PrState::Open {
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
    commit_file(&mut m, "a.txt", "v1\n");
    let run = m.run.clone();
    let _ = m.prepare_and_ship(&run, false, true);

    // Rewrite the published commit in place using `jj describe @-` (preserves
    // change_id while changing commit_id!).
    let jj = std::env::var("HEIKO_TEST_JJ").unwrap_or_else(|_| "jj".into());
    let api_checkout = common::checkout(m.host(), "api");
    let workspaces = api_checkout.blocking().workspaces().unwrap();
    let ws = workspaces.first().expect("run workspace exists");
    let api_ws_dir = api_checkout.blocking().workspace_dir(ws);
    let head_before = api_checkout
        .blocking()
        .head(&heiko_vcs::Head::Run(run.clone()))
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
        .head(&heiko_vcs::Head::Run(run.clone()))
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

#[test]
fn issue_28_rejected_merge_can_resume_after_restart() {
    let mut m = PrShippingMachine::new();
    commit_file(&mut m, "a.txt", "a\n");
    let run = m.run.clone();
    let _ = m.prepare_and_ship(&run, false, true);
    m.forge.fail_next_merge_pull("cfcosta/api", "temporary 409");
    assert!(m.try_merge(&run).is_err());
    m.restart_and_restore();
    m.check_open();
    assert_eq!(m.try_merge(&run).unwrap().ending(), Some(Ending::Merged));
    let host = m.host();
    assert_eq!(
        host.block_on(host.ending_of(&run)).unwrap(),
        Some(Ending::Merged)
    );
    assert_eq!(
        host.block_on(host.catalog()).repo("api").unwrap().open_prs,
        0
    );
    assert_eq!(
        common::checkout(host, "api").blocking().trunk().unwrap(),
        git(&m.upstream, &["rev-parse", "refs/heads/main"])
    );
}

#[test]
fn issue_29_draft_blocks_merge_before_any_forge_call() {
    let mut m = PrShippingMachine::new();
    commit_file(&mut m, "a.txt", "a\n");
    let run = m.run.clone();
    let shipped = m.prepare_and_ship(&run, false, true);
    let number = shipped.pull.number.get();
    m.forge
        .set_pull_state("cfcosta/api", number, PullState::Draft);
    let pr = m.refresh(&run);
    assert!(
        matches!(pr.state, PrState::Open { draft: true, .. })
            && !pr.ready_to_merge()
    );
    let before = m.forge.asked().len();
    assert!(m.try_merge(&run).is_err());
    assert_eq!(m.forge.asked().len(), before);
}

#[test]
fn manual_review_tracks_vcs_new_without_pushing() {
    use heiko_ui::host::HostOut;
    use heiko_ui_state::update::HostUpdate;

    let mut m = PrShippingMachine::new();
    let run = m.run.clone();
    commit_file(&mut m, "one.txt", "one\n");
    let pull = m.prepare_and_ship(&run, false, false);
    m.restart_and_restore();
    let (host, mut channels) = m.host.take().unwrap().drive(m.events);
    let mut await_revision = |expected: &str| {
        host.block_on(async {
            tokio::time::timeout(Duration::from_secs(10), async {
                while let Some((event, _guard)) =
                    channels.updates_rx.recv().await
                {
                    if let HostOut::Update(HostUpdate::Revision {
                        run: id,
                        revision: Some(head),
                    }) = event
                        && id == run
                        && head == expected
                    {
                        return;
                    }
                }
                panic!("driver closed before the revision arrived");
            })
            .await
            .expect("review should receive the current local revision");
        });
    };
    // Consume the startup refresh before advancing the head.
    await_revision(&pull.revision);
    let _ = m.llm.clone()
        .turn(|t| t.tool_call("write", serde_json::json!({
            "path": "two.txt", "content": "two\n"
        })))
        .turn(|t| t.tool_call("codemode", serde_json::json!({
            "code": "tools.vcs_describe({message='Add two'})\nreturn tools.vcs_new({})"
        })))
        .turn(|t| t.text("Ready for review."));
    host.block_on(host.resume(&run, "add two", &ModelChoice::default()))
        .unwrap();
    wait_until_done(&host, &run);
    let head = host.block_on(host.revision(&run)).unwrap().unwrap();
    assert_ne!(head, pull.revision);
    await_revision(&head);
    assert_eq!(bare_branch(&m.upstream, &pull.proposal.branch), pull.head);
    channels.closed.cancel();
    host.detach();
}

/// Issue #33: Keep-pushing triggers on post-`RunEnd` `commit_pending` commits
/// via `on_commit` and surfaces failed automatic pushes on the PR state.
#[test]
fn issue_33_keep_pushing_triggers_after_finish_commit_and_surfaces_failure() {
    let mut m = PrShippingMachine::new();
    commit_file(&mut m, "a1.txt", "v1\n");
    let run = m.run.clone();

    let shipped = m.prepare_and_ship(&run, false, true);
    let branch = shipped.proposal.branch.clone();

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
                    "path": "pending_finish.txt",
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
        let head = bare_branch(&m.upstream, &branch);
        if bare_has(&m.upstream, &head, "pending_finish.txt") {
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
    let _ = push_external_commit(&m.upstream, &branch, "conflict.txt", "c\n");
    let _ = m
        .llm
        .clone()
        .turn(|t| {
            t.tool_call(
                "write",
                serde_json::json!({
                    "path": "after_ext.txt",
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
                heiko_ui_state::update::HostUpdate::Review { run: r, review },
            ),
            _,
        )) = channels.updates_rx.try_recv()
            && r == run
            && review.pull().is_some_and(|pr| {
                matches!(
                    pr.state,
                    PrState::Open {
                        push_error: Some(_),
                        ..
                    }
                )
            })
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

#[test]
fn issue_37_stale_draft_rejected_when_the_head_changes() {
    let mut m = PrShippingMachine::new();
    commit_file(&mut m, "a1.txt", "v1\n");
    let run = m.run.clone();

    // Prepare draft when only `api` has a1.txt.
    let draft = m.prepare(&run);
    assert!(matches!(draft, ChangeReview::Draft(_)));

    // 1. Add a commit to the existing target (`api`) while draft is open.
    commit_file(&mut m, "a2.txt", "v2\n");
    assert!(
        m.try_ship(&run, &draft, false, true).is_err(),
        "stale draft after new commit must be rejected"
    );
    assert!(m.forge.pulls().is_empty());

    let fresh = m.prepare(&run);
    m.try_ship(&run, &fresh, false, true).unwrap();
    m.check_open();
}

/// Issue #48: When a GitHub-backed repository has no base branch on the remote
/// (unborn/empty repo or deleted base branch), both `prepare_review` and
/// `publish` refuse with an actionable error BEFORE pushing any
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

    let owner = heiko_ui_plugin::OwnerId::Personal;
    let repo = host
        .block_on(host.clone_from_forge("cfcosta/empty"))
        .unwrap();
    let run = host
        .block_on(host.start_scoped(
            "init work",
            &ModelChoice::default(),
            &owner,
            Some(&repo.id),
            None,
        ))
        .unwrap();
    finish_run(&host, &mut events, &run.id);

    queue_repo_commit(&llm, "init.txt", "hi\n", "feat: initial file".into());
    resume_and_finish(&host, &mut events, &run.id, "add file");

    // 1. `prepare_review` must refuse with an actionable error.
    let err = host.block_on(host.prepare_review(&run.id)).unwrap_err();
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

/// Issue #50: A stale `refresh_review` response held across a
/// successful `push_later_commits` (or `merge_pull_request`) must be
/// discarded without moving the stored head SHA backwards or reopening Merged.
#[test]
fn issue_50_stale_status_refresh_does_not_overwrite_push_cursor_or_reopen_merged()
 {
    let mut m = PrShippingMachine::new();
    commit_file(&mut m, "a1.txt", "v1\n");
    let run = m.run.clone();
    let _ = m.prepare_and_ship(&run, false, true);

    // Commit a follow-up locally so `push_later_commits` has work to push.
    commit_file(&mut m, "a2.txt", "v2\n");

    let host = Arc::new(m.host.take().unwrap());
    let (entered, release) = m.forge.hold_next_pull_status();

    // Start `refresh_review` in the background; it reads the OLD SHA
    // and then pauses at `release`.
    let host_refresh = host.clone();
    let run_refresh = run.clone();
    let refresh_task = host
        .spawn(async move |_| host_refresh.refresh_review(&run_refresh).await);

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
    let target = host.review(&run).unwrap().pull().unwrap().target();
    let merged = host
        .block_on(host.merge_pull_request(&run, &target, MergeMethod::Squash))
        .unwrap();
    assert_eq!(merged.ending(), Some(Ending::Merged));
    assert_eq!(
        host.block_on(host.ending_of(&run)).unwrap(),
        Some(Ending::Merged)
    );
}

#[test]
fn restart_confirms_a_lost_merge_without_sending_it_again() {
    let mut m = PrShippingMachine::new();
    commit_file(&mut m, "one.txt", "v1\n");
    let run = m.run.clone();
    m.prepare_and_ship(&run, false, false);
    m.forge.lose_next_merge_and_status();
    assert!(
        m.try_merge(&run)
            .unwrap_err()
            .to_string()
            .contains("offline during confirmation")
    );
    m.restart_and_restore();
    assert_eq!(m.try_merge(&run).unwrap().ending(), Some(Ending::Merged));
    assert_eq!(
        m.forge
            .asked()
            .iter()
            .filter(|q| q.starts_with("merge_pull "))
            .count(),
        1
    );
    m.restart_and_restore();
    assert!(!m.host().block_on(m.host().wakeable(&run)).unwrap());
}

#[test]
fn a_changed_base_invalidates_the_review_even_when_the_local_head_is_stable() {
    let mut m = PrShippingMachine::new();
    commit_file(&mut m, "one.txt", "v1\n");
    let run = m.run.clone();
    let draft = m.prepare(&run);
    push_external_commit(&m.upstream, "main", "upstream.txt", "upstream\n");
    let error = m.try_ship(&run, &draft, false, true).unwrap_err();
    assert!(error.to_string().contains("base changed"), "{error:#}");
    assert!(m.forge.pulls().is_empty());
    assert!(
        git(
            &m.upstream,
            &[
                "for-each-ref",
                &format!("refs/heads/{}", draft.proposal().unwrap().branch)
            ]
        )
        .is_empty()
    );
    let fresh = m.prepare(&run);
    m.try_ship(&run, &fresh, false, true).unwrap();
    assert!(bare_has(
        &m.upstream,
        &bare_branch(&m.upstream, &fresh.proposal().unwrap().branch),
        "upstream.txt"
    ));
}

#[test]
fn a_follow_up_push_never_inherits_validation_of_the_old_head() {
    let mut m = PrShippingMachine::new();
    commit_file(&mut m, "one.txt", "v1\n");
    let run = m.run.clone();
    let original = m.prepare_and_ship(&run, false, true);
    assert!(matches!(
        original.state,
        PrState::Open {
            checks_on: None,
            ..
        }
    ));
    let checked = m.refresh(&run);
    assert!(checked.ready_to_merge());
    commit_file(&mut m, "two.txt", "v2\n");
    assert!(
        m.host()
            .block_on(m.host().push_later_commits(&run))
            .unwrap()
    );
    let (_, pending) = m.restart_and_restore().pop().unwrap();
    let pending = pending.pull().unwrap();
    assert_ne!(pending.pushed, checked.pushed);
    assert!(
        matches!(&pending.state,PrState::Open{checks_on:Some(old),..} if old==&checked.pushed)
    );
    assert_ne!(pending.revision, checked.revision);
    assert_eq!(pending.proposal.revision, checked.proposal.revision);
    assert!(!pending.ready_to_merge());
    assert!(m.refresh(&run).ready_to_merge());
}

#[test]
fn failing_checks_after_the_last_poll_block_merge() {
    let mut m = PrShippingMachine::new();
    commit_file(&mut m, "one.txt", "v1\n");
    let run = m.run.clone();
    let pr = m.prepare_and_ship(&run, false, false);
    let number = pr.pull.number.get();
    assert!(m.refresh(&run).ready_to_merge());
    m.forge
        .set_pull_checks("cfcosta/api", number, ForgeChecks::Failed);
    assert!(m.try_merge(&run).is_err());
    assert!(!m.forge.asked().iter().any(|q| q.starts_with("merge_pull ")));
    let (_, failed) = m.restart_and_restore().pop().unwrap();
    assert!(!failed.pull().unwrap().ready_to_merge());
    m.check_open();
}

#[test]
fn a_bookmark_written_before_interruption_cannot_move_to_a_new_revision() {
    let mut m = PrShippingMachine::fixture(Destination::Local);
    commit_file(&mut m, "one.txt", "one\n");
    let run = m.run.clone();
    let draft = m.prepare(&run);
    let ChangeReview::Local(local) = &draft else {
        panic!("expected a bookmark")
    };
    let original = &local.revision;
    m.checkout()
        .blocking()
        .record_bookmark(&run, original)
        .unwrap();
    m.restart_and_restore();
    commit_file(&mut m, "two.txt", "two\n");
    assert!(m.try_ship(&run, &draft, false, false).is_err());
    let changed = m.prepare(&run);
    assert_ne!(draft.revision(), changed.revision());
    let error = m.try_ship(&run, &changed, false, false).unwrap_err();
    assert!(error.to_string().contains("already exists"), "{error:#}");
    assert_eq!(bare_branch(&m.upstream, &local.bookmark), *original);
    assert!(m.host().block_on(m.host().wakeable(&run)).unwrap());
}

#[test]
fn a_git_branch_created_after_review_is_never_overwritten() {
    let mut m = PrShippingMachine::fixture(Destination::Local);
    commit_file(&mut m, "new.txt", "work\n");
    let run = m.run.clone();
    let draft = m.prepare(&run);
    let checkout = m.checkout();
    let ChangeReview::Local(local) = &draft else {
        panic!("expected a bookmark")
    };
    git(&m.upstream, &["branch", &local.bookmark, "HEAD"]);
    let user_commit = bare_branch(&m.upstream, &local.bookmark);
    assert_ne!(local.revision, user_commit);
    let result = checkout.blocking().record_bookmark(&run, &local.revision);
    assert_eq!(bare_branch(&m.upstream, &local.bookmark), user_commit);
    let error = result.unwrap_err();
    assert!(error.to_string().contains("already exists"), "{error:#}");
    assert!(m.try_ship(&run, &draft, false, false).is_err());
    assert_eq!(bare_branch(&m.upstream, &local.bookmark), user_commit);
    assert!(m.host().block_on(m.host().wakeable(&run)).unwrap());
}

#[test]
fn a_replacement_draft_invalidates_the_original_even_on_the_same_revision() {
    let mut m = PrShippingMachine::new();
    commit_file(&mut m, "one.txt", "review this\n");
    let run = m.run.clone();
    let first = m.prepare(&run);
    let second = m.prepare(&run);
    assert_ne!(first.id(), second.id());
    assert_eq!(first.revision(), second.revision());
    let before = m.forge.asked();
    let error = m.try_ship(&run, &first, false, false).unwrap_err();
    assert!(error.to_string().contains("no longer current"), "{error:#}");
    assert_eq!(m.forge.asked(), before);
    assert!(m.forge.pulls().is_empty());
    assert_eq!(
        m.try_ship(&run, &second, false, true).unwrap().id(),
        second.id()
    );
}

#[test]
fn preparing_a_restored_checkout_publishes_its_revision_without_a_new_turn() {
    use heiko_ui::host::HostOut;
    use heiko_ui_state::{
        update::HostUpdate,
        workspace::{HostCommand, WorkspaceEvent},
    };
    let mut m = PrShippingMachine::fixture(Destination::Local);
    commit_file(&mut m, "prior.txt", "existing change\n");
    assert!(m.restart_and_restore().is_empty());
    let run = m.run.clone();
    let (host, mut channels) = m.host.take().unwrap().drive(m.events);
    host.block_on(async {
        tokio::time::timeout(Duration::from_secs(10), async {
            let mut revision = None;
            let mut reviewed = None;
            while let Some((event, _guard)) = channels.updates_rx.recv().await {
                let HostOut::Update(update) = event else {
                    continue;
                };
                match update {
                    HostUpdate::History(_) => {
                        channels.events_tx.send(WorkspaceEvent::Command(
                            HostCommand::PrepareReview { run: run.clone() },
                        ))
                    }
                    HostUpdate::Review { run: id, review } if id == run => {
                        let ChangeReview::Local(local) = *review else {
                            panic!("expected a local review")
                        };
                        reviewed = Some(local.revision);
                    }
                    HostUpdate::Revision {
                        run: id,
                        revision: head,
                    } if id == run => revision = head,
                    HostUpdate::ShipFailed { error, .. } => panic!("{error}"),
                    _ => {}
                }
                if let (Some(head), Some(draft)) = (&revision, &reviewed) {
                    assert_eq!(head, draft);
                    return;
                }
            }
            panic!("the driver closed without a review");
        })
        .await
        .expect("both the review and its local revision");
    });
    channels.closed.cancel();
    host.detach();
}

#[test]
fn restart_delivers_a_saved_bookmark_once_after_a_crash_before_tracker_update()
{
    use heiko_ui_plugin::points::ISSUES;
    use heiko_ui_state::update::HostUpdate;
    let mut m = PrShippingMachine::fixture(Destination::Local);
    let run = m.run.clone();
    let _ = m
        .llm
        .clone()
        .turn(|t| {
            t.tool_call(
                "codemode",
                common::script_call(
                    "issue_open",
                    &serde_json::json!({"title":"Capture the local change"}),
                ),
            )
        })
        .turn(|t| t.text("Issue recorded."));
    m.resume(&run, "record an issue");
    commit_file(&mut m, "notes.txt", "saved\n");
    let issue = m
        .host()
        .block_on(m.host().issue_head_of(&run))
        .unwrap()
        .unwrap();
    let moves = |host: &Host| {
        let mut state = heiko_ui_rune::RuneShellState::new(1440.);
        state.apply_host_update(
            &HostUpdate::Catalog(Box::new(host.block_on(host.catalog()))),
            0,
        );
        heiko_ui_rune::plugins::contributions_by(
            &state,
            ISSUES,
            &heiko_ui_plugin::OwnerId::Personal,
        )
        .into_iter()
        .flat_map(|(_, book)| book.moves)
        .filter(|mv| mv.issue == issue.id && mv.to == "done")
        .collect::<Vec<_>>()
    };
    let ChangeReview::Local(local) = m.prepare(&run) else {
        panic!("expected a local review")
    };
    assert!(moves(m.host()).is_empty());
    // Stop exactly after the bookmark and publication are durable. No
    // tracker hook has run for this result.
    m.checkout()
        .blocking()
        .record_bookmark(&run, &local.revision)
        .unwrap();
    m.host.take();
    runtime().block_on(async {
        let store = heiko_store_sqlite::open(m.data.path().join("runs.db"))
            .await
            .unwrap();
        let saved = serde_json::json!({"phase":"bookmarked","data":local});
        store
            .set_publication(&run.0, &saved.to_string())
            .await
            .unwrap();
    });
    let restored = m.restart_and_restore();
    assert_eq!(restored[0].1.ending(), Some(Ending::Bookmarked));
    let once = moves(m.host());
    assert_eq!(once.len(), 1);
    assert_eq!(once[0].title, "Bookmark saved in notes");
    m.restart_and_restore();
    assert_eq!(moves(m.host()), once);
}

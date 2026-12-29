//! GitHub reads, publication and merge each require their own grant.
use std::{sync::Arc, time::Duration};

use heiko_ui_plugin::{
    agents::{
        github::{Caller, Kind, Read},
        work::RepositoryPermission,
    },
    forge::{Checks, Forge, OpenPull, PullState, ReviewDecision},
};

use super::*;
use crate::common::{
    checkout,
    forge::{FakeForge, bare_branch, bare_has, make_bare},
    vcs_commit,
};

pub(super) const REPO_NAME: &str = "acme/widgets";

pub(super) fn remote_repo(
    remote: &std::path::Path,
) -> (std::path::PathBuf, Arc<FakeForge>) {
    let bare = make_bare(remote, REPO_NAME, "README.md", "initial");
    let url = format!("file://{}", remote.display());
    (bare, Arc::new(FakeForge::at(url).signed_in("owner")))
}

fn set_read(host: &Host, agent: AgentId, allow: bool) {
    let reads = host.block_on(host.catalog()).github_reads;
    let change = reads.toggle(agent, REPO_NAME.parse().unwrap());
    assert_eq!(change.allows(), allow);
    host.block_on(host.set_agent_repository(change)).unwrap();
}

pub(super) fn set_grant(
    host: &Host,
    repo: &heiko_ui_state::catalog::Repo,
    agent: AgentId,
    permission: RepositoryPermission,
    allow: bool,
) {
    let catalog = host.block_on(host.catalog());
    let access = catalog
        .repo(&repo.name)
        .unwrap()
        .agent_access
        .as_ref()
        .unwrap();
    host.block_on(host.set_agent_repository(
        access.change(&repo.id, agent, permission, allow),
    ))
    .unwrap();
}

mod requests;

#[test]
fn github_reads_require_the_same_grant_from_dispatch_to_delivery() {
    let data = tempfile::tempdir().unwrap();
    let remote = tempfile::tempdir().unwrap();
    let (bare, forge) = remote_repo(remote.path());
    let model = ScriptedModel::new();
    let (host, events) = reopen(data.path(), model.clone());
    let host = host.with_forge(forge.clone());
    assert!(host.block_on(host.catalog()).repos.is_empty());
    let milo = register(&host, "milo");
    let atlas = register(&host, "atlas");
    let opened = host
        .block_on(forge.open_pull(OpenPull {
            repo: REPO_NAME.to_owned(),
            title: "Index".into(),
            body: String::new(),
            head: heiko_testing::git::git(
                &bare,
                &["symbolic-ref", "--short", "HEAD"],
            ),
            expected_head: heiko_testing::git::git(
                &bare,
                &["rev-parse", "HEAD"],
            ),
            base: "base".into(),
            draft: false,
            reviewers: vec![],
        }))
        .unwrap();
    let code = r#"
        local access = tools.agent_repositories({})
        assert(#access.github == 1 and #access.repositories == 0)
        local repo = access.github[1]
        assert(repo == "acme/widgets")
        local issue = tools.github_issue({repo=repo, number=8})
        assert(issue.title == "Issue #8 in acme/widgets" and issue.state == "open")
        local pr = tools.github_pull({repo=repo, number=PULL_NUMBER})
        assert(pr.checks == "passed" and pr.mergeable and #pr.head_sha == 40)
        assert(not pcall(tools.github_pull, {repo="other/widgets",number=PULL_NUMBER}))
        local example = tools.skill_example({name="heiko-agents",example="pr-checks"})
        local draft = tools.workspace_read({})
        draft.files = example.files
        local report = tools.program_test(tools.workspace_save(draft).revision)
        assert(#report.tests == 2)
        return "read without a checkout"
    "#.replace("PULL_NUMBER", &opened.number.to_string());
    let model = model
        .turn(|t| t.tool_call("codemode", json!({"code":code})))
        .turn(|t| t.text("Checks passed"));
    let (host, channels) = host.drive(events);
    let grant = |allow| set_read(&host, milo, allow);
    let chats = host.conversations();
    let pull = Read {
        repo: REPO_NAME.parse().unwrap(),
        kind: Kind::Pull,
        number: opened.number.get().try_into().unwrap(),
    };
    let read = |caller| host.block_on(chats.github(caller, pull.clone()));
    let program = Caller::Program(milo);
    let before = forge.asked();
    assert!(read(program.clone()).is_err());
    grant(true);
    assert!(read(Caller::Program(atlas)).is_err());
    assert_eq!(forge.asked(), before);
    say(&host, milo, "Check the pull request");
    let inbox = host.block_on(host.history()).unwrap().remove(0).id;
    wait_until_done(&host, &inbox);
    assert_tools_succeeded(&model, "read without a checkout");
    model.assert_exhausted();
    assert!(
        read(Caller::Inbox {
            agent: milo,
            run: inbox
        })
        .is_err()
    );
    assert_eq!(read(program.clone()).unwrap()["checks"], "passed");
    forge.fail_next_pull_status(REPO_NAME, "error with secret information");
    let problem = read(program.clone()).unwrap_err();
    assert!(!format!("{problem:#}").contains("secret information"));

    // Revoking and restoring access must not deliver a result to a new grant.
    let (started, release) = forge.hold_next_pull_status();
    let pending = host.spawn(|host| async move {
        host.conversations().github(program, pull).await
    });
    host.block_on(async {
        tokio::time::timeout(Duration::from_secs(10), started.notified())
            .await
            .unwrap();
    });
    grant(false);
    grant(true);
    release.notify_one();
    let error = host.block_on(pending).unwrap().unwrap_err();
    assert!(error.to_string().contains("changed"), "{error}");
    channels.closed.cancel();
    drop(channels);
    host.detach();
}

#[test]
fn an_inbox_needs_separate_permission_to_publish_and_merge_its_change() {
    use RepositoryPermission::{Checkout, GithubMerge, GithubPublish};

    let data = tempfile::tempdir().unwrap();
    let remote = tempfile::tempdir().unwrap();
    let (bare, forge) = remote_repo(remote.path());
    let initial = bare_branch(&bare, "main");
    let start = r#"
        local repo = tools.agent_repositories({}).repositories[1]
        local issue = tools.issue_create({title="Add a report"}).issue
        return tools.agent_change({issue=issue.id, repository=repo.id})
    "#;
    let model = ScriptedModel::new()
        .turn(|t| t.tool_call("codemode", json!({"code": start})))
        // The Inbox and its new checkout may finish in either order.
        .turn(|t| t.text("Ready"))
        .turn(|t| t.text("Ready"))
        .turn(|t| t.tool_call("write", super::super::write_x("report.txt")))
        .turn(|t| t.tool_call("codemode", vcs_commit("docs: add report")))
        .turn(|t| t.text("Committed"));
    let (host, events) = reopen(data.path(), model.clone());
    let host = host.with_forge(forge.clone());
    let repo = host.block_on(host.clone_from_forge(REPO_NAME)).unwrap();
    let milo = register(&host, "milo");
    let (host, channels) = host.drive(events);
    let grant =
        |permission, allow| set_grant(&host, &repo, milo, permission, allow);
    grant(Checkout, true);
    set_read(&host, milo, true);
    say(&host, milo, "Start a report");
    let finished = |in_checkout| {
        let history = host.block_on(host.history()).unwrap();
        let row = history
            .into_iter()
            .find(|r| r.checkout.is_some() == in_checkout)
            .unwrap();
        wait_until_done(&host, &row.id);
        row.id
    };
    let inbox = finished(false);
    let change = finished(true);
    host.block_on(host.resume(
        &change,
        "Commit the report",
        &ModelChoice::default(),
    ))
    .unwrap();
    wait_until_done(&host, &change);
    model.assert_exhausted();
    let assignment =
        || host.block_on(host.issue_head_of(&change)).unwrap().unwrap();
    let issue = assignment().id;

    let ask = |step: &str, script: &str| {
        let code = format!(
            r#"
            local access = tools.agent_repositories({{}})
            local rights = access.repositories[1]
            local work = {{issue="{issue}", repo="{REPO_NAME}"}}
            {script}
            return "verified {step}"
        "#
        );
        let model = model
            .clone()
            .turn(|t| t.tool_call("codemode", json!({"code": code})))
            .turn(|t| t.text("Done"));
        say(&host, milo, step);
        wait_until_done(&host, &inbox);
        assert_tools_succeeded(&model, &format!("verified {step}"));
        model.assert_exhausted();
    };
    ask(
        "Check access",
        r#"
        assert(#access.github == 1 and rights.publish == false and rights.merge == false)
        assert(not pcall(tools.github_prepare_pull, work))
    "#,
    );
    assert!(host.review(&change).is_none());
    assert!(forge.pulls().is_empty());

    set_read(&host, milo, false);
    grant(GithubPublish, true);
    forge.lose_next_open_reply();
    ask(
        "Publish",
        r#"
        assert(#access.github == 0 and rights.publish and not rights.merge)
        local function open(draft)
            return tools.github_open_pull({issue=work.issue, repo=work.repo, proposal=draft.proposal})
        end
        local stale = tools.github_prepare_pull(work)
        local draft = tools.github_prepare_pull(work)
        assert(draft.repo == work.repo and draft.base == "main" and #draft.revision > 0)
        assert(not pcall(open, stale))
        assert(not pcall(open, draft))
        local pending = tools.github_prepare_pull(work)
        assert(pending.proposal == draft.proposal and pending.revision == draft.revision)
        local pr = open(pending)
        assert(pr.repo == work.repo and pr.number > 0 and #pr.head_sha == 40)
        local retry = open(draft)
        assert(retry.number == pr.number and retry.head_sha == pr.head_sha and retry.url == pr.url)
    "#,
    );
    let pulls = forge.pulls();
    assert_eq!(pulls.len(), 1);
    let head = bare_branch(&bare, &pulls[0].head);
    assert!(bare_has(&bare, &head, "report.txt"));
    let number = forge.pull_records()[0].1;
    let merge = format!(
        r#"
        local target = {{issue=work.issue, repo=work.repo, number={number}, head_sha="{head}"}}
    "#
    );
    let denied =
        format!("{merge} assert(not pcall(tools.github_merge_pull, target))");
    forge.set_pull_review(REPO_NAME, number, ReviewDecision::Approved);
    ask("Merge without permission", &denied);
    grant(GithubMerge, true);
    forge.set_pull_review(REPO_NAME, number, ReviewDecision::None);
    ask("Merge without a review", &denied);
    forge.set_pull_review(REPO_NAME, number, ReviewDecision::ChangesRequested);
    ask("Merge despite requested changes", &denied);
    forge.set_pull_review(REPO_NAME, number, ReviewDecision::Approved);
    forge.set_pull_checks(REPO_NAME, number, Checks::Failed);
    ask("Merge with broken checks", &denied);

    // Even a complete approval for the exact head cannot survive a
    // permission being removed and reissued while the check is in flight.
    forge.set_pull_checks(REPO_NAME, number, Checks::Passed);
    let (checked, resume) = forge.hold_agent_review();
    std::thread::scope(|threads| {
        threads.spawn(|| {
            host.block_on(async {
                tokio::time::timeout(
                    Duration::from_secs(10),
                    checked.notified(),
                )
                .await
                .unwrap();
            });
            grant(GithubMerge, false);
            grant(GithubMerge, true);
            resume.notify_one();
        });
        ask("Merge while access changes", &denied);
    });
    assert_eq!(bare_branch(&bare, "main"), initial);
    assert!(
        !forge
            .asked()
            .iter()
            .any(|call| call.starts_with("merge_pull "))
    );

    ask(
        "Merge",
        &format!(
            r#"{merge}
        assert(rights.merge)
        local mismatch = table.clone(target)
        mismatch.number = target.number + 1
        assert(not pcall(tools.github_merge_pull, mismatch))
        mismatch.number, mismatch.head_sha = target.number, "{initial}"
        assert(not pcall(tools.github_merge_pull, mismatch))
        local result = tools.github_merge_pull(target)
        assert(result.state == "merged" and result.number == target.number)
        assert(tools.github_merge_pull(target).state == "merged")
    "#
        ),
    );
    assert_eq!(
        forge.pull_records(),
        [(REPO_NAME.to_owned(), number, PullState::Merged)]
    );
    assert_eq!(bare_branch(&bare, "main"), head);
    let local = checkout(&host, &repo.name);
    assert_eq!(local.blocking().trunk().unwrap(), head);
    assert_eq!(assignment().column, "done");
    grant(Checkout, false);
    grant(Checkout, true);
    ask("Retry with a different checkout grant", &denied);
    let calls = forge.asked();
    let merges = calls
        .iter()
        .filter(|call| call.starts_with("merge_pull "))
        .collect::<Vec<_>>();
    assert_eq!(
        merges,
        [&format!("merge_pull {REPO_NAME} #{number} squash")]
    );
    channels.closed.cancel();
    drop(channels);
    host.detach();
}

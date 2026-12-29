//! The same grant gates an Inbox tool, program preflight and live reads.
use std::{sync::Arc, time::Duration};

use heiko_ui_plugin::{
    agents::{
        github::{Caller, Kind, Read},
        work::{RepositoryGrant, RepositoryPermission},
    },
    forge::{Forge, OpenPull},
};

use super::*;
use crate::common::forge::{FakeForge, make_bare};

const REPO_NAME: &str = "acme/widgets";

#[test]
fn github_reads_require_the_same_grant_from_dispatch_to_delivery() {
    let data = tempfile::tempdir().unwrap();
    let remote = tempfile::tempdir().unwrap();
    let bare = make_bare(remote.path(), REPO_NAME, "README.md", "initial");
    let forge = Arc::new(
        FakeForge::at(format!("file://{}", remote.path().display()))
            .signed_in("owner"),
    );
    let model = ScriptedModel::new();
    let (host, events) = reopen(data.path(), model.clone());
    let host = host.with_forge(forge.clone());
    let repo = host.block_on(host.clone_from_forge(REPO_NAME)).unwrap();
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
        local report = tools.program_test(example)
        assert(#report.tests == 2)
        return "read without a checkout"
    "#.replace("PULL_NUMBER", &opened.number.to_string());
    let model = model
        .turn(|t| t.tool_call("codemode", json!({"code":code})))
        .turn(|t| t.text("Checks passed"));
    let (host, channels) = host.drive(events);
    let grant = |allow| {
        let catalog = host.block_on(host.catalog());
        let access = catalog
            .repo(&repo.name)
            .unwrap()
            .agent_access
            .as_ref()
            .unwrap();
        host.block_on(host.set_agent_repository(RepositoryGrant {
            permission: RepositoryPermission::GithubRead,
            agent: milo,
            repo: repo.id.clone(),
            allow,
            version: access.github_choice(&repo.id, REPO_NAME, milo).version,
        }))
        .unwrap();
    };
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

//! Inbox work enters an independent, issue-linked checkout.
use heiko_ai::message::Message;
use heiko_ui_plugin::agents::work::{
    Checkout,
    CheckoutResult,
    CheckoutStatus,
    RepositoryGrant,
    RepositoryPermission,
};

use super::*;

fn assert_tools_succeeded(model: &ScriptedModel, expected: &str) {
    let mut found = false;
    for request in model.requests() {
        for message in &request.transcript {
            if let Message::ToolResult(result) = message {
                assert!(!result.is_error, "{:?}", result.content);
                found |= format!("{:?}", result.content).contains(expected);
            }
        }
    }
    assert!(found, "missing tool result {expected}");
}

#[test]
fn an_inbox_can_start_exactly_one_change_for_a_ready_issue() {
    let data = tempfile::tempdir().unwrap();
    let model = ScriptedModel::new()
        .turn(|t| t.tool_call("codemode", json!({"code": r#"
            local repos = tools.agent_repositories({}).repositories
            assert(#repos == 1)
            local work = tools.issue_create({title="Build report", criteria={"Writes report.txt"}}).issue
            local ready = tools.issue_ready({}).ready
            assert(#ready == 1 and ready[1].id == work.id)
            local blocked = tools.issue_create({title="Second step", blocked_by={work.id}}).issue
            assert(not pcall(tools.agent_change, {issue = blocked.id, repository = repos[1].id}))
            assert(not pcall(tools.agent_change, {issue = work.id, repository = "absent"}))
            local request = {issue = work.id, repository = repos[1].id}
            local started = tools.agent_change(request)
            assert(started.issue == work.id and started.repository == repos[1].id)
            assert(tools.agent_change(request).run == started.run)
            return "started once " .. started.run
        "#})))
        // The Inbox and the new checkout can finish in either order.
        .turn(|t| t.text("done"))
        .turn(|t| t.text("done"));
    let (milo, inbox, work) = {
        let (host, events) = reopen(data.path(), model.clone());
        let host = host
            .with_repository(REPO, jj_repo(fresh_checkout()))
            .unwrap();
        let milo = register(&host, "milo");
        let catalog = host.block_on(host.catalog());
        let repo = catalog.repo(REPO).unwrap();
        let access = repo.agent_access.as_ref().unwrap();
        host.block_on(host.set_agent_repository(RepositoryGrant {
            permission: RepositoryPermission::Checkout,
            agent: milo,
            repo: repo.id.clone(),
            allow: true,
            version: access.choice(&repo.id, &repo.name, milo).version,
        }))
        .unwrap();
        let (host, channels) = host.drive(events);
        say(&host, milo, "Start a report");
        let inbox = host
            .block_on(host.history())
            .unwrap()
            .into_iter()
            .find(|r| r.checkout.is_none())
            .unwrap()
            .id;
        wait_until_done(&host, &inbox);
        assert_tools_succeeded(&model, "started once");
        let history = host.block_on(host.history()).unwrap();
        assert_eq!(history.len(), 2);
        let change = history.iter().find(|run| run.checkout.is_some()).unwrap();
        assert_eq!(change.owner, milo.scope());
        assert_eq!(change.checkout.as_ref(), Some(&repo.id));
        wait_until_done(&host, &change.id);
        let issue = host
            .block_on(host.issue_head_of(&change.id))
            .unwrap()
            .unwrap();
        assert_eq!(issue.title, "Build report");
        assert!(host.block_on(host.issue_head_of(&inbox)).unwrap().is_none());
        channels.closed.cancel();
        drop(channels);
        host.detach();
        let work = Checkout {
            via: None,
            run: change.id.clone(),
            issue: issue.id.try_into().unwrap(),
            repository: repo.id.clone(),
        };
        (milo, inbox, work)
    };
    model.assert_exhausted();
    let model = ScriptedModel::new()
        .turn(|t| t.tool_call("codemode", json!({"code": format!(r#"
            local repo = tools.agent_repositories({{}}).repositories[1]
            local started = tools.agent_change({{issue = "{}", repository = repo.id}})
            return "recovered " .. started.run
        "#, work.issue.as_str())})))
        .turn(|t|t.text("recovered"))
        .turn(|t|t.tool_call("codemode", json!({"code": r#"
            local assigned = tools.issue_show({}).issue
            assert(assigned.title == "Build report" and assigned.criteria[1].text == "Writes report.txt")
            assert(not pcall(tools.agent_repositories, {}))
            return assigned.title
        "#})))
        .turn(|t|t.tool_call("write", super::super::write_x("report.txt")))
        .turn(|t|t.tool_call("codemode", crate::common::vcs_commit("docs: write report")))
        .turn(|t|t.text("committed"));
    let (host, events) = reopen(data.path(), model.clone());
    let other = register(&host, "atlas");
    let (host, channels) = host.drive(events);
    let chats = host.conversations();
    let status = |agent, watch: &Checkout| {
        host.block_on(chats.checkout_status(agent, watch))
    };
    let completed = |summary: &str| {
        CheckoutStatus::Finished(CheckoutResult::Completed {
            summary: summary.to_owned(),
        })
    };
    assert_eq!(status(milo, &work).unwrap(), completed("done"));
    assert_eq!(status(other, &work).unwrap(), CheckoutStatus::Absent);
    // A stale watch with a different run ID cannot collect the retry's result.
    let stale = Checkout {
        run: inbox.clone(),
        ..work.clone()
    };
    assert_eq!(status(milo, &stale).unwrap(), CheckoutStatus::Absent);
    let mut wrong_repo = work.clone();
    wrong_repo.repository.0.push_str("-other");
    assert!(status(milo, &wrong_repo).is_err());
    assert!(model.requests().is_empty());
    let change = work.run.clone();
    say(&host, milo, "Resume the report");
    wait_until_done(&host, &inbox);
    assert_tools_succeeded(&model, &format!("recovered {}", change.0));
    assert_eq!(host.block_on(host.history()).unwrap().len(), 2);
    host.block_on(host.resume(
        &change,
        "Write and commit it",
        &ModelChoice::default(),
    ))
    .unwrap();
    wait_until_done(&host, &change);
    assert_tools_succeeded(&model, "Build report");
    assert_eq!(status(milo, &work).unwrap(), completed("committed"));
    let dir = host.block_on(host.workspace(&change)).unwrap();
    assert_eq!(
        std::fs::read_to_string(dir.join("report.txt")).unwrap(),
        "x\n"
    );
    model.assert_exhausted();
    // Hold a new turn open until the host has reported its active state.
    let _pending = model
        .turn(|t| t.delay(std::time::Duration::from_secs(30)).text("late"));
    host.block_on(host.resume(&change, "Check again", &ModelChoice::default()))
        .unwrap();
    assert_eq!(status(milo, &work).unwrap(), CheckoutStatus::Running);
    host.cancel(&change);
    wait_until_done(&host, &change);
    assert_eq!(
        status(milo, &work).unwrap(),
        CheckoutStatus::Finished(CheckoutResult::Cancelled),
    );
    channels.closed.cancel();
    drop(channels);
    host.detach();
}

#[test]
fn a_known_repository_id_grants_nothing_to_an_inbox_or_direct_chat() {
    let home = tempfile::tempdir().unwrap();
    let model = ScriptedModel::new();
    let (host, events) = reopen(home.path(), model.clone());
    let host = host
        .with_repository(REPO, jj_repo(fresh_checkout()))
        .unwrap();
    let milo = register(&host, "milo");
    let catalog = host.block_on(host.catalog());
    let repo = catalog.repo(REPO).unwrap();
    let selected = repo
        .agent_access
        .as_ref()
        .unwrap()
        .choice(&repo.id, &repo.name, milo);
    let model = model
        .turn(|t| t.tool_call("codemode", json!({"code":format!(r#"
            assert(#tools.agent_repositories({{}}).repositories == 0)
            local issue = tools.issue_create({{title="Observe only"}}).issue
            assert(not pcall(tools.agent_change, {{issue=issue.id,repository="{}"}}))
            return "needs a grant"
        "#,repo.id)})))
        .turn(|t| t.text("No access"))
        .turn(|t| t.tool_call("codemode", json!({"code":format!(r#"
            assert(not pcall(tools.agent_repositories, {{}}))
            local issue = tools.issue_ready({{}}).ready[1]
            assert(not pcall(tools.agent_change, {{issue=issue.id,repository="{}"}}))
            return "needs the Inbox"
        "#,repo.id)})))
        .turn(|t| t.text("Direct chat"));
    let (host, channels) = host.drive(events);
    say(&host, milo, "Which repositories can you use?");
    let inbox = host.block_on(host.history()).unwrap().remove(0).id;
    wait_until_done(&host, &inbox);
    assert_tools_succeeded(&model, "needs a grant");
    host.block_on(host.set_agent_repository(RepositoryGrant {
        permission: RepositoryPermission::Checkout,
        agent: milo,
        repo: selected.id,
        version: selected.version,
        allow: true,
    }))
    .unwrap();
    let direct = host
        .block_on(host.start_as(
            "Look around",
            &ModelChoice::default(),
            milo,
            None,
            None,
        ))
        .unwrap();
    wait_until_done(&host, &direct.id);
    assert_tools_succeeded(&model, "needs the Inbox");
    let history = host.block_on(host.history()).unwrap();
    assert_eq!(history.len(), 2);
    assert!(history.iter().all(|row| row.checkout.is_none()));
    model.assert_exhausted();
    channels.closed.cancel();
    drop(channels);
    host.detach();
}

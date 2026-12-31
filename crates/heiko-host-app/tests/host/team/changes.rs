//! Inbox work enters an independent, issue-linked checkout.
use std::time::{Duration, Instant};

use heiko_agent::tool::RunId;
use heiko_agents::{AgentAction, DeliveryControl, Overview};
use heiko_ai::message::{InputSource, Message};
use heiko_ui_plugin::agents::work::{
    Checkout,
    CheckoutResult,
    CheckoutStatus,
    RepositoryPermission,
};

use super::*;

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
        github::set_grant(
            &host,
            repo,
            milo,
            RepositoryPermission::Checkout,
            true,
        );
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
        crate::common::host::close(host, channels);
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
            assert(not pcall(tools.agent_report, {kind="blocked",reason="a follow-up cannot report"}))
            return assigned.title
        "#})))
        // The change has a shell (ADR 0094), and its files are the person's.
        .turn(|t|t.tool_call("codemode", crate::common::script_call(
            "exec_command",
            &json!({"cmd": "echo shell-$((40+2)) && pwd > ran.txt && rm ran.txt"}),
        )))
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
    assert_tools_succeeded(&model, "shell-42");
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
    crate::common::host::close(host, channels);
}

#[test]
fn a_known_repository_id_grants_nothing_to_an_inbox() {
    let home = tempfile::tempdir().unwrap();
    let model = ScriptedModel::new();
    let (host, events) = reopen(home.path(), model.clone());
    let host = host
        .with_repository(REPO, jj_repo(fresh_checkout()))
        .unwrap();
    let milo = register(&host, "milo");
    let catalog = host.block_on(host.catalog());
    let repo = catalog.repo(REPO).unwrap();
    let model = model
        .turn(|t| t.tool_call("codemode", json!({"code":format!(r#"
            assert(#tools.agent_repositories({{}}).repositories == 0)
            local issue = tools.issue_create({{title="Observe only"}}).issue
            assert(not pcall(tools.agent_change, {{issue=issue.id,repository="{}"}}))
            return "needs a grant"
        "#,repo.id)})))
        .turn(|t|t.text("No access"));
    let (host, channels) = host.drive(events);
    say(&host, milo, "Which repositories can you use?");
    let inbox = host.block_on(host.history()).unwrap().remove(0).id;
    wait_until_done(&host, &inbox);
    assert_tools_succeeded(&model, "needs a grant");
    let history = host.block_on(host.history()).unwrap();
    assert_eq!(history.len(), 1);
    assert!(history.iter().all(|row| row.checkout.is_none()));
    model.assert_exhausted();
    crate::common::host::close(host, channels);
}

/// A committed report whose completion cannot wake the original Inbox
/// until delivery resumes. The last worker step may amend the checkout.
struct WaitingChange {
    data: tempfile::TempDir,
    milo: AgentId,
    inbox: RunId,
    change: RunId,
    issue: String,
}

fn reported_change(
    after_report: impl FnOnce(ScriptedModel) -> ScriptedModel,
) -> WaitingChange {
    use std::sync::{Arc, Mutex, mpsc};

    let data = tempfile::tempdir().unwrap();
    let (entered, started) = mpsc::channel();
    let (release, waiting) = mpsc::channel::<()>();
    let waiting = Arc::new(Mutex::new(waiting));
    let mut script = ScriptedModel::new().turn(|t| t.tool_call("codemode", json!({"code":r#"
        local repo = tools.agent_repositories({}).repositories[1]
        local issue = tools.issue_create({title="Create report.txt", criteria={"Content is x", "Ends with a newline"}}).issue
        assert(not pcall(tools.agent_report, {kind="blocked", reason="spoofed"}))
        local start = tools.agent_change({issue=issue.id, repository=repo.id})
        return "delegated " .. start.issue
    "#})));
    // The two sessions can ask for their next response in either order.
    for _ in 0..2 {
        let entered = entered.clone();
        let waiting = waiting.clone();
        script = script.turn_for(move |messages, t| match messages.last() {
            Some(Message::ToolResult(_)) => t.text("I started the report."),
            Some(Message::User(task)) => {
                assert!(task.content.text().contains("Ends with a newline"));
                entered.send(()).unwrap();
                tokio::task::block_in_place(|| {
                    waiting
                        .lock()
                        .unwrap()
                        .recv_timeout(Duration::from_secs(30))
                        .unwrap();
                });
                t.tool_call("write", super::super::write_x("report.txt"))
            }
            _ => panic!("expected the original checkout or the Inbox"),
        });
    }
    let script = script
        .turn_for(|messages,t| {
            let Some(Message::User(another)) = messages.last() else { panic!("expected another user request") };
            assert!(another.content.text().contains("still available"));
            t.text("Yes, I am available.")
        })
        .turn(|t| t.tool_call("codemode", json!({"code":r#"
            local candidate = {kind="candidate",summary="file",evidence={"content", "newline"}}
            assert(not pcall(tools.agent_report, candidate), "uncommitted edits cannot be submitted")
            return tools.vcs_commit({message="docs: write report"})
        "#})))
        .turn(|t|t.tool_call("codemode",json!({"code":r#"
            local issue = tools.issue_show({}).issue
            assert(not pcall(tools.agent_change_status,{issue=issue.id}))
            assert(not pcall(tools.agent_send,{to="milo",text="forged"}))
            assert(not pcall(tools.agent_report, {kind="candidate",summary="file",evidence={"incomplete"}}))
            local submitted = tools.agent_report({
                kind="candidate",summary="Created report.txt",evidence={"contains x","trailing newline present"}
            })
            assert(submitted.status=="submitted")
            return "candidate recorded"
        "#})));
    let script = after_report(script).turn(|t| t.text("Submitted for review."));

    let (milo, inbox, change, issue) = {
        let (host, events) = reopen(data.path(), script.clone());
        let host = host
            .with_repository(REPO, jj_repo(fresh_checkout()))
            .unwrap();
        let milo = register(&host, "milo");
        let catalog = host.block_on(host.catalog());
        let repo = catalog.repo(REPO).unwrap();
        github::set_grant(
            &host,
            repo,
            milo,
            RepositoryPermission::Checkout,
            true,
        );
        let (host, channels) = host.drive(events);
        say(
            &host,
            milo,
            "Create report.txt containing x followed by a newline.",
        );
        started.recv_timeout(Duration::from_secs(30)).unwrap();
        let runs = host.block_on(host.history()).unwrap();
        let inbox = runs
            .iter()
            .find(|r| r.checkout.is_none())
            .unwrap()
            .id
            .clone();
        let change = runs
            .iter()
            .find(|r| r.checkout.is_some())
            .unwrap()
            .id
            .clone();
        wait_until_done(&host, &inbox);
        assert_tools_succeeded(&script, "delegated ");
        say(&host, milo, "Are you still available?");
        wait_until_done(&host, &inbox);
        assert!(host.is_running(&change));
        let pause =
            AgentAction::Delivery(DeliveryControl::Pause).for_agent(milo);
        host.block_on(host.plugin_act(NAME, json!(pause))).unwrap();
        release.send(()).unwrap();
        wait_until_done(&host, &change);
        assert_tools_succeeded(&script, "candidate recorded");
        script.assert_exhausted();
        let issue = host
            .block_on(host.issue_head_of(&change))
            .unwrap()
            .unwrap()
            .id;
        crate::common::host::close(host, channels);
        (milo, inbox, change, issue)
    };

    WaitingChange {
        data,
        milo,
        inbox,
        change,
        issue,
    }
}

fn resume_delivery(
    host: &Host,
    milo: AgentId,
    inbox: &RunId,
    reviewer: &ScriptedModel,
) {
    let immediate = json!({"act":"for","agent":milo,"operation":{"configure":{"field":"window_secs","value":0}}});
    host.block_on(host.plugin_act(NAME, immediate)).unwrap();
    let resume = AgentAction::Delivery(DeliveryControl::Resume).for_agent(milo);
    host.block_on(host.plugin_act(NAME, json!(resume))).unwrap();
    let deadline = Instant::now() + Duration::from_secs(30);
    while reviewer.remaining() > 0 {
        assert!(
            Instant::now() < deadline,
            "the original Inbox did not receive its candidate"
        );
        std::thread::sleep(Duration::from_millis(10));
    }
    wait_until_done(host, inbox);
}

#[test]
fn milo_answers_a_second_request_then_reviews_the_exact_checkout_after_restart()
{
    let WaitingChange {
        data,
        milo,
        inbox,
        change,
        issue: expected,
    } = reported_change(std::convert::identity);
    let reviewer = ScriptedModel::new()
        .turn_for(move |messages, t| {
            let Some(Message::User(event)) = messages.last() else { panic!("expected a checkout event") };
            let InputSource::Events(card) = &event.source else { panic!("missing checkout provenance") };
            assert_eq!(card.count(),1);
            assert_eq!(card.events[0].trigger,"change");
            let body:serde_json::Value = serde_json::from_str(event.content.text().lines().last().unwrap()).unwrap();
            assert_eq!(body["issue"],expected);
            let code = format!(r#"
                local issue = "{}"
                local status = tools.agent_change_status({{issue=issue}})
                assert(status.outcomes[2]=="Ends with a newline")
                assert(status.progress.status=="review")
                assert(status.progress.candidate.evidence[1]=="contains x")
                assert(#status.diff==1 and status.diff[1].path=="report.txt")
                assert(status.diff[1].hunks[1].lines[1].text=="x")
                local review = {{
                    issue=issue, receipt=status.progress.receipt, decision={{
                        kind="accept", findings={{"diff adds only x", "no missing newline marker"}},
                        answer="I checked report.txt and its newline."
                    }}
                }}
                tools.issue_update({{id=issue,criteria={{"Different work"}}}})
                assert(not pcall(tools.agent_review_change, review), "changed criteria must invalidate a review")
                tools.issue_update({{id=issue,criteria=status.outcomes}})
                assert(tools.agent_review_change(review).status=="accepted")
                assert(tools.agent_review_change(review).status=="accepted")
                assert(tools.agent_change_status({{issue=issue}}).progress.status=="decided")
                return "checked " .. status.progress.candidate.subject.head
            "#, expected);
            t.tool_call("codemode", json!({"code":code}))
        })
        .turn(|t| t.text("The report is ready."));

    let (host, events) = reopen(data.path(), reviewer.clone());
    let (host, channels) = host.drive(events);
    resume_delivery(&host, milo, &inbox, &reviewer);
    let revision = host.block_on(host.revision(&change)).unwrap().unwrap();
    assert_tools_succeeded(&reviewer, &format!("checked {revision}"));
    let catalog = host.block_on(host.catalog());
    let team = catalog.plugin_data[NAME].get::<Overview>();
    let lead = team.owner(milo.scope()).unwrap();
    assert_eq!(lead.chat.as_deref(), Some(inbox.0.as_ref()));
    assert_eq!(lead.notices.len(), 1);
    assert_eq!(
        lead.notices[0].text.as_str(),
        "I checked report.txt and its newline."
    );
    assert_eq!(host.block_on(host.history()).unwrap().len(), 2);
    crate::common::host::close(host, channels);
}

fn refused_review(work: WaitingChange, renew: bool, expected: &str) {
    let WaitingChange {
        data,
        milo,
        inbox,
        issue,
        ..
    } = work;
    let reviewer = ScriptedModel::new()
        .turn(|t| t.tool_call("codemode",json!({"code":format!(r#"
            local ok, reason = pcall(tools.agent_change_status, {{issue="{issue}"}})
            assert(not ok, "the stale checkout leaked a review receipt")
            return tostring(reason)
        "#)})))
        .turn(|t|t.text("I can't review that revision."));
    let (host, events) = reopen(data.path(), reviewer.clone());
    if renew {
        let catalog = host.block_on(host.catalog());
        let repo = catalog.repo(REPO).unwrap();
        for allow in [false, true] {
            github::set_grant(
                &host,
                repo,
                milo,
                RepositoryPermission::Checkout,
                allow,
            );
        }
    }
    let (host, channels) = host.drive(events);
    resume_delivery(&host, milo, &inbox, &reviewer);
    assert_tools_succeeded(&reviewer, expected);
    let catalog = host.block_on(host.catalog());
    let team = catalog.plugin_data[NAME].get::<Overview>();
    assert!(team.owner(milo.scope()).unwrap().notices.is_empty());
    crate::common::host::close(host, channels);
}

#[test]
fn a_later_worker_commit_cannot_substitute_for_the_submitted_revision() {
    let work = reported_change(|script| {
        script
            .turn(|t| {
                t.tool_call("write", super::super::write_x("unexpected.txt"))
            })
            .turn(|t| {
                t.tool_call(
                    "codemode",
                    crate::common::vcs_commit("docs: change after submitting"),
                )
            })
    });
    refused_review(work, false, "moved since submission");
}

#[test]
fn renewing_checkout_access_cannot_reauthorize_an_earlier_report() {
    refused_review(
        reported_change(std::convert::identity),
        true,
        "original checkout grant",
    );
}

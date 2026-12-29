//! Restart and failure boundaries for a checkout supervised by one Inbox.
use heiko_ui_plugin::agents::{
    AgentsControl,
    work::{
        Assignment,
        Candidate,
        Checkout,
        CheckoutResult,
        CheckoutStatus,
        Decision,
        Progress,
        ReviewId,
        Subject,
        Submission,
    },
};

use super::*;

fn assign(agent: heiko_agents::AgentId, checkout: Checkout) -> Assignment {
    Assignment {
        checkout,
        inbox: heiko_agent::tool::RunId(format!("chat-of-{agent}").into()),
        brief: serde_json::from_value(json!({"title": "Build the report"}))
            .unwrap(),
    }
}

fn checkout(run: &str) -> Checkout {
    Checkout {
        via: None,
        run: heiko_agent::tool::RunId(run.into()),
        issue: format!("is-{run}").try_into().unwrap(),
        repository: heiko_ui_plugin::RepoId("repo-a".into()),
    }
}

#[test]
fn checkout_results_must_be_durable_before_the_next_turn() {
    let mut f = Fixture::with(COMMAND_ONLY);
    let agent = f.id();
    block_on_io(f.agents.chat(agent)).unwrap();
    let control = f.agents.downgrade();
    let work = checkout("a");
    let resume =
        || block_on_io(control.before_checkout_resume(agent, &work.run));
    assert!(
        resume().is_err(),
        "An unassigned run cannot be resumed as work"
    );
    block_on_io(control.admit_change(agent, assign(agent, work.clone())))
        .unwrap();
    f.host.conversation.checkouts.lock().unwrap().extend([
        (
            work.clone(),
            Err(anyhow::anyhow!("temporarily unavailable")),
        ),
        (work.clone(), Ok(CheckoutStatus::Running)),
        (
            work.clone(),
            Ok(CheckoutStatus::Finished(CheckoutResult::Interrupted)),
        ),
    ]);
    assert!(resume().is_err());
    assert!(resume().is_err());
    assert_eq!(f.agent().queued, 0);
    resume().unwrap();
    resume().unwrap(); // The second turn must never be read as the first.
    assert_eq!(f.agent().queued, 1);
    f.agents = f.restarted();
    f.clock.advance(30);
    f.tick();
    let turns = f.turns();
    assert_eq!(turns.len(), 1);
    let [(trigger, data)] = heard_data(&turns[0]).try_into().unwrap();
    assert_eq!(trigger, "change");
    assert_eq!(data["result"]["status"], "interrupted");
}

#[test]
fn checkout_results_survive_restart_and_reach_the_inbox_once_after_resume() {
    let mut f = Fixture::with(COMMAND_ONLY);
    let agent = f.id();
    block_on_io(f.agents.chat(agent)).unwrap();
    let control = f.agents.downgrade();
    let mut a = checkout("a");
    let hop = heiko_ui_plugin::agents::Hop::LIMIT.try_into().unwrap();
    a.via = Some(hop);
    let b = checkout("b");
    let missing = checkout("missing");
    for work in [&a, &a, &b, &missing] {
        block_on_io(control.admit_change(agent, assign(agent, work.clone())))
            .unwrap();
    }
    let mut conflict = a.clone();
    conflict.repository = heiko_ui_plugin::RepoId("repo-b".into());
    assert!(
        block_on_io(control.admit_change(agent, assign(agent, conflict)))
            .is_err()
    );

    f.host.conversation.checkouts.lock().unwrap().extend([
        (a.clone(), Ok(CheckoutStatus::Running)),
        (b.clone(), Err(anyhow::anyhow!("temporarily unavailable"))),
        (missing, Ok(CheckoutStatus::Absent)),
        (
            a,
            Ok(CheckoutStatus::Finished(CheckoutResult::Completed {
                summary: "Added report".into(),
            })),
        ),
        (b, Ok(CheckoutStatus::Finished(CheckoutResult::Limit))),
    ]);
    f.tick();
    assert_eq!(f.agent().queued, 0);
    f.delivery(DeliveryControl::Pause);
    f.agents = f.restarted();
    f.tick();
    assert_eq!(f.agent().queued, 2);
    assert!(f.host.conversation.checkouts.lock().unwrap().is_empty());
    f.agents = f.restarted();
    f.clock.advance(30);
    f.tick();
    assert!(f.turns().is_empty());
    assert_eq!(f.agent().status, Status::Paused);

    f.delivery(DeliveryControl::Resume);
    f.tick();
    f.agents = f.restarted();
    f.clock.advance(30);
    f.tick();
    assert_eq!(f.agent().queued, 0);
    let turns = f.turns();
    assert_eq!(turns.len(), 1);
    assert_eq!(turns[0].actor.via, Some(hop));
    assert!(turns[0].actor.forward().is_err());
    let input = &turns[0].input;
    assert_eq!(input.card.events.len(), 2);
    for ((event, data), (run, result)) in events(input).zip([
        ("a", json!({"status":"completed","summary":"Added report"})),
        ("b", json!({"status":"limit"})),
    ]) {
        assert_eq!(event.trigger, "change");
        assert_eq!(event.kind, heiko_ai::message::EventKind::Change);
        assert_eq!(event.id, format!("change:{run}"));
        assert_eq!(
            serde_json::from_str::<Value>(data).unwrap(),
            json!({
                "run":run, "issue":format!("is-{run}"), "repository":"repo-a", "result":result,
            })
        );
    }
}

#[test]
fn change_admission_checks_saved_pause_and_fresh_usage_against_the_local_cap() {
    let mut f = Fixture::new();
    let agent = f.id();
    f.configure(Settings {
        daily_cap: 250_000,
        ..Settings::default()
    });
    f.delivery(DeliveryControl::Pause);
    f.agents = f.restarted();
    block_on_io(f.agents.chat(agent)).unwrap();
    let control = f.agents.downgrade();
    let admit = |run| {
        block_on_io(control.admit_change(agent, assign(agent, checkout(run))))
    };
    assert!(admit("paused").is_err());
    assert_eq!(f.agent().status, Status::Paused);

    f.delivery(DeliveryControl::Resume);
    let charge = |tokens| {
        f.host.charge(f.id(), MONDAY_EIGHT, tokens);
    };
    charge(249_999);
    admit("first").unwrap();
    // The meter changes before the next tick refreshes the display.
    charge(1);
    assert!(admit("at-limit").is_err());
    assert_eq!(f.agent().status, Status::AtCap);

    block_on_io(f.agents.act(f.allow_more())).unwrap();
    admit("second").unwrap();
    charge(250_000);
    assert!(admit("extended-limit").is_err());
}

fn report(observations: &[&str]) -> Submission {
    Submission::Candidate(Candidate {
        subject: Subject {
            base: "base".into(),
            head: "commit".into(),
        },
        summary: "Added a report".try_into().unwrap(),
        evidence: serde_json::from_value(json!(observations)).unwrap(),
    })
}

fn approval(findings: &[&str]) -> Decision {
    Decision::Accept {
        findings: serde_json::from_value(json!(findings)).unwrap(),
        answer: "The report is ready".try_into().unwrap(),
    }
}

#[test]
fn a_durable_candidate_needs_a_matching_complete_review_and_replies_once() {
    let mut f = Fixture::with(COMMAND_ONLY);
    let id = f.id();
    block_on_io(f.agents.chat(id)).unwrap();
    let mut assignment = assign(id, checkout("candidate"));
    assignment.brief = serde_json::from_value(json!({
        "title":"Report", "criteria":["Create report", "Check totals"]
    }))
    .unwrap();
    let run = assignment.checkout.run.clone();
    let supervisor = |f: &Fixture| {
        f.agents
            .downgrade()
            .supervisor(id, run.clone(), assignment.inbox.clone())
            .unwrap()
    };
    let candidate = report(&["report.txt exists", "two rows, 17 total"]);
    let accept = approval(&["the patch adds report.txt", "10 + 7 = 17"]);
    {
        let control = f.agents.downgrade();
        block_on_io(control.admit_change(id, assignment.clone())).unwrap();
        let worker = control.executor(id, run.clone()).unwrap();
        assert!(block_on_io(worker.submit(report(&["untested"]))).is_err());
        block_on_io(worker.submit(candidate.clone())).unwrap();
        block_on_io(worker.submit(candidate.clone())).unwrap();
        assert!(
            block_on_io(worker.submit(report(&["changed", "evidence"])))
                .is_err()
        );
        let lead = supervisor(&f);
        assert_eq!(
            block_on_io(lead.inspect()).unwrap().progress,
            Progress::Submitted
        );
        assert!(
            block_on_io(lead.decide(
                ReviewId(heiko_ui_plugin::host::RequestId::fresh()),
                accept.clone()
            ))
            .is_err()
        );
        assert_eq!(f.agent().queued, 0);
        let wrong = control
            .supervisor(
                id,
                run.clone(),
                heiko_agent::tool::RunId("other".into()),
            )
            .unwrap();
        assert!(block_on_io(wrong.inspect()).is_err());
    }

    f.agents = f.restarted();
    f.host.conversation.checkouts.lock().unwrap().push_back((
        assignment.checkout.clone(),
        Ok(CheckoutStatus::Finished(CheckoutResult::Completed {
            summary: "done".into(),
        })),
    ));
    f.tick();
    assert_eq!(f.agent().queued, 1);
    assert!(f.agent().notices.is_empty());
    let Progress::Review(review) =
        block_on_io(supervisor(&f).inspect()).unwrap().progress
    else {
        panic!("the submitted candidate survived the restart");
    };
    assert_eq!(Submission::Candidate(review.candidate), candidate);
    f.agents = f.restarted();
    let db = block_on_io(common::work_database(f._home.path()));
    let fault = |sql: &'static str| {
        block_on_io(sqlx::raw_sql(sql).execute(&db)).unwrap();
    };
    {
        let lead = supervisor(&f);
        let wrong = ReviewId(heiko_ui_plugin::host::RequestId::fresh());
        assert!(block_on_io(lead.decide(wrong, accept.clone())).is_err());
        assert!(
            block_on_io(lead.decide(review.receipt, approval(&["looks good"])))
                .is_err()
        );
        assert!(f.agent().notices.is_empty());
        // An aborted reply must roll back the decision with it.
        fault(
            "CREATE TRIGGER lose_reply BEFORE INSERT ON pending
               BEGIN SELECT RAISE(ABORT, 'reply unavailable'); END;",
        );
        let error = block_on_io(lead.decide(review.receipt, accept.clone()))
            .unwrap_err();
        assert!(format!("{error:#}").contains("reply unavailable"));
        assert!(matches!(
            block_on_io(lead.inspect()).unwrap().progress,
            Progress::Review(still) if still.receipt == review.receipt
        ));
        assert!(f.agent().notices.is_empty());
        // Simulate a crash after the Inbox saved the note but before the
        // work store acknowledged delivery.
        fault(
            "DROP TRIGGER lose_reply;
               CREATE TRIGGER lose_ack BEFORE DELETE ON pending
               BEGIN SELECT RAISE(IGNORE); END;",
        );
        block_on_io(lead.decide(review.receipt, accept.clone())).unwrap();
        assert!(
            block_on_io(lead.decide(
                review.receipt,
                Decision::Reject {
                    reason: "changed my mind".try_into().unwrap()
                }
            ))
            .is_err()
        );
    }
    let notices = f.agent().notices;
    assert_eq!(notices.len(), 1);
    assert_eq!(notices[0].text.as_str(), "The report is ready");
    block_on_io(
        f.agents
            .act(AgentAction::Dismiss(notices[0].id).for_agent(id)),
    )
    .unwrap();
    assert_eq!(block_on_io(common::pending_work(&db)), 1);
    fault("DROP TRIGGER lose_ack;");
    f.agents = f.restarted();
    f.tick();
    assert_eq!(block_on_io(common::pending_work(&db)), 0);
    assert!(f.agent().notices.is_empty());
    block_on_io(supervisor(&f).decide(review.receipt, accept)).unwrap();
    assert!(
        f.agent().notices.is_empty(),
        "lost replies cannot reissue a dismissed answer"
    );
}

#[test]
fn interruption_or_a_manual_follow_up_cannot_approve_a_candidate() {
    for result in [
        CheckoutResult::Interrupted,
        CheckoutResult::Completed {
            summary: "done".into(),
        },
    ] {
        let f = Fixture::with(COMMAND_ONLY);
        let id = f.id();
        block_on_io(f.agents.chat(id)).unwrap();
        let control = f.agents.downgrade();
        let work = assign(id, checkout("one"));
        let run = work.checkout.run.clone();
        block_on_io(control.admit_change(id, work.clone())).unwrap();
        let worker = control.executor(id, run.clone()).unwrap();
        let candidate = report(&["the report exists"]);
        block_on_io(worker.submit(candidate.clone())).unwrap();
        f.host.conversation.checkouts.lock().unwrap().push_back((
            work.checkout,
            Ok(CheckoutStatus::Finished(result.clone())),
        ));
        f.tick();
        let lead = control.supervisor(id, run.clone(), work.inbox).unwrap();
        let progress = block_on_io(lead.inspect()).unwrap().progress;
        block_on_io(control.before_checkout_resume(id, &run)).unwrap();
        assert!(block_on_io(worker.submit(candidate.clone())).is_err());
        let after = block_on_io(lead.inspect()).unwrap().progress;
        match progress {
            Progress::Review(review) => {
                assert_eq!(after, Progress::Superseded);
                assert!(
                    block_on_io(
                        lead.decide(review.receipt, approval(&["yes"]))
                    )
                    .is_err()
                );
            }
            _ => {
                assert_eq!(result, CheckoutResult::Interrupted);
                assert_eq!(
                    after,
                    Progress::Attention {
                        result,
                        report: Some(candidate)
                    }
                );
            }
        }
        assert!(f.agent().notices.is_empty());
    }
}

/// Compare durable effects to a first-decision-wins model. The injected
/// receipt and SQL snapshots belong to the real host, across restarts.
#[hegel::test(test_cases = 24)]
fn only_the_first_review_or_follow_up_can_settle_a_candidate(
    tc: hegel::TestCase,
) {
    use Action::*;
    use Step::*;
    use hegel::generators::{self as gs, Generator as _};

    #[derive(Clone, Copy, Debug, PartialEq)]
    enum Action {
        Accept,
        Reject,
        Resume,
    }

    #[derive(Clone, Copy, Debug)]
    enum Step {
        Restart,
        Tick,
        WrongReceipt,
        Take(Action),
    }

    let steps = tc.draw(
        gs::vecs(gs::sampled_from(vec![
            Restart,
            Tick,
            Take(Accept),
            Take(Reject),
            WrongReceipt,
            Take(Resume),
        ]))
        .min_size(5)
        .max_size(12)
        .print_as_debug(),
    );
    let mut f = Fixture::with(COMMAND_ONLY);
    let id = f.id();
    block_on_io(f.agents.chat(id)).unwrap();
    let work = assign(id, checkout("review"));
    let run = work.checkout.run.clone();
    let lead = |f: &Fixture| {
        f.agents
            .downgrade()
            .supervisor(id, run.clone(), work.inbox.clone())
            .unwrap()
    };
    {
        let control = f.agents.downgrade();
        block_on_io(control.admit_change(id, work.clone())).unwrap();
        let worker = control.executor(id, run.clone()).unwrap();
        block_on_io(worker.submit(report(&["report.txt exists"]))).unwrap();
    }
    f.delivery(DeliveryControl::Pause);
    f.host.conversation.checkouts.lock().unwrap().push_back((
        work.checkout.clone(),
        Ok(CheckoutStatus::Finished(CheckoutResult::Completed {
            summary: "finished".into(),
        })),
    ));
    f.tick();
    let Progress::Review(review) =
        block_on_io(lead(&f).inspect()).unwrap().progress
    else {
        panic!("expected one settled candidate");
    };
    let accept = approval(&["file in diff"]);
    let reject = Decision::Reject {
        reason: "The totals are wrong".try_into().unwrap(),
    };
    let mut first = None;
    for step in steps {
        match step {
            Restart => f.agents = f.restarted(),
            Tick => f.tick(),
            Take(Resume) => {
                block_on_io(
                    f.agents.downgrade().before_checkout_resume(id, &run),
                )
                .unwrap();
                first.get_or_insert(Resume);
            }
            WrongReceipt => {
                let stale = ReviewId(heiko_ui_plugin::host::RequestId::fresh());
                assert!(
                    block_on_io(lead(&f).decide(stale, accept.clone()))
                        .is_err()
                );
            }
            Take(step @ (Accept | Reject)) => {
                let choice = if step == Accept { &accept } else { &reject };
                let replay = *first.get_or_insert(step) == step;
                assert_eq!(
                    block_on_io(
                        lead(&f).decide(review.receipt, choice.clone())
                    )
                    .is_ok(),
                    replay
                );
            }
        }
        let (expected, note) = match first {
            None => (Progress::Review(review.clone()), None),
            Some(Resume) => (Progress::Superseded, None),
            Some(Accept) => (
                Progress::Decided {
                    review: review.clone(),
                    decision: accept.clone(),
                },
                Some("The report is ready"),
            ),
            Some(Reject) => (
                Progress::Decided {
                    review: review.clone(),
                    decision: reject.clone(),
                },
                Some("The totals are wrong"),
            ),
        };
        assert_eq!(block_on_io(lead(&f).inspect()).unwrap().progress, expected);
        let owner = f.agent();
        assert_eq!(owner.queued, 1);
        assert_eq!(owner.notices.len(), usize::from(note.is_some()));
        assert_eq!(owner.notices.first().map(|n| n.text.as_str()), note);
    }
}

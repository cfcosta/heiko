//! Recover the assignment and delegation depth of interrupted work.
use std::sync::Arc;

use heiko_agent::tool::RunId;
use heiko_ai::message::{Message, UserContent, UserMessage};
use heiko_store::{Append, Entry, NewRun, RequestId, TurnUsage};
use heiko_ui_plugin::{
    HOST_RECORD,
    HostEntry,
    SessionOrigin,
    agents::work::{Request, Tracker, Update},
};

use super::*;

#[test]
fn interrupted_peer_work_keeps_its_limit_until_a_new_human_request() {
    use heiko_agent::agent::Prompt;
    use heiko_ai::message::{EventCard, EventInput};
    use heiko_ui_plugin::{
        HostRecord,
        Turn,
        Waking,
        agents::{Actor, Hop},
    };

    let home = tempfile::tempdir().unwrap();
    let via = Some(Hop::try_from(Hop::LIMIT).unwrap());
    let model = ScriptedModel::new()
        .turn(|t| t.text("Received"))
        .turn(|t| t.text("Resumed"))
        .turn(|t| t.text("Checked"))
        .turn(|t| t.text("New request"));
    let run = {
        let (host, events) = reopen(home.path(), model.clone());
        let id = register(&host, "milo");
        let (host, channels) = host.drive(events);
        let chat = host
            .block_on(host.plugin_act(
                NAME,
                json!({"act":"for","agent":id,"operation":"chat"}),
            ))
            .unwrap()
            .unwrap();
        let run = RunId(chat["run"].as_str().unwrap().into());
        let turn = Turn {
            request: RequestId::fresh(),
            run: run.0.to_string(),
            input: EventInput {
                text: "Finish the report".into(),
                card: EventCard {
                    span: "Today".into(),
                    events: Vec::new(),
                    omitted: 1,
                },
            },
            actor: Actor { id, via },
            model: "gpt-6-sol".into(),
            effort: ReasoningEffort::High,
        };
        assert_eq!(
            host.block_on(host.conversations().turn(turn)).unwrap(),
            Waking::Started
        );
        wait_until_done(&host, &run);
        // Leave the activation durable without a terminal outcome.
        host.block_on(host.host_cx().store.reopen_run(&run.0, "gpt-6-sol"))
            .unwrap();
        channels.closed.cancel();
        drop(channels);
        host.detach();
        run
    };
    let (host, events) = reopen(home.path(), model.clone());
    let (host, channels) = host.drive(events);
    let depth = || {
        wait_until_done(&host, &run);
        host.block_on(HostRecord::load(&host.host_cx().store, &run.0))
            .unwrap()
            .via
    };
    host.block_on(host.resume_cut_off(&run)).unwrap();
    assert_eq!(depth(), via);
    let choice = ModelChoice::default();
    host.block_on(host.resume(&run, Prompt::background("Result"), &choice))
        .unwrap();
    assert_eq!(depth(), via);
    host.block_on(host.resume(&run, "Start a new task", &choice))
        .unwrap();
    assert_eq!(depth(), None);
    model.assert_exhausted();
    channels.closed.cancel();
    drop(channels);
    host.detach();
}

#[test]
fn interrupted_work_is_attached_once_even_if_recovery_was_interrupted() {
    let home = tempfile::tempdir().unwrap();
    let model = ScriptedModel::new();
    let run = RunId("interrupted-change".into());
    let receipt = RequestId::fresh();
    {
        let (host, _events) = reopen(home.path(), model.clone());
        let host = host
            .with_repository(REPO, jj_repo(fresh_checkout()))
            .unwrap();
        let milo = register(&host, "milo");
        let request = Request {
            sender: register(&host, "atlas"),
            key: "report".to_owned().try_into().unwrap(),
        };
        let cx = host.host_cx();
        let tracker = cx.services.get::<Arc<dyn Tracker>>().unwrap();
        let brief =
            serde_json::from_value(json!({"title":"Build report"})).unwrap();
        let issue =
            host.block_on(tracker.file(milo, &request, &brief)).unwrap();
        let origin = SessionOrigin::direct(
            milo.scope(),
            Some(host.repo(REPO).unwrap().id),
        );
        let assigned = Entry::Plugin {
            plugin: HOST_RECORD.into(),
            body: serde_json::to_string(&HostEntry::Assigned { issue })
                .unwrap(),
        };
        let input = Entry::Message(Message::User(UserMessage::heiko(
            UserContent::Text("Work on the report".into()),
            0,
        )));
        host.block_on(async {
            cx.store
                .create_run(&NewRun {
                    id: &run.0,
                    agent: "coder",
                    model: "test",
                })
                .await
                .unwrap();
            cx.store
                .append(
                    Append::Open {
                        run: &run.0,
                        request: receipt,
                        origin: &origin,
                    },
                    &[input, assigned],
                    TurnUsage::default(),
                    &[],
                )
                .await
                .unwrap();
            // A previous startup marked the row but died before replaying it.
            cx.store.interrupt_running().await.unwrap();
            assert!(
                host.issue_head_of(&run)
                    .await
                    .unwrap()
                    .unwrap()
                    .runs
                    .is_empty()
            );
        });
    }
    for _ in 0..2 {
        let (host, _events) = reopen(home.path(), model.clone());
        let head = host.block_on(host.issue_head_of(&run)).unwrap().unwrap();
        assert_eq!(head.runs.as_slice(), std::slice::from_ref(&run));
        assert_eq!(head.column, "in_progress");
        let cx = host.host_cx();
        let row = host.block_on(cx.store.launched(receipt)).unwrap().unwrap();
        assert_eq!(row.id, run.0.as_ref());
        assert_eq!(row.turns, 0);
        let wrong = Update::Assigned {
            run: run.clone(),
            issue: "is-other".to_owned().try_into().unwrap(),
        };
        let tracker = cx.services.get::<Arc<dyn Tracker>>().unwrap();
        assert!(
            host.block_on(tracker.record(&row.origin.unwrap().owner(), wrong))
                .is_err()
        );
    }
    assert!(model.requests().is_empty());
}

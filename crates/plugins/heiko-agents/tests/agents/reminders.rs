//! Installed schedules and reminders across restarts, without a model.
use heiko_agents::{Act, MAX_SCHEDULED, NoticeKind, Settings};
use heiko_testing::block_on_io;
use heiko_ui_plugin::agents::Actor;
use serde_json::{Value, json};

use super::{Fixture, MONDAY_EIGHT, QUIET, common, plan, script};

#[test]
fn morning_digest_still_accepts_work_after_restart() {
    let mut f = Fixture::with(QUIET);
    let installed: Value = script(
        &f,
        "greet",
        r#"
        local example = tools.skill_example({name="heiko-agents",example="morning-digest"})
        return tools.program_publish({base=tools.program_read({}).version,files=example.files})
    "#,
    );
    assert_eq!(installed["installed"], true);
    let peer = block_on_io(common::register(
        &f.agents,
        "peer",
        QUIET,
        Settings::default(),
    ));
    f.agents = f.restarted();
    block_on_io(f.agents.send(
        Actor::direct(peer),
        "greet",
        "Check the report",
    ))
    .unwrap();
    let owner = block_on_io(f.agents.overview())
        .agents
        .into_iter()
        .find(|a| a.id == f.id())
        .unwrap();
    assert_eq!(owner.queued, 1);
}

fn full_reminder_inbox() -> Fixture {
    let f = Fixture::with(QUIET);
    let agent = f.id();
    for n in 0..MAX_SCHEDULED {
        block_on_io(f.agents.schedule(
            agent,
            plan(&format!("s{n}"), json!({"in":"1m", "action":"notify"})),
        ))
        .unwrap();
    }
    f.clock.advance(60);
    f.tick();
    assert!(f.agent().scheduled.is_empty());
    assert_eq!(f.agent().notices.len(), MAX_SCHEDULED);
    f
}

#[test]
fn a_notify_poll_waits_for_space_then_refreshes_its_own_slot() {
    let f = full_reminder_inbox();
    let agent = f.id();
    let source = r#"
return require("heiko").agent { triggers = {
    reviews = {
        poll = {tool="mcp__github__list_pull_requests"},
        every = "15m",
        notify = function(response) return response end,
    },
} }
"#;
    let version = block_on_io(
        f.agents.registry().install(agent, common::program(source)),
    )
    .unwrap();
    assert!(version.active(), "{version:?}");
    let tool = "mcp__github__list_pull_requests";
    let calls = || f.host.called.lock().unwrap().len();
    f.host
        .answer(tool, Ok(json!({"key":"one", "text":"One review"})));
    f.tick();
    f.clock.advance(900);
    f.tick();
    assert_eq!(calls(), 0);

    let full = f.agent().notices;
    block_on_io(f.agents.act(Act::Dismiss {
        agent,
        notice: full[0].id,
    }))
    .unwrap();
    f.tick();
    assert_eq!(calls(), 1);
    let filled = f.agent().notices;
    assert_eq!(filled.len(), MAX_SCHEDULED);
    let review = filled.last().unwrap();
    assert!(matches!(review.kind, NoticeKind::Reminder { .. }));
    assert_eq!(review.text.as_str(), "One review");

    f.host
        .answer(tool, Ok(json!({"key":"two", "text":"Two reviews"})));
    f.clock.advance(900);
    f.tick();
    assert_eq!(calls(), 2);
    let refreshed = f.agent().notices;
    assert_eq!(refreshed.len(), MAX_SCHEDULED);
    assert_eq!(&refreshed[..MAX_SCHEDULED - 1], &full[1..]);
    assert_eq!(refreshed.last().unwrap().text.as_str(), "Two reviews");
    assert!(f.turns().is_empty());
    assert_eq!(f.agent().queued, 0);
}

#[test]
fn a_full_reminder_inbox_defers_due_timers_without_losing_one_shots() {
    let mut f = full_reminder_inbox();
    let agent = f.id();
    for n in 0..22 {
        block_on_io(f.agents.notify(agent, &format!("note {n}"))).unwrap();
    }
    let notices = f.agent().notices;
    assert_eq!(notices.len(), MAX_SCHEDULED + 20);
    assert_eq!(notices[MAX_SCHEDULED].text.as_str(), "note 2");
    for notice in &notices[..MAX_SCHEDULED] {
        assert!(matches!(notice.kind, NoticeKind::Reminder { .. }));
        assert!(!notice.asks());
        assert!(!notice.kind.accepts("reply"));
    }
    // The repeating timer sorts first by name. Both come due together.
    for (name, when) in [
        ("a-repeat", json!({"every":"15m","action":"notify"})),
        ("z-once", json!({"in":"15m","action":"notify"})),
    ] {
        block_on_io(f.agents.schedule(agent, plan(name, when))).unwrap();
    }
    f.clock.advance(3 * 900 + 30);
    f.tick();
    f.agents = f.restarted();
    f.tick();
    let pending = f.agent();
    assert_eq!(pending.notices, notices);
    assert_eq!(pending.scheduled.len(), 2);
    assert!(
        pending
            .scheduled
            .iter()
            .all(|s| s.next == MONDAY_EIGHT + 60 + 900)
    );
    block_on_io(f.agents.act(Act::Dismiss {
        agent,
        notice: notices[0].id,
    }))
    .unwrap();
    f.tick();
    let once = f.agent();
    assert_eq!(once.notices.last().unwrap().text.as_str(), "z-once, then");
    assert_eq!(once.scheduled.len(), 1);
    assert_eq!(once.scheduled[0].next, MONDAY_EIGHT + 60 + 900);

    block_on_io(f.agents.act(Act::Dismiss {
        agent,
        notice: notices[1].id,
    }))
    .unwrap();
    f.tick();
    let repeat = f.agent();
    assert_eq!(
        repeat.notices.last().unwrap().text.as_str(),
        "a-repeat, then"
    );
    assert_eq!(repeat.scheduled[0].next, MONDAY_EIGHT + 60 + 4 * 900);
    f.clock.advance(870);
    f.tick();
    let again = f.agent();
    assert_eq!(again.notices.len(), MAX_SCHEDULED + 20);
    assert_ne!(
        again.notices.last().unwrap().id,
        repeat.notices.last().unwrap().id
    );
    assert_eq!(
        again
            .notices
            .iter()
            .filter(|n| n.text.as_str() == "z-once, then")
            .count(),
        1
    );
    assert!(f.turns().is_empty());
}

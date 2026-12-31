//! An agent's events, from what wakes it to the turn that hears them
//! (ADR 0037): schedules that come due and catch up, commands, the
//! coalescing window, a turn that is going, the daily cap, making an
//! agent, and polls.

#![allow(
    clippy::disallowed_methods,
    reason = "a test is a synchronous entry point (ADR 0028)"
)]

use std::{
    collections::BTreeMap,
    path::Path,
    sync::{Arc, atomic::Ordering},
};

use heiko_agents::{
    Act,
    AgentAction,
    Agents,
    DeliveryControl,
    Setting,
    Settings,
    Status,
    clock::FakeClock,
    env::Env,
};
use heiko_testing::block_on_io;
use heiko_ui_plugin::{
    Turn,
    agents::{Actor, Identity, github},
};
use serde_json::{Value, json};

use crate::{
    common::{self, Delay, Host, MONDAY_EIGHT},
    message::events,
};

const AGENT: &str = r#"
local heiko = require("heiko")
return heiko.agent { triggers = {
    hourly = { every = "1h" },
    morning = { at = "09:00" },
    hello = { command = "hello", hint = "<who>" },
    pulls = {
      poll = { tool = "mcp__github__list_pull_requests", args = { state = "open" } },
      every = "10m",
      key = "number",
    },
  },
}
"#;

struct Fixture {
    _home: tempfile::TempDir,
    clock: Arc<FakeClock>,
    host: Arc<Host>,
    agents: Agents,
}

impl Fixture {
    /// The agent `greet` with [`AGENT`], over a fresh host.
    fn new() -> Self {
        Self::with(AGENT)
    }

    /// The agent `greet` with `source` as its `agent.luau`.
    fn with(source: &str) -> Self {
        let home = tempfile::tempdir().unwrap();
        let clock = Arc::new(FakeClock::new(MONDAY_EIGHT, 0));
        let host = Host::new(&home.path().join("config"));
        let agents = block_on_io(host.open(home.path(), clock.clone()));
        let id = block_on_io(common::register(
            &agents,
            "greet",
            source,
            Settings::default(),
        ));
        host.conversation.primary.set(id).unwrap();
        Self {
            _home: home,
            clock,
            host,
            agents,
        }
    }

    /// A fresh agent with no server grants or installed program.
    fn create(&self, name: &str, purpose: &str) -> Identity {
        block_on_io(self.agents.roster().create(
            name.to_owned().try_into().unwrap(),
            purpose.to_owned().try_into().unwrap(),
            Default::default(),
            Settings::default(),
        ))
        .unwrap()
    }

    /// The same agents as heiko opened again.
    fn restarted(&self) -> Agents {
        block_on_io(self.host.open(self._home.path(), self.clock.clone()))
    }

    /// A tick, and the polls it started, to their end.
    fn tick(&self) {
        block_on_io(async {
            self.agents.tick().await;
            self.agents.polls_settled().await;
        });
    }

    /// The trigger `name` as the agent's page shows it.
    fn trigger(&self, name: &str) -> heiko_agents::Trigger {
        self.agent()
            .triggers
            .into_iter()
            .find(|trigger| trigger.name == name)
            .unwrap()
    }

    fn turns(&self) -> Vec<Turn> {
        self.host.conversation.turns.lock().unwrap().clone()
    }

    fn agent(&self) -> heiko_agents::Agent {
        block_on_io(self.agents.overview())
            .agents
            .into_iter()
            .find(|a| a.id == self.id())
            .unwrap()
    }

    fn allow_more(&self) -> Act {
        let agent = self.agent();
        AgentAction::AllowMore(agent.allowance()).for_agent(agent.id)
    }

    fn id(&self) -> heiko_agents::AgentId {
        *self.host.conversation.primary.get().unwrap()
    }
    fn configure(&self, settings: Settings) {
        block_on_io(
            self.agents
                .roster()
                .update_settings(self.id(), move |config| *config = settings),
        )
        .unwrap()
    }
    fn delivery(&self, control: DeliveryControl) {
        block_on_io(
            self.agents
                .act(AgentAction::Delivery(control).for_agent(self.id())),
        )
        .unwrap();
    }

    fn command(&self, who: &str) {
        block_on_io(
            self.agents.act(
                AgentAction::Command {
                    command: "hello".into(),
                    args: who.into(),
                    from: Some("run-1".into()),
                }
                .for_agent(self.id()),
            ),
        )
        .unwrap();
    }
}

fn open(home: &Path, clock: &Arc<FakeClock>, host: &Arc<Host>) -> Agents {
    block_on_io(Agents::at(
        home.to_owned(),
        home.join("state"),
        host.clone(),
        clock.clone(),
    ))
    .unwrap()
}

fn heard(turn: &Turn) -> Vec<(String, String)> {
    events(&turn.input)
        .map(|(event, data)| (event.trigger.clone(), data.to_owned()))
        .collect()
}

#[test]
fn a_schedule_fires_and_its_turn_hears_it_after_the_window() {
    let f = Fixture::new();
    f.tick();
    let agent = f.agent();
    assert_eq!(agent.status, Status::Waiting);
    assert!(agent.chat.is_none());
    let next = |name: &str| {
        f.agent()
            .triggers
            .iter()
            .find(|trigger| trigger.name == name)
            .unwrap()
            .next()
    };
    assert_eq!(next("hourly"), Some(MONDAY_EIGHT + 3600));
    assert_eq!(next("morning"), Some(MONDAY_EIGHT + 3600));
    assert_eq!(next("hello"), None);

    // Both come due at 09:00; they wait the window, then one turn
    // hears both, as heiko's.
    f.clock.set(MONDAY_EIGHT + 3600);
    f.tick();
    assert_eq!(f.agent().queued, 2);
    assert!(f.turns().is_empty());
    f.clock.advance(30);
    f.tick();
    let turns = f.turns();
    assert_eq!(turns.len(), 1);
    assert_eq!(turns[0].actor, Actor::direct(f.id()));
    assert_eq!(turns[0].run, format!("chat-of-{}", f.id()));
    assert_eq!(turns[0].model, heiko_agents::default_model());
    assert_eq!(turns[0].effort, heiko_agents::ReasoningEffort::Low);
    let due = (MONDAY_EIGHT + 3600).to_string();
    assert_eq!(
        heard(&turns[0]),
        [
            ("hourly".to_owned(), format!("{{\"due\":{due}}}")),
            ("morning".to_owned(), format!("{{\"due\":{due}}}")),
        ]
    );
    let agent = f.agent();
    assert_eq!(agent.queued, 0);
    assert_eq!(agent.last.unwrap().line, "heard 2 events: hourly, morning");
    assert_eq!(next("hourly"), Some(MONDAY_EIGHT + 2 * 3600));
    assert_eq!(next("morning"), Some(MONDAY_EIGHT + 3600 + 86_400));
}

#[test]
fn a_schedule_missed_while_heiko_was_closed_fires_once() {
    let f = Fixture::new();
    // Even closing immediately after publication cannot lose the first wake.
    assert_eq!(f.trigger("hourly").next(), Some(MONDAY_EIGHT + 3600));
    // heiko closes for five hours and a half.
    f.clock.set(MONDAY_EIGHT + 5 * 3600 + 1800);
    let again = f.restarted();
    block_on_io(again.tick());
    let overview = block_on_io(again.overview());
    assert_eq!(
        overview.agents[0].queued, 2,
        "hourly and morning, once each"
    );
    f.clock.advance(30);
    block_on_io(again.tick());
    let turns = f.turns();
    assert_eq!(turns.len(), 1);
    let due = (MONDAY_EIGHT + 3600).to_string();
    assert_eq!(
        heard(&turns[0]),
        [
            ("hourly".to_owned(), format!("{{\"due\":{due}}}")),
            ("morning".to_owned(), format!("{{\"due\":{due}}}")),
        ],
        "each with the first time it missed"
    );
}

#[test]
fn a_message_from_an_app_reuses_the_agents_chat_and_never_wakes_a_peer() {
    let f = Fixture::new();
    let say = |text: &str| {
        serde_json::from_value::<Act>(
            json!({"act":"for","agent":f.id(),"operation":{"say":text}}),
        )
    };
    assert!(say("  ").is_err());
    let forged = json!({"act":"for","agent":f.id(),"operation":{"say":"Hello"},"run":"chat-of-zeta"});
    assert!(serde_json::from_value::<Act>(forged).is_err());
    assert!(f.agent().chat.is_none());
    for text in ["Add follow-ups", " And a way to export them "] {
        assert!(
            block_on_io(f.agents.act(say(text).unwrap()))
                .unwrap()
                .is_none()
        );
    }
    let chat = format!("chat-of-{}", f.id());
    let chat = chat.as_str();
    assert_eq!(f.agent().chat.as_deref(), Some(chat));
    let sent = f.host.conversation.messages.lock().unwrap();
    let expected = ["Add follow-ups", "And a way to export them"].map(|text| {
        (
            f.id().scope(),
            heiko_agent::tool::RunId(chat.into()),
            text.to_string(),
        )
    });
    assert_eq!(sent.as_slice(), expected);
    assert!(f.turns().is_empty());
}

#[test]
fn a_message_can_say_which_records_it_is_about() {
    let f = Fixture::new();
    let about: heiko_ui_plugin::agents::apps::About =
        serde_json::from_value(json!({
            "app": "customers", "page": "Customers", "record": "customer-2",
            "title": "Orbit Freight",
        }))
        .unwrap();
    let message = heiko_ui_plugin::agents::apps::write_about(
        "Remind me on Saturday",
        std::slice::from_ref(&about),
    );
    let say = json!({"act":"for","agent":f.id(),"operation":{"say":message}});
    block_on_io(f.agents.act(serde_json::from_value(say).unwrap())).unwrap();
    let sent = f.host.conversation.messages.lock().unwrap();
    assert_eq!(
        heiko_ui_plugin::agents::apps::read_about(&sent[0].2),
        ("Remind me on Saturday", vec![about])
    );
}

#[test]
fn commands_wait_for_the_window_and_a_turn_that_is_going() {
    let f = Fixture::new();
    f.tick();
    f.command("ada");
    f.clock.advance(10);
    f.command("grace");
    f.clock.advance(19);
    f.tick();
    assert!(f.turns().is_empty(), "the oldest waited 29 s");

    block_on_io(f.agents.chat(f.id())).unwrap();
    // A turn of it is going: they wait for the next.
    f.host.conversation.running.store(true, Ordering::SeqCst);
    f.clock.advance(1);
    f.tick();
    assert!(f.turns().is_empty());
    assert_eq!(f.agent().status, Status::Working);

    f.host.conversation.running.store(false, Ordering::SeqCst);
    f.tick();
    let turns = f.turns();
    assert_eq!(turns.len(), 1);
    assert_eq!(
        heard(&turns[0]),
        [
            (
                "hello".to_owned(),
                json!({ "args": "ada", "from": "run-1" }).to_string()
            ),
            (
                "hello".to_owned(),
                json!({ "args": "grace", "from": "run-1" }).to_string()
            ),
        ]
    );

    // A command it does not have is refused.
    let error = block_on_io(
        f.agents.act(
            AgentAction::Command {
                command: "bye".into(),
                args: String::new(),
                from: None,
            }
            .for_agent(f.id()),
        ),
    )
    .unwrap_err();
    assert!(error.to_string().contains("no command /bye"), "{error}");
}

#[test]
fn a_turn_that_does_not_start_keeps_its_events_and_tries_again() {
    let f = Fixture::new();
    f.tick();
    f.command("ada");
    f.host.conversation.refuse.store(true, Ordering::SeqCst);
    f.clock.advance(30);
    f.tick();
    assert_eq!(f.agent().queued, 1);
    f.host.conversation.refuse.store(false, Ordering::SeqCst);
    f.clock.advance(10);
    f.tick();
    assert!(f.turns().is_empty(), "it waits before trying again");
    f.clock.advance(20);
    f.tick();
    assert_eq!(f.turns().len(), 1);
    assert_eq!(f.agent().queued, 0);
}

#[test]
fn a_lost_reply_survives_restart_without_replaying_or_swallowing_new_mail() {
    let mut f = Fixture::with(COMMAND_ONLY);
    f.command("first");
    f.host.conversation.lose_reply.store(true, Ordering::SeqCst);
    f.clock.advance(30);
    f.tick();
    assert_eq!(f.agent().queued, 1);
    assert_eq!(f.turns().len(), 1, "the host accepted the first batch");
    f.command("second");
    f.agents = f.restarted();
    assert_eq!(f.agent().queued, 2);
    f.clock.advance(30);
    f.tick();
    assert_eq!(f.turns().len(), 1, "the first batch ran twice");
    assert_eq!(f.agent().queued, 1, "recovery swallowed the new event");
    f.agents = f.restarted();
    f.tick();
    let turns = f.turns();
    assert_eq!(turns.len(), 2);
    assert_eq!(heard(&turns[1]).len(), 1);
    assert!(heard(&turns[1])[0].1.contains("second"));
    assert_ne!(turns[0].request, turns[1].request);
    assert_eq!(f.agent().queued, 0);
}

#[test]
fn a_blocked_offer_rechecks_a_late_receipt_without_reading_every_tick() {
    let mut f = Fixture::with(COMMAND_ONLY);
    let chat = &f.host.conversation;
    f.command("first");
    chat.lose_reply.store(true, Ordering::SeqCst);
    f.clock.advance(30);
    f.tick();
    let accepted = chat.turns.lock().unwrap().pop().unwrap();
    f.delivery(DeliveryControl::Pause);
    f.tick();
    for _ in 0..4 {
        f.clock.advance(1);
        f.tick();
    }
    assert_eq!(chat.lookups.load(Ordering::SeqCst), 1);
    f.agents = f.restarted();
    f.tick();
    assert_eq!(chat.lookups.load(Ordering::SeqCst), 2);
    chat.turns.lock().unwrap().push(accepted);
    f.clock.advance(5);
    f.tick();
    assert_eq!(f.agent().queued, 0);
    assert_eq!(chat.attempts.load(Ordering::SeqCst), 1);
}

#[test]
fn a_stored_receipt_can_clear_the_inbox_while_turns_are_blocked() {
    let blocks: [fn(&Fixture); 4] = [
        |f| {
            f.delivery(DeliveryControl::Pause);
        },
        |f| f.host.charge(f.id(), MONDAY_EIGHT, 1_250_000),
        |f| f.host.usage_unavailable.store(true, Ordering::SeqCst),
        |f| f.host.conversation.running.store(true, Ordering::SeqCst),
    ];
    for block in blocks {
        let mut f = Fixture::with(COMMAND_ONLY);
        f.command("first");
        f.host.conversation.lose_reply.store(true, Ordering::SeqCst);
        f.clock.advance(30);
        f.tick();
        assert_eq!(f.turns().len(), 1);
        f.command("second");
        block(&f);
        f.agents = f.restarted();
        assert_eq!(f.agent().queued, 2);
        f.clock.advance(30);
        f.tick();
        assert_eq!(f.agent().queued, 1, "the stored receipt was ignored");
        f.agents = f.restarted();
        f.tick();
        assert_eq!(
            f.agent().queued,
            1,
            "the block must still apply to new mail"
        );
        assert_eq!(
            f.host.conversation.attempts.load(Ordering::SeqCst),
            1,
            "receipt checks must not resubmit the input"
        );
    }
}

mod changes;

#[test]
fn at_its_cap_it_waits_until_the_person_allows_more() {
    let f = Fixture::new();
    // What it used before the day began does not count.
    f.host.charge(f.id(), MONDAY_EIGHT - 9 * 3600, 4_000_000);
    f.tick();
    assert_eq!(f.agent().used_today, 0);
    f.host.charge(f.id(), MONDAY_EIGHT, 1_250_000);
    f.command("ada");
    f.clock.advance(30);
    f.tick();
    assert!(f.turns().is_empty());
    let agent = f.agent();
    assert_eq!(agent.status, Status::AtCap);
    assert_eq!(agent.used_today, 1_250_000);
    assert_eq!(agent.allowance().limit(), 1_000_000);
    assert_eq!(agent.queued, 1, "events keep waiting");

    block_on_io(f.agents.act(f.allow_more())).unwrap();
    // As much again as its cap.
    assert_eq!(f.agent().allowance().limit(), 2_000_000);
    f.tick();
    assert_eq!(f.turns().len(), 1);

    // A new day: its use starts over, and so does its cap.
    f.clock.advance(86_400);
    f.tick();
    let agent = f.agent();
    assert_eq!(agent.used_today, 0);
    assert_eq!(agent.allowance().limit(), 1_000_000);
}

#[test]
fn a_paused_agent_takes_no_turn() {
    let f = Fixture::new();
    f.tick();
    f.delivery(DeliveryControl::Pause);
    f.command("ada");
    f.clock.advance(60);
    f.tick();
    assert!(f.turns().is_empty());
    assert_eq!(f.agent().status, Status::Paused);
    f.delivery(DeliveryControl::Resume);
    f.tick();
    assert_eq!(f.turns().len(), 1);
}

#[test]
fn registration_keeps_the_selected_settings_and_only_explicit_servers() {
    let f = Fixture::new();
    let settings = Settings {
        model: Some("slow".into()),
        daily_cap: 2_500_000,
        window_secs: 15,
        effort: heiko_agents::ReasoningEffort::High,
    };
    let request = json!({
        "act":"create", "name":"deploy", "purpose":"Review releases",
        "settings": settings
    });
    let mut invalid = request.clone();
    invalid["daily_cap"] = json!(5);
    assert!(serde_json::from_value::<Act>(invalid).is_err());
    let action = serde_json::from_value::<Act>(request).unwrap();
    block_on_io(f.agents.act(action)).unwrap();
    let restored = f.restarted();
    let agent = restored.identity("deploy").unwrap();
    assert_eq!(restored.roster().settings(agent.id), Some(settings));
    assert!(restored.server_access(agent.id).unwrap().servers.is_empty());
}

#[test]
fn registration_needs_neither_a_checkout_nor_a_model_turn() {
    let f = Fixture::new();
    for change in [
        Setting::Model("fast".into()),
        Setting::Effort(heiko_agents::ReasoningEffort::Medium),
        Setting::WindowSecs(15),
    ] {
        block_on_io(f.agents.act(Act::Defaults { change })).unwrap();
    }
    let answer = block_on_io(f.agents.act(Act::Create {
        name: "pr-triage".to_owned().try_into().unwrap(),
        purpose: "Label new pull requests.".to_owned().try_into().unwrap(),
        settings: None,
        servers: ["actions".into()].into(),
    }))
    .unwrap();
    let profile = f.agents.identity("pr-triage").unwrap();
    assert_eq!(answer, Some(json!({"agent":"pr-triage","id":profile.id})));
    let access = f.agents.server_access(profile.id).unwrap();
    assert_eq!(
        access.servers,
        std::collections::BTreeSet::from(["actions".to_owned()])
    );
    assert_eq!(
        f.agents.server_access(f.id()).unwrap().servers,
        std::collections::BTreeSet::from(["github".to_owned()])
    );
    let settings = f.agents.roster().settings(profile.id).unwrap();
    assert_eq!(settings.daily_cap, 1_000_000);
    assert_eq!(settings.window_secs, 15);
    assert_eq!(settings.model.as_deref(), Some("fast"));
    assert_eq!(settings.effort, heiko_agents::ReasoningEffort::Medium);
    assert!(f.turns().is_empty());
    assert!(!f._home.path().join("agents").exists());
    assert!(
        block_on_io(f.agents.overview())
            .agent("pr-triage")
            .unwrap()
            .chat
            .is_none()
    );
    assert!(
        serde_json::from_value::<Act>(
            json!({"act":"create","name":"Not An Agent","purpose":"x"})
        )
        .is_err()
    );
    let next = f.restarted();
    assert_eq!(next.identity("pr-triage").unwrap(), profile);
    assert!(
        block_on_io(
            next.act(
                AgentAction::Delivery(DeliveryControl::Pause)
                    .for_agent(heiko_agents::AgentId::allocate())
            )
        )
        .is_err()
    );
}

#[test]
fn the_person_manages_each_agents_secrets_independently() {
    let f = Fixture::new();
    let names = |f: &Fixture| -> Vec<String> {
        f.agent()
            .secrets
            .into_iter()
            .map(|name| name.as_str().to_owned())
            .collect()
    };
    assert!(names(&f).is_empty());
    // Another agent's key of the same name is not this one's.
    let other = block_on_io(common::register(
        &f.agents,
        "other",
        QUIET,
        Settings::default(),
    ));
    use heiko_ui_plugin::{
        agents::{KeyEdit, KeyWriter},
        credentials::KeyValue,
    };

    let writer = f.agents.downgrade();
    let change = |agent, edit| {
        block_on_io(writer.edit(
            agent,
            "github".to_owned().try_into().unwrap(),
            edit,
        ))
    };
    let add = |text| KeyEdit::Add {
        value: KeyValue::parse(text).unwrap(),
    };
    let replace = || KeyEdit::Replace {
        value: KeyValue::parse("new value").unwrap(),
    };
    assert!(change(heiko_agents::AgentId::allocate(), add("unknown")).is_err());
    change(other, add("another-agents-value")).unwrap();
    assert!(names(&f).is_empty());
    assert!(change(f.id(), replace()).is_err());
    change(f.id(), add("a-value-never-shown")).unwrap();
    assert_eq!(names(&f), ["github"]);
    let shown = serde_json::to_string(&f.agent()).unwrap();
    assert!(!shown.contains("a-value-never-shown"));
    assert!(change(f.id(), add("stale edit")).is_err());
    let read = || {
        block_on_io(f.host.secrets(f.id()).read()).unwrap()["github"].clone()
    };
    assert_eq!(read(), "a-value-never-shown");
    change(f.id(), replace()).unwrap();
    assert_eq!(read(), "new value");
    change(f.id(), KeyEdit::Remove).unwrap();
    assert!(change(f.id(), KeyEdit::Remove).is_err());
    assert!(names(&f).is_empty());

    let other_overview = block_on_io(f.restarted().overview());

    let saved = other_overview.agent("other").unwrap();
    let keys: Vec<_> = saved.secrets.iter().map(|name| name.as_str()).collect();
    assert_eq!(keys, ["github"]);
    // The other agent's key is still its own.
    let other = block_on_io(f.host.secrets(other).read()).unwrap();
    assert_eq!(
        other.get("github").map(String::as_str),
        Some("another-agents-value")
    );
}

/// A tick of `agents`, and the polls it started, to their end.
fn tick_on(agents: &Agents) {
    block_on_io(async {
        agents.tick().await;
        agents.polls_settled().await;
    });
}

fn pulls(numbers: &[u64]) -> Result<Value, String> {
    Ok(numbers.iter().map(|n| json!({ "number": n })).collect())
}

#[test]
fn the_catalog_only_publishes_the_current_trigger_status() {
    let f = Fixture::with(
        r#"
local heiko = require("heiko")
return heiko.agent {
    triggers = {
        repo = { poll = { tool = "mcp__github__pulls", args = { repo = "sensitive_repo" } }, every = "5m", key = "id" },
        docs = { mcp = { server = "github", uri = "files://sensitive_doc" } },
    }
}
"#,
    );
    let overview = block_on_io(f.agents.overview());
    assert_eq!(overview.agents[0].triggers.len(), 2);
    let catalog = serde_json::to_string(&overview).unwrap();
    assert!(!catalog.contains("sensitive_"), "{catalog}");
    assert_eq!(
        serde_json::from_str::<heiko_agents::Overview>(&catalog).unwrap(),
        overview
    );
    let f = Fixture::new();
    f.host
        .answer("mcp__github__list_pull_requests", Err("outage".into()));
    f.tick();
    assert!(f.trigger("pulls").next().is_some());
    assert!(f.trigger("pulls").error().is_some());
    let replace = |rule: &str| {
        let source = format!(
            "local heiko = require('heiko') return heiko.agent {{ triggers = {{pulls={rule}}} }}"
        );
        block_on_io(common::publish(
            &f.agents,
            f.id(),
            common::program(&source),
        ))
        .unwrap();
        let changed = f.trigger("pulls");
        assert_eq!(changed.next(), None);
        assert_eq!(changed.error(), None);
    };
    replace(
        "{ poll = { tool = 'mcp__github__other' }, every = '5m', key = 'id' }",
    );
    replace("{ message = true }");
}

#[test]
fn a_late_poll_cannot_wake_or_advance_a_replacement_program() {
    let f = Fixture::new();
    let tool = "mcp__github__list_pull_requests";
    f.host.answer(tool, pulls(&[1]));
    f.tick();
    f.clock.advance(600);
    let pause = Arc::new(Delay::default());
    *f.host.delay_next_call.lock().unwrap() = Some(pause.clone());
    f.host.answer(tool, pulls(&[1, 2]));
    block_on_io(async {
        f.agents.tick().await;
        tokio::time::timeout(
            std::time::Duration::from_secs(5),
            pause.entered.notified(),
        )
        .await
        .unwrap();
        // The same declarative tool, arguments and key can hide new Luau.
        let replacement = AGENT.replace(
            "every = \"10m\",",
            "every = \"10m\", items = function(pulls) return pulls end,",
        );
        common::publish(&f.agents, f.id(), common::program(&replacement))
            .await
            .unwrap();
        pause.resume.notify_one();
        f.agents.polls_settled().await;
    });
    assert_eq!(f.agent().queued, 0);
    assert_eq!(f.trigger("pulls").next(), Some(MONDAY_EIGHT + 600));
    f.host.answer(tool, pulls(&[1, 3]));
    f.tick();
    assert_eq!(f.agent().queued, 1);
    f.clock.advance(30);
    f.tick();
    assert_eq!(
        heard(&f.turns()[0]),
        [("pulls".into(), json!({"number":3}).to_string())]
    );
}

#[test]
fn a_poll_records_what_is_there_then_fires_what_is_new() {
    let f = Fixture::new();
    let tool = "mcp__github__list_pull_requests";
    f.host.answer(tool, pulls(&[1, 2]));
    let initial = f.agents.kept_writes();
    f.tick();
    // The poll records its baseline. The timers were already armed
    // in the same commit as the program itself.
    assert_eq!(f.agents.kept_writes() - initial, 1);
    // The first poll ran at once, with its args, under the agent's identity.
    // it only recorded what is there.
    let called = f.host.called.lock().unwrap().clone();
    assert_eq!(called.len(), 1);
    assert_eq!(called[0].0, f.id());
    assert_eq!(called[0].1, tool);
    assert_eq!(called[0].2, json!({ "state": "open" }));
    assert_eq!(f.agent().queued, 0);
    assert_eq!(f.trigger("pulls").next(), Some(MONDAY_EIGHT + 600));
    assert_eq!(f.trigger("pulls").error(), None);

    // An idle tick should neither call a tool nor write the inbox.
    f.clock.advance(300);
    f.tick();
    assert_eq!(f.agents.kept_writes() - initial, 1);
    assert_eq!(f.host.called.lock().unwrap().len(), 1);

    // Due: what is new fires, once.
    f.clock.set(MONDAY_EIGHT + 600);
    f.host.answer(tool, pulls(&[1, 2, 3]));
    f.tick();
    assert_eq!(f.agent().queued, 1);
    assert_eq!(f.trigger("pulls").last, Some(MONDAY_EIGHT + 600));
    f.clock.advance(30);
    f.tick();
    let turns = f.turns();
    assert_eq!(turns.len(), 1);
    assert_eq!(
        heard(&turns[0]),
        [("pulls".to_owned(), "{\"number\":3}".to_owned())]
    );
    assert!(
        turns[0].input.text.contains("pulls · poll · pulls:3"),
        "{}",
        turns[0].input.text
    );

    // Seen already: nothing more.
    f.clock.set(MONDAY_EIGHT + 1200);
    f.host.answer(tool, pulls(&[2, 3]));
    f.tick();
    assert_eq!(f.agent().queued, 0);
}

#[test]
fn every_poll_runs_at_once_when_heiko_starts_and_keeps_what_it_saw() {
    let f = Fixture::new();
    let tool = "mcp__github__list_pull_requests";
    f.host.answer(tool, pulls(&[1]));
    f.tick();
    assert_eq!(f.trigger("pulls").next(), Some(MONDAY_EIGHT + 600));

    // heiko starts again two minutes on: the poll is not due, but runs.
    f.clock.advance(120);
    let again = f.restarted();
    f.host.answer(tool, pulls(&[1, 2]));
    tick_on(&again);
    assert_eq!(f.host.called.lock().unwrap().len(), 2);
    // What it saw before heiko closed is still seen: only 2 is new.
    let agent = block_on_io(again.overview()).agents[0].clone();
    assert_eq!(agent.queued, 1);
}

#[test]
fn a_poll_that_fails_says_why_and_waits_longer_after_three() {
    let f = Fixture::new();
    let tool = "mcp__github__list_pull_requests";
    f.host.answer(tool, Err("the server is down".into()));
    f.tick();
    let trigger = f.trigger("pulls");
    assert!(trigger.error().unwrap().contains("tool"));
    assert_eq!(trigger.next(), Some(MONDAY_EIGHT + 600));
    for n in 1..=2 {
        f.clock.set(MONDAY_EIGHT + 600 * n);
        f.tick();
    }
    // Three failures in a row: four intervals, not one.
    assert_eq!(f.trigger("pulls").next(), Some(MONDAY_EIGHT + 1200 + 2400));
    assert_eq!(f.agent().queued, 0);
    // One that works starts over, and only records: what waits is the
    // two schedules due at 09:00 too.
    f.clock.set(MONDAY_EIGHT + 3600);
    f.host.answer(tool, pulls(&[7]));
    f.tick();
    let trigger = f.trigger("pulls");
    assert_eq!(trigger.error(), None);
    assert_eq!(trigger.next(), Some(MONDAY_EIGHT + 3600 + 600));
    assert_eq!(f.agent().queued, 2);
    assert_eq!(f.trigger("pulls").last, None);
}

/// A poll whose `key` fails on one of its items fires none of them, not
/// even the new ones whose keys it read, and says why; what it saw before
/// is still seen.
#[test]
fn a_poll_whose_key_fails_fires_nothing_and_says_why() {
    let source = r#"
local heiko = require("heiko")
return heiko.agent { triggers = {
    pulls = {
      poll = { tool = "mcp__github__list_pull_requests" },
      every = "10m",
      key = function(pr)
        if pr.number == 2 then error("no key here") end
        return pr.number
      end,
    },
  },
}
"#;
    let f = Fixture::with(source);
    let tool = "mcp__github__list_pull_requests";
    f.host.answer(tool, pulls(&[1]));
    f.tick();
    assert_eq!(f.trigger("pulls").error(), None);
    // Due: 3 is new and has a key, but 2's fails.
    f.clock.set(MONDAY_EIGHT + 600);
    f.host.answer(tool, pulls(&[1, 3, 2]));
    f.tick();
    let error = f.trigger("pulls").error().unwrap().to_owned();
    assert!(error.contains("process the result"), "{error}");
    assert!(!error.contains("no key here"));
    assert_eq!(f.agent().queued, 0);
    f.clock.advance(30);
    f.tick();
    assert!(f.turns().is_empty());
    // Once every key reads, what is new since fires, and only that.
    f.clock.set(MONDAY_EIGHT + 1200);
    f.host.answer(tool, pulls(&[1, 3]));
    f.tick();
    assert_eq!(f.trigger("pulls").error(), None);
    assert_eq!(f.agent().queued, 1);
}

#[test]
fn the_launcher_is_issued_only_for_a_registered_agent() {
    let f = Fixture::new();
    let agents = open(f._home.path(), &f.clock, &f.host)
        .with_bwrap(Ok("/bin/bwrap".into()));
    let access = agents.server_access(f.id()).unwrap();
    assert_eq!(access.agent, f.id());
    let sandbox = access.sandbox.unwrap();
    let again = agents.server_access(f.id()).unwrap().sandbox.unwrap();
    assert!(std::sync::Arc::ptr_eq(&sandbox.launcher, &again.launcher));
    let home = f._home.path().join("state/homes").join(f.id().to_string());
    assert_eq!(sandbox.dir, home);
    let launch = block_on_io(sandbox.launcher.launch(&sandbox.dir));
    assert_eq!(launch.prefix.first().unwrap(), "/bin/bwrap");
    assert!(home.exists());
    assert!(
        agents
            .server_access(heiko_agents::AgentId::allocate())
            .is_none()
    );
    assert_eq!(block_on_io(agents.overview()).agents[0].sandbox, None);

    let without = open(f._home.path(), &f.clock, &f.host)
        .with_bwrap(Err("bwrap cannot make a sandbox here".into()));
    assert!(
        without
            .server_access(f.id())
            .unwrap()
            .sandbox
            .unwrap_err()
            .contains("bwrap")
    );
    let problem = block_on_io(without.overview()).agents[0].sandbox.clone();
    let problem = problem.unwrap();
    assert!(
        problem.contains("bwrap cannot make a sandbox here"),
        "{problem}"
    );
}

/// The person's messages to an agent go to the model and effort set for
/// it; another repository's are not the agents' to set.
#[test]
fn turns_use_the_owning_agents_model_and_effort() {
    let f = Fixture::new();
    f.configure(Settings {
        model: Some("gpt-6-sol".into()),
        effort: heiko_agents::ReasoningEffort::High,
        ..Settings::default()
    });
    f.command("Ada");
    f.clock.advance(30);
    f.tick();
    let turns = f.turns();
    assert_eq!(turns[0].model, "gpt-6-sol");
    assert_eq!(turns[0].effort, heiko_agents::ReasoningEffort::High);
}

/// An event's data too large for its message is kept whole as an
/// artifact of the agent's repository, granted to its main chat, and
/// the message names it with its first bytes (ADR 0037).
#[test]
fn data_too_large_for_a_message_is_kept_as_an_artifact() {
    let f = Fixture::new();
    f.tick();
    let long = "x".repeat(heiko_agents::event::INLINE_DATA + 100);
    f.command(&long);
    f.clock.advance(30);
    f.tick();
    let turns = f.turns();
    assert_eq!(turns.len(), 1);
    assert!(
        turns[0].input.text.len() < heiko_agents::event::INLINE_DATA,
        "{}",
        turns[0].input.text.len()
    );
    let heard = heard(&turns[0]);
    let reference: Value = serde_json::from_str(&heard[0].1).unwrap();
    let id = reference["artifact"].as_str().unwrap().to_owned();
    assert_eq!(reference["read_with"], "artifact_read");
    assert!(
        reference["head"]
            .as_str()
            .unwrap()
            .starts_with("{\"args\":\"xxx")
    );
    // Granted to its main chat, as heiko-tools' record, which
    // `artifact_read` folds.
    let grants = f.host.grants.lock().unwrap().clone();
    assert_eq!(grants.len(), 1);
    assert_eq!(grants[0].0, format!("chat-of-{}", f.id()));
    let folded =
        heiko_tools::artifact_grant::fold_grants(&[grants[0].1.clone()])
            .unwrap();
    let grant = &folded[&id];
    assert_eq!(grant.owner_run_id, format!("chat-of-{}", f.id()));
    // The bytes are the event's data, whole.
    let whole = json!({ "args": long, "from": "run-1" }).to_string();
    assert_eq!(grant.artifact.size_bytes(), whole.len() as u64);
    let objects = heiko_agent::tool::RunId(turns[0].run.clone().into())
        .artifact_dir(f._home.path());
    assert!(objects.exists(), "{}", objects.display());
}

/// An agent that only a command wakes, so what it schedules is all that
/// comes due.
const QUIET: &str = r#"
local heiko = require("heiko")
return heiko.agent { triggers = { hello = { command = "hello" } },
}
"#;

fn plan(name: &str, when: Value) -> heiko_agents::Plan {
    try_plan(name, when).unwrap()
}

fn try_plan(name: &str, when: Value) -> Result<heiko_agents::Plan, String> {
    let mut args = json!({ "name": name, "action":"wake", "note": format!("{name}, then") });
    args.as_object_mut()
        .unwrap()
        .extend(when.as_object().unwrap().clone());
    let request = json!({"schedule": {"plan": args}});
    let heiko_ui_plugin::agents::Command::Schedule { plan } =
        serde_json::from_value(request).map_err(|e| e.to_string())?
    else {
        panic!("expected schedule command")
    };
    Ok(plan)
}

/// What a turn's events carried, as JSON.
fn heard_data(turn: &Turn) -> Vec<(String, Value)> {
    heard(turn)
        .into_iter()
        .map(|(trigger, data)| (trigger, serde_json::from_str(&data).unwrap()))
        .collect()
}

#[test]
fn the_ui_reads_every_timer_from_the_live_agent_overview() {
    use heiko_ui_plugin::agents::{Overview, TriggerKind};
    let f = Fixture::new();
    f.tick();
    for (name, timing) in [
        ("ping", json!({"in":"2h"})),
        ("repeat", json!({"every":"15m"})),
        ("standup", json!({"at":"08:30","days":["Mon","Fri"]})),
    ] {
        block_on_io(f.agents.schedule(f.id(), plan(name, timing))).unwrap();
    }
    let actual = block_on_io(f.agents.overview());
    let payload = heiko_ui_plugin::PluginValue::from_json(
        serde_json::to_value(&actual).unwrap(),
    );
    let wire = payload.get::<Overview>();
    assert_eq!(wire, &actual);
    assert!(std::ptr::eq(wire, payload.get::<Overview>()));
    let agent = &wire.agents[0];
    assert_eq!(agent.scheduled.len(), 3);
    assert_eq!(agent.scheduled, actual.agents[0].scheduled);
    let mut labels: Vec<_> = agent
        .triggers
        .iter()
        .filter_map(|trigger| match &trigger.kind {
            TriggerKind::Schedule { cadence, .. } => Some(cadence.label()),
            _ => None,
        })
        .collect();
    labels.sort();
    assert_eq!(labels, ["09:00", "every 1h"]);
}

#[test]
fn an_agent_schedules_itself_once_and_hears_its_note() {
    let f = Fixture::with(QUIET);
    let made = block_on_io(
        f.agents
            .schedule(f.id(), plan("check-pr-412", json!({ "in": "2h" }))),
    )
    .unwrap();
    assert!(!made.replaced);
    assert_eq!(made.scheduled.timer.next, MONDAY_EIGHT + 2 * 3600);
    let shown = f.agent().scheduled;
    assert_eq!(shown.len(), 1);
    assert_eq!(shown[0].name.as_str(), "check-pr-412");
    assert_eq!(f.agent().next(), Some(MONDAY_EIGHT + 2 * 3600));

    f.clock.set(MONDAY_EIGHT + 2 * 3600 - 1);
    f.tick();
    assert_eq!(f.agent().queued, 0);
    f.clock.advance(1);
    f.tick();
    assert_eq!(f.agent().queued, 1);
    assert!(f.agent().scheduled.is_empty(), "once, then it goes");
    f.clock.advance(30);
    f.tick();
    let turns = f.turns();
    assert_eq!(turns.len(), 1);
    assert_eq!(
        turns[0].input.card.events[0].kind,
        heiko_ai::message::EventKind::Scheduled
    );
    assert_eq!(
        heard_data(&turns[0]),
        [(
            "check-pr-412".to_owned(),
            json!({
                "note": "check-pr-412, then",
                "due": MONDAY_EIGHT + 2 * 3600,
                "repeats": false,
            })
        )]
    );
}

#[test]
fn once_on_a_local_date_and_time() {
    let f = Fixture::with(QUIET);
    let made = block_on_io(f.agents.schedule(
        f.id(),
        plan("tomorrow", json!({ "on": "2026-10-13 09:00" })),
    ))
    .unwrap();
    assert_eq!(made.scheduled.timer.next, MONDAY_EIGHT + 86_400 + 3600);
    assert_eq!(
        f.agents.local_time(made.scheduled.timer.next),
        "2026-10-13 09:00"
    );
}

#[test]
fn what_it_schedules_again_and_again_moves_on_and_catches_up_once() {
    let f = Fixture::with(QUIET);
    block_on_io(
        f.agents
            .schedule(f.id(), plan("sweep", json!({ "every": "1h" }))),
    )
    .unwrap();
    block_on_io(f.agents.schedule(
        f.id(),
        plan("standup", json!({ "at": "09:30", "days": ["Mon", "Wed"] })),
    ))
    .unwrap();
    let sweep = f.agent().scheduled[0].timer.id;
    let next = |f: &Fixture| -> Vec<(String, i64)> {
        f.agent()
            .scheduled
            .into_iter()
            .map(|scheduled| {
                (scheduled.name.as_str().to_owned(), scheduled.timer.next)
            })
            .collect()
    };
    assert_eq!(
        next(&f),
        [
            ("sweep".to_owned(), MONDAY_EIGHT + 3600),
            ("standup".to_owned(), MONDAY_EIGHT + 5400),
        ],
        "soonest first"
    );
    f.clock.set(MONDAY_EIGHT + 3600);
    f.tick();
    assert_eq!(next(&f)[0], ("standup".to_owned(), MONDAY_EIGHT + 5400));
    assert_eq!(next(&f)[1], ("sweep".to_owned(), MONDAY_EIGHT + 7200));
    assert_eq!(f.agent().scheduled[1].timer.id, sweep);

    // heiko closes until Tuesday noon: each fires once, and moves past now.
    f.clock.set(MONDAY_EIGHT + 86_400 + 4 * 3600);
    let again = f.restarted();
    block_on_io(again.tick());
    // The first sweep waited long enough: one turn hears it, and what
    // came due while heiko was closed, once each.
    let turns = f.turns();
    assert_eq!(turns.len(), 1);
    assert_eq!(
        heard_data(&turns[0])
            .into_iter()
            .map(|(trigger, data)| (trigger, data["due"].as_i64().unwrap()))
            .collect::<Vec<_>>(),
        [
            ("sweep".to_owned(), MONDAY_EIGHT + 3600),
            ("standup".to_owned(), MONDAY_EIGHT + 5400),
            ("sweep".to_owned(), MONDAY_EIGHT + 7200),
        ]
    );
    let overview = block_on_io(again.overview());
    assert_eq!(overview.agents[0].scheduled[0].timer.id, sweep);
    assert_eq!(
        overview.agents[0]
            .scheduled
            .iter()
            .map(|scheduled| (scheduled.name.as_str(), scheduled.timer.next))
            .collect::<Vec<_>>(),
        [
            ("sweep", MONDAY_EIGHT + 86_400 + 5 * 3600),
            ("standup", MONDAY_EIGHT + 2 * 86_400 + 5400),
        ]
    );
}

/// A one-off comes from a minute to a year ahead (366 days), `in` a
/// duration or `on` a local date and time, and a repeat goes every minute
/// to every year: past either end it is refused, saying which, and
/// nothing is scheduled. Times are drawn at both ends and one either
/// side, and anywhere between.
#[hegel::test(test_cases = 60)]
fn a_schedule_is_kept_from_a_minute_to_a_year_ahead(tc: hegel::TestCase) {
    use hegel::generators as gs;
    const SHORTEST: i64 = 60;
    const LONGEST: i64 = 366 * 86_400;
    let way = tc.draw(gs::sampled_from(vec!["in", "on", "every"]));
    let ahead = if way == "on" {
        // A local time names a minute.
        let (soonest, furthest) = (SHORTEST / 60, LONGEST / 60);
        60 * tc.draw(hegel::one_of!(
            gs::sampled_from(vec![
                -1,
                0,
                soonest - 1,
                soonest,
                soonest + 1,
                furthest - 1,
                furthest,
                furthest + 1,
            ]),
            gs::integers::<i64>()
                .min_value(-10)
                .max_value(furthest + 10),
        ))
    } else {
        tc.draw(hegel::one_of!(
            gs::sampled_from(vec![
                1,
                SHORTEST - 1,
                SHORTEST,
                SHORTEST + 1,
                LONGEST - 1,
                LONGEST,
                LONGEST + 1,
            ]),
            gs::integers::<i64>().min_value(1).max_value(LONGEST + 100),
        ))
    };
    let f = Fixture::with(QUIET);
    let when = match way {
        "on" => json!({ "on": f.agents.local_time(MONDAY_EIGHT + ahead) }),
        "in" => json!({ "in": format!("{ahead}s") }),
        _ => json!({ "every": format!("{ahead}s") }),
    };
    let made = try_plan("x", when)
        .and_then(|parsed| block_on_io(f.agents.schedule(f.id(), parsed)));
    if ahead < SHORTEST {
        tc.event("too soon");
        let why = made.unwrap_err();
        let says = if way != "on" {
            "shorter than a minute"
        } else {
            "a minute from now is the soonest"
        };
        assert!(why.contains(says), "{way} {ahead}: {why}");
        assert!(f.agent().scheduled.is_empty());
    } else if ahead > LONGEST {
        tc.event("too far");
        let why = made.unwrap_err();
        assert!(why.contains("A year ahead is the furthest"), "{why}");
        assert!(f.agent().scheduled.is_empty());
    } else {
        let made = made.unwrap_or_else(|why| panic!("{way} {ahead}: {why}"));
        assert_eq!(made.scheduled.timer.next, MONDAY_EIGHT + ahead);
        assert_eq!(f.agent().scheduled.len(), 1);
    }
}

#[test]
fn invalid_plans_fail_before_the_clock_or_registry_are_needed() {
    for (when, why) in [
        (json!({"on":"tomorrow"}), "YYYY-MM-DD HH:MM"),
        (json!({"in":"9223372036854775807s"}), "A year ahead"),
        (json!({"every":"9223372036854775807s"}), "A year ahead"),
        (json!({"at":"21:60"}), "time of day"),
        (json!({"every":"2m","at":"10:00"}), "one of"),
        (json!({"in":"3m","days":[]}), "weekdays"),
        (json!({"at":"10:00","days":["Foo"]}), "Foo"),
        (json!({}), "one of"),
    ] {
        let error = try_plan("x", when).unwrap_err();
        assert!(error.contains(why), "{error}");
    }
    for name in ["ask", " ", "0bad"] {
        assert!(try_plan(name, json!({"in":"1h"})).is_err());
    }
    for bad in [
        json!({"name":"ping","note":"hi","in":"1h"}),
        json!({"name":"ping","note":"hi","in":"1h","action":"silent"}),
    ] {
        assert!(serde_json::from_value::<heiko_agents::Plan>(bad).is_err());
    }
    assert!(try_plan("Bad name", json!({"in":"1h"})).is_err());
    assert!(try_plan("ok", json!({"in":"1h","next":42})).is_err());
    assert!(try_plan("ok", json!({"in":"1h","note":" "})).is_err());
}

#[test]
fn a_timer_cannot_shadow_a_declared_trigger() {
    let f = Fixture::with(QUIET);
    let reason = block_on_io(
        f.agents.schedule(f.id(), plan("hello", json!({"in":"1h"}))),
    )
    .unwrap_err();
    assert!(reason.contains("trigger of yours"));
    assert!(f.agent().scheduled.is_empty());
}

#[test]
fn a_program_cannot_take_an_existing_timers_name() {
    let f = Fixture::with(QUIET);
    block_on_io(
        f.agents
            .schedule(f.id(), plan("morning", json!({"in":"30m"}))),
    )
    .unwrap();
    let edit: Value = script(
        &f,
        "greet",
        r#"
        local draft = tools.workspace_read({})
        draft.files = tools.program_guide({}).example
        return tools.workspace_save(draft).revision
    "#,
    );
    let reason = call(&f, "program_publish", edit).unwrap_err();
    assert!(reason.contains("timer named `morning`"), "{reason}");
    assert_eq!(f.agent().triggers.len(), 1);
    assert_eq!(f.agent().scheduled.len(), 1);
    f.clock.advance(1800);
    f.tick();
    f.clock.advance(30);
    f.tick();
    assert_eq!(heard_data(&f.turns()[0])[0].1["note"], "morning, then");
}

#[test]
fn a_reused_trigger_name_preserves_both_queued_events_and_blocks_revert() {
    let mut f = Fixture::with(QUIET);
    let installed: Value = script(
        &f,
        "greet",
        r#"
        local draft = tools.workspace_read({})
        draft.files = tools.program_guide({}).example
        return tools.program_publish(tools.workspace_save(draft).revision)
    "#,
    );
    f.tick();
    f.clock.advance(1800);
    f.tick();
    assert_eq!(f.agent().queued, 1);

    let restored: Value = script(
        &f,
        "greet",
        r#"
        return tools.program_revert({version=tools.program_read({}).version})
    "#,
    );
    assert_ne!(restored["version"], installed["version"]);
    // A clock correction lets the new timer hit the same due timestamp.
    f.clock.set(MONDAY_EIGHT);
    block_on_io(
        f.agents
            .schedule(f.id(), plan("morning", json!({"in":"30m"}))),
    )
    .unwrap();
    let reason =
        call(&f, "program_revert", json!({"version":restored["version"]}))
            .unwrap_err();
    assert!(reason.contains("timer named `morning`"), "{reason}");
    f.agents = f.restarted();
    f.clock.advance(1800);
    f.tick();
    assert_eq!(f.agent().queued, 2);
    f.clock.advance(30);
    f.tick();
    let events = heard_data(&f.turns()[0]);
    assert_eq!(events[0].1["due"], MONDAY_EIGHT + 1800);
    assert_eq!(events[1].1["note"], "morning, then");
}

#[test]
fn at_most_a_hundred_and_a_name_again_replaces_it() {
    let f = Fixture::with(QUIET);
    for n in 0..heiko_agents::MAX_SCHEDULED {
        block_on_io(
            f.agents.schedule(
                f.id(),
                plan(&format!("s{n}"), json!({ "in": "1h" })),
            ),
        )
        .unwrap();
    }
    let error = block_on_io(
        f.agents
            .schedule(f.id(), plan("one-more", json!({ "in": "1h" }))),
    )
    .unwrap_err();
    assert!(error.contains("100 scheduled"), "{error}");
    let again = block_on_io(
        f.agents.schedule(f.id(), plan("s7", json!({ "in": "3h" }))),
    )
    .unwrap();
    assert!(again.replaced);
    assert_eq!(f.agent().scheduled.len(), heiko_agents::MAX_SCHEDULED);
    assert_eq!(
        f.agent().scheduled.last().map(|scheduled| (
            scheduled.name.as_str().to_owned(),
            scheduled.timer.next
        )),
        Some(("s7".to_owned(), MONDAY_EIGHT + 3 * 3600))
    );
}

#[test]
fn the_agent_or_the_person_cancels_what_it_scheduled() {
    let f = Fixture::with(QUIET);
    for name in ["one", "two"] {
        block_on_io(
            f.agents.schedule(f.id(), plan(name, json!({ "in": "1h" }))),
        )
        .unwrap();
    }
    assert!(
        block_on_io(
            f.agents
                .unschedule(f.id(), &"one".to_owned().try_into().unwrap())
        )
        .unwrap()
    );
    assert!(
        !block_on_io(
            f.agents
                .unschedule(f.id(), &"one".to_owned().try_into().unwrap())
        )
        .unwrap()
    );
    let cancel = |schedule| {
        block_on_io(
            f.agents
                .act(AgentAction::Unschedule(schedule).for_agent(f.id())),
        )
    };
    let stale = f.agent().scheduled[0].timer.id;
    let replacement = block_on_io(
        f.agents
            .schedule(f.id(), plan("two", json!({ "in": "1h" }))),
    )
    .unwrap()
    .scheduled;
    assert_ne!(replacement.timer.id, stale);
    assert!(cancel(stale).is_err());
    assert_eq!(f.agent().scheduled, vec![replacement.clone()]);
    cancel(replacement.timer.id).unwrap();
    assert!(cancel(replacement.timer.id).is_err());
    f.clock.advance(2 * 3600);
    f.tick();
    assert_eq!(f.agent().queued, 0, "nothing fires once cancelled");
}

/// Calls the agent `greet`'s Luau tool `name` (`plugins/heiko-agents-tools`)
/// against `f.agents` through a real `Agent` loop and the `cmd.agents.*` bridge.
fn call(f: &Fixture, name: &str, args: Value) -> Result<String, String> {
    call_as(f, "greet", name, args).map(|output| output.text_content())
}

fn script<T: serde::de::DeserializeOwned>(
    f: &Fixture,
    owner: &str,
    code: &str,
) -> T {
    use heiko_ai::message::InputBlock;
    let output = call_as(f, owner, "codemode", json!({"code":code})).unwrap();
    // Codemode emits a timing header followed by the script's return value.
    let [_, InputBlock::Text(item)] = output.content.as_slice() else {
        panic!("Expected one result, got {}", output.text_content())
    };
    serde_json::from_str(&item.text)
        .unwrap_or_else(|e| panic!("{e}: {}", output.text_content()))
}

#[test]
fn a_learned_skill_survives_sessions_and_is_private_to_its_owner() {
    use heiko_luau_plugins::names::SKILLS;
    use heiko_ui_plugin::Scope;

    let f = Fixture::with(QUIET);
    let peer = block_on_io(common::register(
        &f.agents,
        "peer",
        QUIET,
        Settings::default(),
    ));
    let name = json!({"name": "check-invoices"});
    let saved = call(
        &f,
        "save_skill",
        json!({
            "name": "check-invoices",
            "description": "Check: \"paid\" receipts",
            "instructions": "Use the dandelion ledger."
        }),
    )
    .unwrap();
    assert!(saved.contains("/home/agent/skills/check-invoices/SKILL.md"));
    assert!(
        call(&f, "skill", name.clone())
            .unwrap()
            .contains("Use the dandelion ledger.")
    );
    assert!(call_as(&f, "peer", "skill", name).is_err());
    let query = json!({"query": "dandelion"});
    assert!(
        call(&f, "search_skills", query.clone())
            .unwrap()
            .contains("check-invoices")
    );
    assert!(
        !call_as(&f, "peer", "search_skills", query)
            .unwrap()
            .text_content()
            .contains("check-invoices")
    );
    let registry = tool_registry(&f, &[SKILLS]);
    for (owner, visible) in [
        (f.id().scope(), true),
        (peer.scope(), false),
        (heiko_ui_plugin::sample::CEO, false),
    ] {
        let values = block_on_io(registry.owner_data(owner));
        let skills = &values.0[SKILLS];
        assert_eq!(skills["commands"]["check-invoices"].is_string(), visible);
        assert!(!skills.to_string().contains("dandelion"));
        let page = block_on_io(registry.page(
            SKILLS,
            "library",
            Scope::Owner(owner),
            &Default::default(),
            false,
            &Default::default(),
        ))
        .value()
        .to_string();
        assert!(page.contains("What it is for"), "{page}");
        assert_eq!(page.contains("check-invoices"), visible, "{page}");
    }
}

/// Found with 77 skills in `~/.agents/skills` and no agent offered one: only
/// the workspace that belonged to nobody read them (ADR 0094).
#[test]
fn every_agent_has_the_persons_skills_and_changes_none() {
    use heiko_luau_plugins::names::SKILLS;

    let f = Fixture::with(QUIET);
    let peer = block_on_io(common::register(
        &f.agents,
        "peer",
        QUIET,
        Settings::default(),
    ));
    let given = f._home.path().join("person-skills/humanizer/SKILL.md");
    std::fs::create_dir_all(given.parent().unwrap()).unwrap();
    let text = "---\ndescription: Edits prose\n---\nCut the filler.";
    std::fs::write(&given, text).unwrap();
    let name = json!({"name": "humanizer"});
    let query = json!({"query": "filler"});
    for owner in ["greet", "peer"] {
        let call = |tool, args: &Value| {
            call_as(&f, owner, tool, args.clone())
                .unwrap()
                .text_content()
        };
        assert!(call("skill", &name).contains("Cut the filler."));
        assert!(call("search_skills", &query).contains("humanizer"));
    }
    let own = json!({
        "name": "humanizer",
        "description": "Edits prose our way",
        "instructions": "Keep the jokes."
    });
    call(&f, "save_skill", own).unwrap();
    assert!(
        call(&f, "skill", name.clone())
            .unwrap()
            .contains("Keep the jokes.")
    );
    let others = call_as(&f, "peer", "skill", name).unwrap().text_content();
    assert!(others.contains("Cut the filler."), "{others}");
    assert_eq!(std::fs::read_to_string(&given).unwrap(), text);

    let registry = tool_registry(&f, &[SKILLS]);
    for (owner, about) in [
        (f.id().scope(), "Edits prose our way"),
        (peer.scope(), "Edits prose"),
    ] {
        let values = block_on_io(registry.owner_data(owner));
        assert_eq!(values.0[SKILLS]["commands"]["humanizer"], about);
    }
}

#[cfg(unix)]
#[test]
fn a_skill_can_load_a_reference_in_codemode_without_a_checkout() {
    use std::{fs, os::unix::fs::symlink};
    let f = Fixture::with(QUIET);
    block_on_io(common::register(
        &f.agents,
        "peer",
        QUIET,
        Settings::default(),
    ));
    let home = f.agents.roster().home(f.id()).unwrap();
    let dir = home.join("skills/triage");
    let refs = dir.join("references");
    fs::create_dir_all(&refs).unwrap();
    fs::write(
        dir.join("SKILL.md"),
        "---\ndescription: Check incidents\n---\nUse the escalation guide.",
    )
    .unwrap();
    fs::write(refs.join("guide.md"), "Escalate urgent reports.").unwrap();
    symlink(dir.join("SKILL.md"), refs.join("escape.md")).unwrap();
    let response: Value = script(
        &f,
        "greet",
        r#"
        local private = tools.skill({name="triage", reference="references/guide.md"})
        local public = tools.skill({name="heiko-agents", reference="references/checks.md"})
        return { private.instructions, string.match(public.instructions, "^[^\n]+") }
    "#,
    );
    assert_eq!(
        response,
        json!(["Escalate urgent reports.", "# Check for new failures"])
    );
    let read = |owner, reference| {
        call_as(
            &f,
            owner,
            "skill",
            json!({"name":"triage","reference":reference}),
        )
    };
    assert!(read("peer", "references/guide.md").is_err());
    assert!(read("greet", "references/escape.md").is_err());
    assert!(read("greet", "references/../SKILL.md").is_err());
}

#[cfg(unix)]
#[test]
fn workspace_context_survives_restart_and_only_appears_on_its_owners_page() {
    use heiko_luau_plugins::names::MEMORY;
    use heiko_ui_plugin::Scope;

    let mut f = Fixture::with(QUIET);
    let peer = block_on_io(common::register(
        &f.agents,
        "peer",
        QUIET,
        Settings::default(),
    ));
    let fact = "Orbit renews in May.";
    let registry = tool_registry(&f, &[MEMORY]);
    call_with(
        &f,
        registry,
        "greet",
        "memory_context",
        json!({"previous":"", "text":fact}),
    )
    .unwrap();
    let home = f.agents.roster().home(f.id()).unwrap();
    assert_eq!(
        std::fs::read_to_string(home.join("memory/context.md")).unwrap(),
        fact
    );

    f.agents = f.restarted();
    let registry = tool_registry(&f, &[MEMORY]);
    let read = |owner| {
        call_with(&f, registry.clone(), owner, "memory_context", json!({}))
            .unwrap()
            .text_content()
    };
    assert_eq!(read("greet"), fact);
    assert_eq!(read("peer"), "No workspace context yet.");
    for (scope, _title, visible) in [
        (Scope::Owner(f.id().scope()), "Memory", true),
        (Scope::Owner(peer.scope()), "Memory", false),
        (Scope::Owner(heiko_ui_plugin::sample::CEO), "Memory", false),
        (Scope::App, "Your notes", false),
    ] {
        let page = block_on_io(registry.page(
            MEMORY,
            "notes",
            scope,
            &Default::default(),
            false,
            &Default::default(),
        ))
        .value()
        .to_string();
        assert!(page.contains("Wake view"), "{page}");
        assert_eq!(page.contains(fact), visible, "{page}");
    }
}

mod app_polls;
mod github_polls;
mod live;
mod reminders;
mod workspace;

fn tool_registry(
    f: &Fixture,
    packages: &[&str],
) -> heiko_luau_plugins::registry::Registry {
    local_registry(f._home.path(), Arc::new(f.agents.downgrade()), packages)
}

fn local_registry(
    home: &Path,
    control: Arc<dyn heiko_ui_plugin::agents::AgentsControl>,
    packages: &[&str],
) -> heiko_luau_plugins::registry::Registry {
    use heiko_luau_plugins::{built_in, registry::Registry, runtime::load};

    let built_in = packages
        .iter()
        .map(|name| {
            block_on_io(load(name, built_in::files(name).unwrap())).unwrap()
        })
        .collect();
    let dir = home.join("plugins");
    let registry = Registry::at(
        dir.clone(),
        dir.join("allowed"),
        || {},
        heiko_luau_plugins::registry::Setup {
            built_in,
            skills: Some(home.join("person-skills")),
            ..Default::default()
        },
    );
    registry.bind_services(
        &heiko_ui_plugin::Services::default()
            .offer(heiko_ui_plugin::services::names::AGENTS, control),
    );
    block_on_io(registry.load_built_in());
    registry
}

fn call_as(
    f: &Fixture,
    owner: &str,
    name: &str,
    args: Value,
) -> Result<Arc<heiko_agent::tool::ToolOutput>, String> {
    use heiko_luau_plugins::names::{AGENTS_TOOLS, SKILLS};

    call_with(
        f,
        tool_registry(f, &[AGENTS_TOOLS, SKILLS]),
        owner,
        name,
        args,
    )
}

fn local_plugin(
    registry: heiko_luau_plugins::registry::Registry,
    context: &heiko_ui_plugin::RunCtx,
) -> heiko_luau_plugins::agent::LuauPlugins {
    use heiko_luau_plugins::agent::{Bindings, Dispatch, LuauPlugins};
    LuauPlugins::new(
        block_on_io(registry.active()),
        context,
        Bindings {
            searches: Some(registry.searches()),
            stores: Some(registry.stores()),
            folders: registry.folders(None),
            dispatch: Some(Dispatch {
                registry,
                chats: None,
            }),
            ..Default::default()
        },
    )
}

fn call_with(
    f: &Fixture,
    registry: heiko_luau_plugins::registry::Registry,
    owner: &str,
    name: &str,
    args: Value,
) -> Result<Arc<heiko_agent::tool::ToolOutput>, String> {
    use futures_util::StreamExt;
    use heiko_agent::{agent::Agent, event::RunEvent};
    use heiko_testing::scripted::ScriptedModel;

    let plugin = local_plugin(
        registry,
        &heiko_ui_plugin::RunCtx::new(
            f.agents.identity(owner).unwrap().into(),
            "test",
        ),
    );
    let tool_name = name.to_owned();
    let model = ScriptedModel::new()
        .turn(move |t| t.tool_call(&tool_name, args))
        .turn(|t| t.text("done"));
    let mut agent = Agent::new(model).plugin(plugin);
    if name == "codemode" {
        agent = agent.plugin(heiko_codemode::Codemode::default());
    }
    block_on_io(async move {
        let store = heiko_store_sqlite::memory().await.unwrap();
        let mut run = agent.start("run", &store);
        let mut result = None;
        {
            let mut events = run.events();
            while let Some(event) = events.next().await {
                if let RunEvent::ToolEnd {
                    parent: None,
                    output,
                    is_error,
                    ..
                } = event
                {
                    result = Some(if is_error {
                        Err(output.text_content())
                    } else {
                        Ok(output)
                    });
                }
            }
        }
        let _ = run.outcome().await;
        result.expect("tool call produced ToolEnd")
    })
}

#[test]
fn the_tools_say_what_was_scheduled_in_local_time() {
    let f = Fixture::with(QUIET);
    assert_eq!(
        call(&f, "scheduled", json!({})).unwrap(),
        "It is 2026-10-12 08:00. No timers are scheduled. Check program_read for polls."
    );
    assert_eq!(
        call(
            &f,
            "schedule",
            json!({ "name": "recheck", "action":"wake", "note": "Did #412 merge?", "in": "90m" })
        )
        .unwrap(),
        "Scheduled `recheck`: once, next 2026-10-12 09:30. It comes as an \
         event `recheck · scheduled`."
    );
    assert_eq!(
        call(
            &f,
            "schedule",
            json!({ "name": "recheck", "action":"wake", "note": "Did #412 merge?", "at": "17:00",
                    "days": ["Mon", "Fri"] })
        )
        .unwrap(),
        "Replaced `recheck`: 17:00 Mon Fri, next 2026-10-12 17:00. It comes \
         as an event `recheck · scheduled`."
    );
    assert_eq!(
        call(&f, "scheduled", json!({})).unwrap(),
        "It is 2026-10-12 08:00. 1 of the 100 you may have:\n\
         - recheck · 17:00 Mon Fri · next 2026-10-12 17:00 · Did #412 merge?"
    );
    assert!(
        call(
            &f,
            "schedule",
            json!({ "name": "x", "action":"wake", "note": "n", "when": "1h" })
        )
        .is_err(),
        "an argument it does not know"
    );
    assert_eq!(
        call(&f, "unschedule", json!({ "name": "recheck" })).unwrap(),
        "Cancelled `recheck`."
    );
    assert_eq!(
        call(&f, "unschedule", json!({ "name": "recheck" })).unwrap(),
        "Nothing is scheduled as `recheck`."
    );
}

/// An agent with only a command trigger, so schedules don't interleave
/// unpredictably with the exact command queue model.
const COMMAND_ONLY: &str = r#"
local heiko = require("heiko")
return heiko.agent { triggers = {
    hello = { command = "hello", hint = "<who>" },
  },
}
"#;

#[test]
fn a_charge_during_setup_blocks_the_offer_until_more_is_allowed() {
    let f = Fixture::with(COMMAND_ONLY);
    f.configure(Settings {
        daily_cap: 1_000,
        ..Settings::default()
    });
    f.command("late charge");
    f.clock.advance(30);
    let delay = f.host.conversation.delay.get_or_init(Delay::default);
    let counts = || f.host.counts.load(Ordering::SeqCst);
    block_on_io(async {
        let charge = async {
            delay.entered.notified().await;
            assert_eq!(counts(), 0, "setup must not pre-authorize a start");
            f.host.charge(f.id(), MONDAY_EIGHT, 1_000);
            delay.resume.notify_one();
        };
        tokio::join!(f.agents.tick(), charge);
    });
    assert_eq!(f.agent().status, Status::AtCap);
    f.clock.advance(1);
    f.tick();
    assert_eq!(counts(), 1);
    assert!(f.turns().is_empty());
    assert_eq!(f.agent().queued, 1);
    block_on_io(f.agents.act(f.allow_more())).unwrap();
    f.tick();
    assert_eq!(counts(), 2);
    assert_eq!(f.agent().queued, 0);
    assert_eq!(f.turns().len(), 1);
    // Identical words may still start a distinct, independently queued turn.
    f.command("late charge");
    f.clock.advance(30);
    f.tick();
    let turns = f.turns();
    assert_eq!(turns.len(), 2);
    assert_ne!(turns[0].request, turns[1].request);
}

#[test]
fn blocked_work_uses_display_ttl_but_a_start_always_counts_again() {
    let f = Fixture::with(COMMAND_ONLY);
    f.configure(Settings {
        daily_cap: 1_000,
        window_secs: 10,
        ..Settings::default()
    });
    f.command("cmd-1");
    f.tick();
    assert_eq!(f.agent().status, Status::Waiting);
    f.host.charge(f.id(), MONDAY_EIGHT, 1_000);
    let counts = || f.host.counts.load(Ordering::SeqCst);
    f.clock.advance(9);
    f.tick();
    assert_eq!(counts(), 1, "inside the batching window");
    f.clock.advance(1);
    f.tick();
    let agent = f.agent();
    assert_eq!(agent.status, Status::AtCap);
    assert_eq!(agent.used_today, 1_000);
    assert_eq!(agent.queued, 1);
    assert_eq!(counts(), 2, "fresh count before starting");
    f.clock.advance(29);
    f.tick();
    assert_eq!(counts(), 2, "the cap blocks the start");
    f.clock.advance(1);
    f.tick();
    assert_eq!(counts(), 3, "the display count expired");
    f.clock.advance(-1);
    f.tick();
    assert_eq!(counts(), 4, "a future sample expired");
}

/// Real `#[hegel::state_machine]` model for `Agents`: interleaves command
/// arrival, clock advances, ticks, pause/resume, running/refusing turns,
/// token charges, extra-cap grants, and host restarts against a reference
/// model of coalescing, daily caps, and crash-safe at-least-once delivery.
struct AgentsLifecycleMachine {
    fixture: Fixture,
    /// Queued command payloads in arrival order with their enqueue timestamp.
    queue: Vec<(i64, String)>,
    offered: Option<usize>,
    paused: bool,
    running: bool,
    refuse: bool,
    no_chat: bool,
    retry_at: Option<i64>,
    /// Total tokens recorded in host charges today.
    charged_today: u64,
    /// Cached daily usage inside `Agents`, refreshed on `tick()` every
    /// 30s and immediately before a turn can start.
    observed_used: u64,
    counted_at: Option<i64>,
    cap_today: u64,
    daily_cap: u64,
    window_secs: i64,
    next_id: usize,
    /// All delivered command payloads observed in turns so far.
    delivered: Vec<String>,
}

impl AgentsLifecycleMachine {
    fn new() -> Self {
        let fixture = Fixture::with(COMMAND_ONLY);
        let settings = Settings {
            daily_cap: 1_000,
            window_secs: 10,
            ..Settings::default()
        };
        fixture.configure(settings.clone());
        block_on_io(fixture.agents.chat(fixture.id())).unwrap();
        Self {
            fixture,
            queue: Vec::new(),
            offered: None,
            paused: false,
            running: false,
            refuse: false,
            no_chat: false,
            retry_at: None,
            charged_today: 0,
            observed_used: 0,
            counted_at: None,
            cap_today: settings.daily_cap,
            daily_cap: settings.daily_cap,
            window_secs: settings.window_secs as i64,
            next_id: 0,
            delivered: Vec::new(),
        }
    }

    fn now(&self) -> i64 {
        heiko_agents::clock::Clock::now(self.fixture.clock.as_ref())
    }
}

#[hegel::state_machine]
impl AgentsLifecycleMachine {
    #[rule]
    fn enqueue_command(&mut self, _tc: hegel::TestCase) {
        self.next_id += 1;
        let payload = format!("cmd-{}", self.next_id);
        self.fixture.command(&payload);
        self.queue.push((self.now(), payload));
    }

    #[rule]
    fn advance_time(&mut self, tc: hegel::TestCase) {
        use hegel::generators as gs;
        // Stay within the same UTC day so daily-cap accounting is unambiguous.
        let step = tc.draw(gs::sampled_from(vec![1i64, 5, 10, 30, 60]));
        self.fixture.clock.advance(step);
    }

    #[rule]
    fn pause_or_resume(&mut self, tc: hegel::TestCase) {
        self.paused = tc.draw(hegel::generators::booleans());
        self.fixture.delivery(if self.paused {
            DeliveryControl::Pause
        } else {
            self.retry_at = None;
            DeliveryControl::Resume
        });
    }

    #[rule]
    fn toggle_running_or_refuse(&mut self, tc: hegel::TestCase) {
        self.running = tc.draw(hegel::generators::booleans());
        self.refuse = tc.draw(hegel::generators::booleans());
        self.fixture
            .host
            .conversation
            .running
            .store(self.running, Ordering::SeqCst);
        self.fixture
            .host
            .conversation
            .refuse
            .store(self.refuse, Ordering::SeqCst);
    }

    /// The agent's chat comes and goes: while it is gone, a turn due
    /// waits and is tried again later, nothing taken from the queue.
    #[rule]
    fn chat_comes_or_goes(&mut self, tc: hegel::TestCase) {
        self.no_chat = tc.draw(hegel::generators::booleans());
        self.fixture
            .host
            .conversation
            .no_chat
            .store(self.no_chat, Ordering::SeqCst);
    }

    #[rule]
    fn charge_tokens(&mut self, tc: hegel::TestCase) {
        let tokens =
            tc.draw(hegel::generators::sampled_from(vec![200u64, 500, 1_000]));
        let now = self.now();
        self.fixture.host.charge(self.fixture.id(), now, tokens);
        self.charged_today += tokens;
    }

    #[rule]
    fn allow_more(&mut self, _tc: hegel::TestCase) {
        block_on_io(self.fixture.agents.act(self.fixture.allow_more()))
            .unwrap();
        self.cap_today += self.daily_cap;
    }

    #[rule]
    fn tick(&mut self, _tc: hegel::TestCase) {
        let before = self.fixture.turns().len();
        self.fixture.tick();
        let now = self.now();
        let oldest = self.queue.first().map(|(at, _)| *at);
        let waited = oldest.is_some_and(|at| now >= at + self.window_secs);
        let retry_ok = self.retry_at.is_none_or(|at| now >= at);
        let ready = waited && retry_ok && !self.paused && !self.running;
        let stale = self.counted_at.is_none_or(|at| now - at >= 30);
        let should_try =
            ready && (stale || self.observed_used < self.cap_today);
        let admission = should_try && !self.no_chat && !self.refuse;
        if admission || (stale && !should_try) {
            self.observed_used = self.charged_today;
            self.counted_at = Some(now);
        }

        let turns = self.fixture.turns();
        if should_try && !self.no_chat {
            // Once submitted, a retry can only acknowledge that prefix.
            self.offered.get_or_insert(self.queue.len());
        }
        if admission && self.observed_used < self.cap_today {
            assert_eq!(
                turns.len(),
                before + 1,
                "expected turn delivery at {now}"
            );
            let mut lines = turns[before].input.text.lines().skip(1);
            let expected: Vec<String> = self
                .queue
                .drain(..self.offered.take().unwrap())
                .map(|(_, payload)| payload)
                .collect();
            for want in &expected {
                assert!(
                    lines.next().unwrap().starts_with("- hello · command · ")
                );
                let data: Value =
                    serde_json::from_str(lines.next().unwrap()).unwrap();
                assert_eq!(data["args"], *want);
            }
            assert!(lines.next().is_none());
            self.delivered.extend(expected);
            self.retry_at = None;
        } else {
            assert_eq!(
                turns.len(),
                before,
                "unexpected turn delivery at {now} (paused={}, running={}, refuse={}, used={}, cap={})",
                self.paused,
                self.running,
                self.refuse,
                self.observed_used,
                self.cap_today
            );
            if should_try && (self.refuse || self.no_chat) {
                self.retry_at = Some(now + 30);
            }
        }
    }

    #[rule]
    fn restart_host(&mut self, _tc: hegel::TestCase) {
        self.fixture.agents = self.fixture.restarted();
        // In-memory usage cache resets until the next tick; persisted queue &
        // retry_at survive on disk.
        self.observed_used = 0;
        self.counted_at = None;
    }

    #[invariant(always_run)]
    fn queue_and_status_match_model(&self, _tc: hegel::TestCase) {
        let agent = self.fixture.agent();
        assert_eq!(agent.queued, self.queue.len(), "queued count mismatch");
        let expected_status = if self.paused {
            Status::Paused
        } else if self.running {
            Status::Working
        } else if self.observed_used >= self.cap_today {
            Status::AtCap
        } else {
            Status::Waiting
        };
        assert_eq!(agent.status, expected_status);
    }
}

#[hegel::test(test_cases = 15)]
fn agents_lifecycle_state_machine(tc: hegel::TestCase) {
    hegel::stateful::machine(AgentsLifecycleMachine::new())
        .steps(12)
        .run(tc);
}

#[hegel::test(profile = "nightly_slow")]
#[ignore = "nightly"]
fn agents_lifecycle_state_machine_nightly(tc: hegel::TestCase) {
    hegel::stateful::machine(AgentsLifecycleMachine::new())
        .steps(24)
        .run(tc);
}

#[test]
fn a_reminder_survives_the_chat_and_catches_up_once_without_a_turn() {
    let f = Fixture::with(QUIET);
    let reply = call(
        &f,
        "schedule",
        json!({
            "name":"stretch","note":"Stretch","every":"15m","action":"notify"
        }),
    )
    .unwrap();
    assert!(reply.contains("notification"), "{reply}");
    assert!(call(&f, "scheduled", json!({})).unwrap().contains("notify"));
    f.host.conversation.no_chat.store(true, Ordering::SeqCst);
    f.clock.advance(4 * 900 + 60);
    let agents = f.restarted();
    tick_on(&agents);
    assert_eq!(
        agents.kept_writes(),
        1,
        "one write for the timer and notice"
    );
    let next = f.restarted();
    tick_on(&next);
    let state = block_on_io(next.overview()).agents.remove(0);
    assert_eq!(state.notices.len(), 1);
    assert_eq!(state.notices[0].text.as_str(), "Stretch");
    assert_eq!(state.scheduled[0].timer.next, MONDAY_EIGHT + 5 * 900);
    assert_eq!(state.queued, 0);
    f.clock.advance(840);
    tick_on(&next);
    let refreshed = block_on_io(next.waiting(f.id())).unwrap();
    assert_eq!(refreshed.len(), 1);
    assert_ne!(refreshed[0].id, state.notices[0].id);
    assert_eq!(refreshed[0].at, MONDAY_EIGHT + 5 * 900);
    assert!(f.turns().is_empty());
}

#[test]
fn pause_and_a_failed_commit_do_not_consume_a_one_shot_reminder() {
    let f = Fixture::with(QUIET);
    block_on_io(
        f.agents.schedule(
            f.id(),
            plan("alarm", json!({"in":"1m","action":"notify"})),
        ),
    )
    .unwrap();
    f.delivery(DeliveryControl::Pause);
    f.clock.advance(60);
    f.tick();
    assert!(f.agent().notices.is_empty());
    f.delivery(DeliveryControl::Resume);
    let path = f._home.path().join(format!("state/agents/{}.json", f.id()));
    let saved = path.with_extension("saved");
    std::fs::rename(&path, &saved).unwrap();
    std::fs::create_dir(&path).unwrap();
    f.tick();
    assert!(f.agent().notices.is_empty());
    assert_eq!(f.agent().scheduled.len(), 1);
    std::fs::remove_dir(&path).unwrap();
    std::fs::rename(&saved, &path).unwrap();
    f.tick();
    let state = block_on_io(f.restarted().overview()).agents.remove(0);
    assert!(state.scheduled.is_empty());
    assert_eq!(state.notices.len(), 1);
    assert_eq!(state.queued, 0);
    assert!(f.turns().is_empty());
}

#[test]
fn a_stalled_turn_leaves_peers_free_across_clock_ticks() {
    let source =
        r#"return require("heiko").agent {triggers={hello={command="hello"}}}"#;
    let f = Fixture::with(source);
    block_on_io(common::register(
        &f.agents,
        "zeta",
        source,
        Settings::default(),
    ));
    let delay = f.host.conversation.delay.get_or_init(Delay::default);
    let hello = |agent: &str, who: &str| {
        AgentAction::Command {
            command: "hello".into(),
            args: who.to_owned(),
            from: None,
        }
        .for_agent(f.agents.identity(agent).unwrap().id)
    };
    block_on_io(async {
        f.agents.act(hello("greet", "a")).await.unwrap();
        f.agents.act(hello("zeta", "b")).await.unwrap();
        f.clock.advance(30);
        let other = async {
            delay.entered.notified().await;
            delay.peer_started.notified().await;
            // The host accepting a turn precedes the durable dequeue.
            while f
                .agents
                .overview()
                .await
                .agents
                .iter()
                .any(|a| a.name == "zeta" && a.queued != 0)
            {
                tokio::task::yield_now().await;
            }
            f.agents.act(hello("greet", "pending")).await.unwrap();
            f.agents
                .act(
                    AgentAction::Delivery(DeliveryControl::Pause)
                        .for_agent(f.id()),
                )
                .await
                .unwrap();
            f.agents.act(hello("zeta", "c")).await.unwrap();
            f.clock.advance(30);
            f.agents.tick().await;
            assert_eq!(delay.attempts.load(Ordering::SeqCst), 1);
            assert_eq!(
                f.turns()
                    .iter()
                    .map(|turn| turn.actor.id)
                    .collect::<Vec<_>>(),
                [f.agents.identity("zeta").unwrap().id; 2]
            );
            delay.resume.notify_one();
        };
        tokio::time::timeout(std::time::Duration::from_secs(5), async {
            tokio::join!(f.agents.tick(), other);
        })
        .await
        .expect("a stalled agent blocked peer delivery");
        f.agents.tick().await;
        assert_eq!(f.turns().len(), 2);
        let overview = f.agents.overview().await;
        let greet = overview
            .agents
            .iter()
            .find(|agent| agent.id == f.id())
            .unwrap();
        assert_eq!(greet.status, Status::Paused);
        assert_eq!(
            greet.queued, 2,
            "a pause during setup must preserve the entire queue"
        );
    });
}

#[test]
fn an_unreadable_usage_ledger_cannot_authorize_another_turn() {
    let f = Fixture::with(COMMAND_ONLY);
    f.tick();
    f.command("important");
    f.host.usage_unavailable.store(true, Ordering::SeqCst);
    f.clock.advance(30);
    f.tick();
    assert!(
        f.turns().is_empty(),
        "a cached count is not an authorization"
    );
    let failed = f.host.counts.load(Ordering::SeqCst);
    f.clock.advance(1);
    f.tick();
    assert_eq!(f.host.counts.load(Ordering::SeqCst), failed);
    let blocked = f.agent();
    assert_eq!(blocked.queued, 1);
    assert_eq!(
        blocked.status.delivery_control(),
        Status::Working.delivery_control()
    );
    assert!(
        matches!(blocked.status,Status::Broken{error, ..} if error.contains("meter offline"))
    );

    f.delivery(DeliveryControl::Pause);
    let paused = f.agent();
    assert_eq!(
        paused.status.delivery_control(),
        Status::Paused.delivery_control()
    );
    assert!(
        matches!(paused.status,Status::Broken{error, ..} if error.contains("meter offline"))
    );
    f.delivery(DeliveryControl::Resume);
    f.host.usage_unavailable.store(false, Ordering::SeqCst);
    f.tick();
    assert_eq!(f.turns().len(), 1);
    assert_eq!(f.agent().queued, 0);
}

#[test]
fn concurrent_agent_edits_preserve_a_daily_grant_and_survive_restart() {
    use heiko_agents::{ReasoningEffort, Setting};
    let f = Fixture::new();
    let agent = f.id();
    let edit = |change| {
        f.agents
            .act(AgentAction::Configure(change).for_agent(agent))
    };
    let grant = f.allow_more();
    block_on_io(async {
        f.agents.act(grant).await.unwrap();
        tokio::try_join!(
            edit(Setting::Effort(ReasoningEffort::High)),
            edit(Setting::DailyCap(250_000)),
            edit(Setting::WindowSecs(60)),
        )
        .unwrap();
    });
    let next = f.restarted();
    let settings = next.roster().settings(agent).unwrap();
    assert_eq!(settings.effort, ReasoningEffort::High);
    assert_eq!(settings.daily_cap, 250_000);
    assert_eq!(settings.window_secs, 60);
    assert_eq!(settings.model, None);
    let overview = block_on_io(next.overview());
    let saved = overview.agent("greet").unwrap();
    assert_eq!(saved.allowance().limit(), 1_250_000);
    assert_eq!(saved.settings.window_secs, 60);
    f.clock.advance(86_400);
    assert_eq!(
        block_on_io(next.overview())
            .agent("greet")
            .unwrap()
            .allowance()
            .limit(),
        250_000
    );
}

#[test]
fn handoff_tools_address_the_peer_and_report_a_missing_tracker() {
    let f = Fixture::with(QUIET);
    let peers = || script::<Value>(&f, "greet", "return tools.agent_peers({})");
    assert_eq!(peers(), json!([]));
    let recipient = block_on_io(f.agents.roster().create(
        "ui".to_owned().try_into().unwrap(),
        "Make the client accessible".to_owned().try_into().unwrap(),
        ["private-service".to_owned()].into(),
        Settings::default(),
    ))
    .unwrap();
    let role = |name: &str| json!([{"name":name,"purpose":"Make the client accessible"}]);
    assert_eq!(peers(), role("ui"));
    let result = call(
        &f,
        "agent_handoff",
        json!({
            "to":"ui", "key":"nav-22", "brief":{"title":"Fix navigation"}
        }),
    )
    .unwrap();
    let receipt: Value = serde_json::from_str(&result).unwrap();
    assert_eq!(receipt["recipient"], json!(recipient.id));
    assert_eq!(receipt["status"]["kind"], "queued");
    block_on_io(
        f.agents
            .roster()
            .rename(recipient.id, "design".to_owned().try_into().unwrap()),
    )
    .unwrap();
    assert_eq!(peers(), role("design"));
    assert!(call(&f, "agent_send", json!({"to":"ui","text":"Hello"})).is_err());
    f.tick();
    let result = call(&f, "agent_receipt", json!({"key":"nav-22"})).unwrap();
    let pending: Value = serde_json::from_str(&result).unwrap();
    assert_eq!(pending["recipient"], receipt["recipient"]);
    assert_eq!(pending["status"]["kind"], "retrying");
    assert!(
        pending["status"]["error"]
            .as_str()
            .unwrap()
            .contains("Tracker")
    );
    assert_eq!(pending["status"]["at"], MONDAY_EIGHT + 30);
    assert!(f.turns().is_empty());
}

#[test]
fn replaying_an_allowance_grant_never_increases_the_limit_twice() {
    let f = Fixture::new();
    let grant = f.allow_more();
    block_on_io(async {
        let (a, b) = tokio::join!(
            f.agents.act(grant.clone()),
            f.agents.act(grant.clone())
        );
        assert_ne!(a.is_ok(), b.is_ok());
    });
    let restarted = f.restarted();
    assert!(block_on_io(restarted.act(grant)).is_err());
    assert_eq!(
        block_on_io(f.restarted().overview()).agents[0]
            .allowance()
            .limit(),
        2_000_000
    );
}

#[test]
fn an_approval_expires_at_midnight_or_on_a_change_of_budget() {
    let f = Fixture::with(COMMAND_ONLY);
    let grant = f.allow_more();
    f.clock.advance(86_400);
    assert!(block_on_io(f.agents.act(grant)).is_err());
    let fresh = f.allow_more();
    f.configure(Settings {
        daily_cap: 2_000_000,
        ..Settings::default()
    });
    assert!(block_on_io(f.agents.act(fresh)).is_err());
    assert_eq!(f.agent().grant.tokens, 0);
    block_on_io(f.agents.act(f.allow_more())).unwrap();
    assert_eq!(f.agent().allowance().limit(), 4_000_000);
}

#[test]
fn extending_a_zero_or_overflowing_allowance_cannot_create_a_grant() {
    let f = Fixture::new();
    for daily_cap in [0, u64::MAX] {
        f.configure(Settings {
            daily_cap,
            ..Settings::default()
        });
        assert!(block_on_io(f.agents.act(f.allow_more())).is_err());
        assert_eq!(f.agent().grant.tokens, 0);
    }
}

#[test]
fn rollover_expires_a_usage_sample_even_if_it_is_one_second_old() {
    let f = Fixture::with(COMMAND_ONLY);
    let midnight = MONDAY_EIGHT + 16 * 3600;
    f.host.charge(f.id(), midnight - 2, 1_000_000);
    f.clock.set(midnight - 1);
    f.tick();
    assert_eq!(f.agent().status, Status::AtCap);
    f.clock.advance(1);
    assert_eq!(f.agent().used_today, 0);
    f.tick();
    assert_eq!(f.agent().status, Status::Waiting);
}

#[test]
fn an_agent_builds_an_app_from_the_guide_and_uses_it_in_another_session() {
    let f = Fixture::with(QUIET);
    let run = |name, args| {
        let text = call(&f, name, args).unwrap();
        serde_json::from_str::<Value>(&text)
            .unwrap_or_else(|e| panic!("{e}: {text}"))
    };
    let guide = run("app_guide", json!({}));
    let example = &guide["example"];
    let mut draft = run("workspace_read", json!({"app":example["app"]}));
    draft["files"] = example["files"].clone();
    let saved = run("workspace_save", draft);
    let first = run("app_publish", saved["revision"].clone());
    assert_eq!(first["view"]["title"], "Notes");
    assert_eq!(run("app_list", json!({}))[0]["target"], first["target"]);
    let mut saved = run(
        "app_press",
        json!({"target":first["target"],"page":1,"button":1,"fields":{"note":"call Jo"}}),
    );
    // The guide's notes are plain text, with no record to name.
    let changed = saved.as_object_mut().unwrap().remove("changed");
    assert_eq!(changed, Some(json!([])));
    let read = run("app_read", json!({"app":"notes"}));
    assert_eq!(read["data"]["notes"], json!(["call Jo"]));
    assert_eq!(read["app"], saved);
    assert_eq!(read["files"], example["files"]);

    // A person can continue from the version published by the agent.
    let agent = f.agent();
    let [app] = agent.apps.as_slice() else {
        panic!("Expected exactly one app")
    };
    assert_eq!(app.changes.len(), 1);
    let mut shown = json!(app);
    shown.as_object_mut().unwrap().remove("changes");
    assert_eq!(shown, saved);
    let submit = AgentAction::SubmitApp(heiko_agents::apps::Submit {
        target: app.target.clone(),
        page: 1.try_into().unwrap(),
        button: 1.try_into().unwrap(),
        fields: BTreeMap::from([(
            "note".into(),
            "bring lunch".to_string().try_into().unwrap(),
        )]),
    })
    .for_agent(agent.id);
    block_on_io(f.agents.act(submit.clone())).unwrap();
    assert!(block_on_io(f.agents.act(submit)).is_err());
    let latest = &f.agent().apps[0];
    assert_ne!(latest.target, app.target);
    assert_eq!(latest.installation, app.installation);
    let read = run("app_read", json!({"app":"notes"}));
    assert_eq!(read["data"]["notes"], json!(["call Jo", "bring lunch"]));
}

fn daily_app(f: &Fixture) -> heiko_agents::apps::App {
    let code = r#"
local ui = require("heiko").ui
return {
    init = function(ctx) return {started=ctx.today} end,
    update = function(data) return data end,
    view = function(data,ctx)
        return {title=ctx.today, daily=true, pages={{title="Since",body=ui.text(data.started)}}}
    end,
}
"#;
    block_on_io(async {
        let revision = common::save(
            &f.agents,
            f.id(),
            Some("today"),
            json!({"app.luau":code}),
        )
        .await
        .unwrap();
        f.agents
            .registry()
            .publish_app(f.id(), serde_json::from_value(revision).unwrap())
            .await
            .unwrap()
    })
}

#[test]
fn daily_app_views_follow_the_host_calendar_without_starting_a_turn() {
    let f = Fixture::with(QUIET);
    let first = daily_app(&f);
    assert_eq!(first.view.title(), "2026-10-12");
    f.tick();
    assert_eq!(f.agent().apps, std::slice::from_ref(&first));
    f.clock.advance(86_400);
    f.tick();
    let next = &f.agent().apps[0];
    assert_eq!(next.view.title(), "2026-10-13");
    assert_eq!(json!(next.view)["pages"][0]["body"]["text"], "2026-10-12");
    assert_ne!(first.target, next.target);
    assert_eq!(first.installation, next.installation);
    assert!(f.turns().is_empty());
}

#[test]
fn a_daily_app_retries_a_temporary_archive_failure_without_waking_its_owner() {
    let f = Fixture::with(QUIET);
    let first = daily_app(&f);
    f.tick();
    let packages = f._home.path().join("state/packages");
    let offline = packages.with_extension("offline");
    std::fs::rename(&packages, &offline).unwrap();
    f.clock.advance(86_400);
    f.tick();
    std::fs::rename(&offline, &packages).unwrap();
    f.clock.advance(59);
    f.tick();
    assert_eq!(f.agent().apps[0], first);
    f.clock.advance(1);
    f.tick();
    let refreshed = f.agent().apps.remove(0);
    assert_eq!(refreshed.view.title(), "2026-10-13");
    assert_eq!(refreshed.installation, first.installation);
    f.clock.advance(60);
    f.tick();
    assert_eq!(f.agent().apps[0], refreshed);
    assert!(f.turns().is_empty());
}

#[test]
fn an_assignee_returns_work_to_the_original_sender_after_a_rename() {
    let mut f = Fixture::with(QUIET);
    let tracker = common::issue_tracker(f._home.path());
    assert!(f.host.tracker.set(tracker.tracker()).is_ok());
    let original = f.id();
    let assignee = f.create("atlas", "Process orders").id;
    let sent: Value = script(
        &f,
        "greet",
        r#"
        return tools.agent_handoff({to="atlas", key="order", brief={title="Check the order"}})
    "#,
    );
    assert_eq!(sent["status"]["kind"], "queued");
    let request = json!({"sender": original, "key":"order"});
    let response = json!({"request": request, "summary":"Shipped"});
    assert!(call_as(&f, "atlas", "agent_reply", response.clone()).is_err());
    f.tick();
    f.clock.advance(30);
    f.tick();
    let turns = f.turns();
    assert_eq!(turns.len(), 1);
    assert_eq!(turns[0].actor.id, assignee);
    let offer: Value = serde_json::from_str(&heard(&turns[0])[0].1).unwrap();
    assert_eq!(offer["request"], request);
    block_on_io(
        f.agents
            .roster()
            .rename(original, "milo".to_owned().try_into().unwrap()),
    )
    .unwrap();
    let replacement = f.create("greet", "Process orders").id;
    f.agents = f.restarted();
    assert!(call_as(&f, "greet", "agent_reply", response.clone()).is_err());
    // A response at the chain limit is rejected before either the
    // receipt or the sender's inbox commits.
    use heiko_ui_plugin::agents::{Actor, AgentsControl, Hop};
    let blocked = Actor {
        id: assignee,
        via: Some(Hop::LIMIT.try_into().unwrap()),
    };
    let cmd = serde_json::from_value(json!({"reply": response})).unwrap();
    assert!(
        block_on_io(f.agents.downgrade().call(blocked, None, cmd))
            .unwrap_err()
            .contains("Chain limit")
    );
    let code = format!(
        r#"
        local answer = json.decode({})
        assert(tools.agent_reply(answer).submitted)
        return tools.agent_reply(answer)
    "#,
        json!(response.to_string())
    );
    let reply: Value = script(&f, "atlas", &code);
    assert_eq!(reply["submitted"], true);
    assert!(
        call_as(
            &f,
            "atlas",
            "agent_reply",
            json!({"request":request,"summary":"Other"})
        )
        .is_err()
    );
    f.agents = f.restarted();
    let state = block_on_io(f.agents.overview());
    assert_eq!(state.owner(original.scope()).unwrap().queued, 1);
    assert_eq!(state.owner(replacement.scope()).unwrap().queued, 0);
    let answer = json!({"kind":"reply","summary":"Shipped"});
    let receipt: Value =
        script(&f, "milo", r#"return tools.agent_receipt({key="order"})"#);
    assert_eq!(receipt["answer"], answer);
    assert_eq!(json!(state.handoffs[0].delivery)["answer"], answer);
    f.clock.advance(30);
    f.tick();
    let turns = f.turns();
    assert_eq!(turns.len(), 2);
    assert_eq!(turns[1].actor.id, original);
    let result: Value = serde_json::from_str(&heard(&turns[1])[0].1).unwrap();
    assert_eq!(result["answer"], answer);
    assert_eq!(result["key"], "order");
}

/// A teammate's own words from 2026-12-31, split into two paragraphs. The
/// host refused them as an app label: one line of at most 120 bytes.
const PROPOSED: &str = "Added Ready and Done issue counts from live statuses; added searchable purpose/responsibility team column with ‘Purpose not provided’ fallback.\n\nKept four pages, existing data, and coverage caveats. Updated focused status-count test; existing preservation and bounded-render tests remain.";

#[test]
fn a_teammate_can_propose_an_export_but_only_the_owner_can_apply_it() {
    let mut f = Fixture::with(QUIET);
    let tracker = common::issue_tracker(f._home.path());
    assert!(f.host.tracker.set(tracker.tracker()).is_ok());
    f.create("atlas", "Build apps");
    f.create("fern", "Build apps");
    let start = r#"
local draft = tools.workspace_read({app="notes"})
draft.files = tools.app_guide({}).example.files
local app = tools.app_publish(tools.workspace_save(draft).revision)
local current = tools.app_press({target=app.target, page=1, button=1, fields={note="Only the owner sees this"}})
local request = {to="atlas", key="export", brief={title="Export notes as CSV"}, app=current.target}
assert(tools.agent_handoff(request).status.kind == "queued")
local next = tools.app_press({target=current.target, page=1, button=1, fields={note="Edited during handoff"}})
assert(tools.agent_handoff(request).status.kind == "queued")
return next.target
"#;
    let target: Value = script(&f, "greet", start);
    let guessed = json!({"request":{"sender":f.id(),"key":"export"}});
    assert!(call_as(&f, "atlas", "app_checkout", guessed.clone()).is_err());
    f.tick();
    f.clock.advance(30);
    f.tick();
    let turns = f.turns();
    assert_eq!(turns.len(), 1);
    assert_eq!(turns[0].actor.id, f.agents.identity("atlas").unwrap().id);
    let offer: Value = serde_json::from_str(&heard(&turns[0])[0].1).unwrap();
    assert_eq!(offer["app"], "notes");
    assert_eq!(offer["request"], guessed["request"]);
    assert!(offer["issue"].is_string());
    assert!(call_as(&f, "fern", "app_checkout", guessed.clone()).is_err());
    assert!(call_as(&f, "atlas", "app_read", json!({"app":"notes"})).is_err());
    let propose = format!(
        "local request = json.decode({})\nlocal summary = json.decode({})\n",
        json!(offer["request"].to_string()),
        json!(json!(PROPOSED).to_string())
    ) + r#"
local shared = tools.app_checkout({request=request})
assert(shared.data == nil and shared.view == nil and shared.app == "notes")
assert(not pcall(tools.agent_reply, {request=request,summary="No code"}))
assert(not json.encode(shared):find("Only the owner"))
local files = shared.files
files["app.luau"] = "local app = (function()\n" .. files["app.luau"] .. [==[
end)()
local ui = require("heiko").ui
local original = app.view
function app.view(data)
    local view = original(data)
    local page = view.pages[1]
    page.body = ui.stack({page.body,ui.csv("Export CSV","all")})
    return view
end
function app.export(data)
    local rows = array({})
    for _,note in data.notes do table.insert(rows,{note}) end
    return {columns={"Note"},rows=rows}
end
return app
]==]
files["tests/export.luau"] = [==[
local t = require("heiko").test
t.case("each note is a row",function()
    local sheet = require("app").export({notes={"a","b"}})
    t.equal(#sheet.rows,2)
end)
]==]
local args = {request=request,files=files,summary=summary}
assert(tools.app_propose(args).submitted)
assert(tools.app_propose(args).submitted)
return {installed=#tools.app_list({})}
"#;
    let result: Value = script(&f, "atlas", &propose);
    assert_eq!(result, json!({"installed":0}));
    f.agents = f.restarted();
    let owner = block_on_io(f.agents.overview());
    assert_eq!(
        json!(owner.handoffs),
        json!([{
            "sender": f.id(), "recipient": turns[0].actor.id,
            "title": "Export notes as CSV",
            "delivery": {
                "kind": "assigned", "issue": offer["issue"],
                "answer": {"kind": "proposal", "summary": PROPOSED},
            },
        }])
    );
    let owner = owner.owner(f.id().scope()).unwrap();
    assert_eq!(owner.queued, 1, "retry must not duplicate a proposal");
    assert_eq!(json!(owner.apps[0].target), target);
    assert!(owner.apps[0].view.pages()[0].downloads().next().is_none());
    assert!(
        call_as(&f, "atlas", "app_review", json!({"key":"export"})).is_err()
    );
    let review = r#"
local receipt = tools.agent_receipt({key="export"})
assert(receipt.status.kind == "filed" and receipt.answer.kind == "proposal")
assert(receipt.answer.summary:find("^Added Ready and Done"))
assert(tools.app_review({key="export"}).summary == receipt.answer.summary)
local review = tools.app_review({key="export"})
assert(not review.outdated)
local draft = tools.workspace_read({app=review.app})
assert(not review.revision)
draft.files = review.files
local revision = tools.workspace_save(draft).revision
local trial = tools.app_test(revision)
assert(#trial.tests == 2)
assert(json.encode(trial.view):find("Edited during handoff"))
local installed = tools.app_publish(revision)
assert(tools.app_review({key="export"}).outdated)
return installed.target
"#;
    let installed: heiko_agents::apps::Target = script(&f, "greet", review);
    let sheet = block_on_io(f.agents.registry().export_app(
        f.id(),
        heiko_agents::apps::Export {
            target: installed,
            page: 1.try_into().unwrap(),
            download: 1.try_into().unwrap(),
        },
    ))
    .unwrap();
    assert_eq!(
        sheet.csv(),
        "\"Note\"\r\n\"Only the owner sees this\"\r\n\"Edited during handoff\"\r\n"
    );
}

/// `greet` has a notes app with a record of its own, and `atlas` proposed an
/// export for it.
fn a_proposed_export() -> (Fixture, heiko_luau_plugins::registry::Registry) {
    let f = Fixture::with(QUIET);
    let tracker = common::issue_tracker(f._home.path());
    assert!(f.host.tracker.set(tracker.tracker()).is_ok());
    f.create("atlas", "Build apps");
    let start = r#"
local draft = tools.workspace_read({app="notes"})
draft.files = tools.app_guide({}).example.files
local app = tools.app_publish(tools.workspace_save(draft).revision)
local saved = tools.app_press({target=app.target, page=1, button=1, fields={note="Call Ana"}})
tools.agent_handoff({to="atlas", key="export", brief={title="Export notes as CSV"}, app=saved.target})
return {}
"#;
    let _: Value = script(&f, "greet", start);
    f.tick();
    f.clock.advance(30);
    f.tick();
    let propose = format!(
        "local request = {{sender={}, key=\"export\"}}\n",
        json!(f.id())
    ) + r#"
local files = tools.app_checkout({request=request}).files
files["app.luau"] = files["app.luau"]:gsub("Notes", "Calls")
files["tests/calls.luau"] = [==[
local t = require("heiko").test
t.case("the app has a view", function() t.equal(require("app").view ~= nil, true) end)
]==]
return tools.app_propose({request=request, files=files, summary="Notes are calls"})
"#;
    let sent: Value = script(&f, "atlas", &propose);
    assert_eq!(sent["submitted"], true);
    (f, tracker)
}

fn review(
    f: &Fixture,
    review: heiko_agents::apps::Review,
) -> Result<Option<Value>, String> {
    let act = AgentAction::ReviewChange {
        key: "export".to_owned().try_into().unwrap(),
        review,
    };
    block_on_io(f.agents.act(act.for_agent(f.id())))
        .map_err(|error| format!("{error:#}"))
}

fn notes_app(f: &Fixture) -> heiko_agents::apps::App {
    let overview = block_on_io(f.agents.overview());
    overview.owner(f.id().scope()).unwrap().apps[0].clone()
}

#[test]
fn a_person_reads_a_proposed_change_and_publishes_what_they_saw() {
    use heiko_agents::apps::{Drawn, FileChange, Preview, Review};

    let (f, _tracker) = a_proposed_export();
    let app = notes_app(&f);
    let [change] = app.proposed.as_slice() else {
        panic!("one change waits, not {:?}", app.proposed);
    };
    assert_eq!(change.from, f.agents.identity("atlas").unwrap().id);
    assert!(!change.outdated);

    let reply = review(&f, Review::Read).unwrap().unwrap();
    let preview: Preview = serde_json::from_value(reply).unwrap();
    assert_eq!(preview.revision, change.revision);
    let Drawn::View(view) = &preview.drawn else {
        panic!("the change draws");
    };
    assert_eq!(view.title(), "Calls");
    assert!(json!(view).to_string().contains("Call Ana"));
    assert!(preview.tests.iter().all(|test| test.passed));
    let files: Vec<_> = preview
        .files
        .iter()
        .map(|file| (file.path.as_str(), file.kind))
        .collect();
    assert_eq!(
        files,
        [
            ("app.luau", FileChange::Modified),
            ("tests/calls.luau", FileChange::Added),
        ]
    );
    assert!(
        preview.files[0].diff.contains("\n-") && preview.files[0].added > 0
    );
    // Reading changes nothing.
    assert_eq!(json!(notes_app(&f)), json!(app));

    let publish = |revision: &str| {
        review(
            &f,
            Review::Publish {
                revision: revision.into(),
            },
        )
    };
    assert!(publish("another").unwrap_err().contains("Another version"));
    // Records written since the person looked are kept.
    let more = r#"
local app = tools.app_read({app="notes"}).app
return tools.app_press({target=app.target, page=1, button=1, fields={note="Call Rui"}}).target
"#;
    let _: Value = script(&f, "greet", more);
    publish(&change.revision).unwrap();
    let live = notes_app(&f);
    assert_eq!(live.view.title(), "Calls");
    let drawn = json!(live.view).to_string();
    assert!(drawn.contains("Call Ana") && drawn.contains("Call Rui"));
    assert!(live.can_revert && live.proposed.is_empty());
    let read: Value =
        script(&f, "greet", "return tools.app_review({key=\"export\"})");
    assert_eq!(read["published"], true);
}

#[test]
fn a_change_to_an_older_program_waits_for_its_owner_and_cannot_be_published() {
    use heiko_agents::apps::Review;

    let edit = r#"
local draft = tools.workspace_read({app="notes"})
draft.files["app.luau"] = draft.files["app.luau"]:gsub("Notes", "Lines")
return tools.app_publish(tools.workspace_save(draft).revision).target
"#;
    let (f, _tracker) = a_proposed_export();
    let _: Value = script(&f, "greet", edit);
    let app = notes_app(&f);
    assert!(app.proposed[0].outdated);
    let error = review(
        &f,
        Review::Publish {
            revision: app.proposed[0].revision.clone(),
        },
    )
    .unwrap_err();
    assert!(error.contains("changed after this was proposed"), "{error}");
    assert_eq!(notes_app(&f).view.title(), "Lines");
    // The owner read it, so its next program answers it.
    let _: Value =
        script(&f, "greet", "return tools.app_review({key=\"export\"})");
    assert!(notes_app(&f).proposed.is_empty());

    // An owner that read the change and did nothing yet leaves it open.
    let (f, _tracker) = a_proposed_export();
    let _: Value =
        script(&f, "greet", "return tools.app_review({key=\"export\"})");
    assert_eq!(notes_app(&f).proposed.len(), 1);
    let _: Value = script(&f, "greet", edit);
    assert!(notes_app(&f).proposed.is_empty());

    // A dismissed change never comes back.
    let (mut f, _tracker) = a_proposed_export();
    review(&f, Review::Dismiss).unwrap();
    assert!(notes_app(&f).proposed.is_empty());
    let _: Value =
        script(&f, "greet", "return tools.app_review({key=\"export\"})");
    f.agents = f.restarted();
    assert!(notes_app(&f).proposed.is_empty());
}

#[test]
fn codemode_can_publish_edit_and_restore_a_working_app_from_its_guide() {
    let f = Fixture::with(QUIET);
    let script = r#"
local example = tools.app_guide({}).example
local draft = tools.workspace_read({app=example.app})
draft.files = example.files
local revision = tools.workspace_save(draft).revision
local trial = tools.app_test(revision)
assert(trial.view.title == "Notes" and #trial.tests > 0 and trial.target == nil)
assert(#tools.app_list({}) == 0)
local app = tools.app_publish(revision)
local saved = tools.app_press({target=app.target, page=1, button=1, fields={note="Call Ana"}})
local live = tools.app_read({app=app.target.app})
assert(live.data.notes[1] == "Call Ana")
local current = tools.workspace_read({app=example.app})
local files = current.files
files["app.luau"] = files["app.luau"]:gsub("Notes", "Calls")
local edit = tools.workspace_save(current).revision
local preview = tools.app_test(edit)
assert(preview.view.title == "Calls" and json.encode(preview.view):find("Call Ana"))
assert(tools.app_read({app=example.app}).app.target.version == saved.target.version)
local edited = tools.app_publish(edit)
assert(edited.view.title == "Calls")
local restored = tools.app_revert(edited.target)
return {title=restored.view.title, count=#tools.app_read({app=example.app}).data.notes}
"#;
    let result: Value = self::script(&f, "greet", script);
    assert_eq!(result, json!({"title":"Notes","count":1}));
}

#[test]
fn a_new_agent_can_build_and_use_every_example_from_the_apps_skill() {
    use heiko_luau_plugins::packages;
    let root = packages::find()
        .unwrap()
        .join("heiko-skills/skills/heiko-apps");
    let examples = std::fs::read_dir(root.join(packages::EXAMPLES)).unwrap();
    let mut count = 0;
    for entry in examples {
        let name = entry.unwrap().file_name().into_string().unwrap();
        let workflow = std::fs::read_to_string(
            root.join("try").join(format!("{name}.luau")),
        )
        .unwrap();
        let code = format!(
            "local name = {}\n\
             local source = tools.skill_example({{name='heiko-apps', example=name}})\n\
             source.app = name\n{workflow}",
            json!(name)
        );
        let f = Fixture::with(QUIET);
        let agent = f.create("author", "Organize my work");
        let target: heiko_agents::apps::Target =
            script(&f, agent.name.as_str(), &code);
        let after = block_on_io(f.restarted().overview());
        let author = after.owner(agent.id.scope()).unwrap();
        assert_eq!(author.apps.len(), 1);
        assert_eq!(author.apps[0].target, target);
        assert!(
            after
                .agents
                .iter()
                .filter(|a| a.id != agent.id)
                .all(|a| a.apps.is_empty())
        );
        count += 1;
    }
    assert_ne!(count, 0);
}

#[test]
fn an_agent_tests_and_revises_its_own_program_across_sessions() {
    let f = Fixture::with(QUIET);
    let author = f.create("writer", "Plan each day");
    let owner = author.name.as_str();
    let version: Value = script(
        &f,
        owner,
        r#"
local draft = tools.workspace_read({})
draft.files = tools.program_guide({}).example
local revision = tools.workspace_save(draft).revision
local tested = tools.program_test(revision)
assert(#tested.tests == 1 and tested.tests[1].passed)
assert(not tools.program_read({}).installed)
local published=tools.program_publish(revision)
assert(published.installed)
return published
"#,
    );
    let version = version["version"].clone();
    let read = block_on_io(f.restarted().overview());
    let triggers = &read.owner(author.id.scope()).unwrap().triggers;
    assert_eq!(triggers.len(), 3);
    assert_eq!(triggers[1].name, "morning");
    let before = triggers[1].kind.clone();
    let later: Value = script(
        &f,
        owner,
        r#"
local draft=tools.workspace_read({})
local files=draft.files
assert(files["heiko.toml"]==nil)
files["programs/morning-briefing.luau"]=files["programs/morning-briefing.luau"]:gsub("08:30","09:15")
return tools.program_publish(tools.workspace_save(draft).revision)
"#,
    );
    let later = later["version"].clone();
    assert_ne!(version, later);
    assert!(
        call_as(&f, owner, "program_revert", json!({"version":version}))
            .unwrap_err()
            .contains("changed")
    );
    let updated = block_on_io(f.agents.overview());
    assert_ne!(
        updated.owner(author.id.scope()).unwrap().triggers[1].kind,
        before
    );
    let restored: Value = script(
        &f,
        owner,
        "local p=tools.program_read({}) return tools.program_revert({version=p.version})",
    );
    assert_ne!(restored["version"], version);
    let reopened = f.restarted();
    assert_eq!(
        block_on_io(reopened.overview())
            .owner(author.id.scope())
            .unwrap()
            .triggers[1]
            .kind,
        before
    );
    block_on_io(reopened.tick());
    f.clock.advance(1800);
    block_on_io(reopened.tick());
    f.clock.advance(30);
    block_on_io(reopened.tick());
    let turns = f.turns();
    assert_eq!(turns.len(), 1);
    assert_eq!(turns[0].actor.id, author.id);
    assert_eq!(heard(&turns[0])[0].0, "morning");
}

#[test]
fn republishing_the_live_program_preserves_its_edition_and_unpublished_work() {
    let f = Fixture::with(QUIET);
    let _: Value = script(
        &f,
        "greet",
        r#"
        local active = tools.program_read({})
        local draft = tools.workspace_read({})
        local again = tools.program_publish(draft.revision)
        assert(again.version == active.version)
        draft.files["programs/helper.luau"] = "return {}"
        local saved = tools.workspace_save(draft)
        assert(not pcall(tools.program_publish, draft.revision))
        assert(tools.workspace_read({}).revision.stamp == saved.revision.stamp)
        return tools.program_publish(saved.revision)
    "#,
    );
}

#[test]
fn a_first_install_can_be_undone_without_reopening_the_original_edit() {
    let f = Fixture::with(QUIET);
    f.create("fresh", "Before and after");
    let input: Value =
        script(&f, "fresh", "return tools.workspace_read({}).revision");
    let removed: Value = script(
        &f,
        "fresh",
        r#"
local draft=tools.workspace_read({})
draft.files=tools.program_guide({}).example
local installed=tools.program_publish(tools.workspace_save(draft).revision)
return tools.program_revert({version=installed.version})
"#,
    );
    assert_eq!(removed["installed"], false);
    assert!(
        call_as(&f, "fresh", "program_publish", input)
            .unwrap_err()
            .contains("changed")
    );
    let current: Value = script(&f, "fresh", "return tools.program_read({})");
    assert_eq!(current["version"], removed["version"]);
    assert_eq!(current["installed"], false);
}

#[test]
fn a_program_cannot_grant_itself_a_connection_or_overwrite_the_host_manifest() {
    let f = Fixture::with(QUIET);
    let source = r#"return require("heiko").agent {triggers={watch={stream={sse="https://example.com/feed"},parse=function(x) return x end}}}"#;
    let error = call_as(
        &f,
        "greet",
        "program_test",
        block_on_io(common::save(
            &f.agents,
            f.id(),
            None,
            json!({"agent.luau": source}),
        ))
        .unwrap(),
    )
    .unwrap_err();
    assert!(error.contains("must be one of"), "{error}");
    assert!(
        block_on_io(common::save(
            &f.agents,
            f.id(),
            None,
            json!({"agent.luau":QUIET, "heiko.toml":"name = 'other'"})
        ))
        .is_err()
    );
    let bad = json!({"files":{"agent.luau":QUIET,"tests/fail.luau":r#"require("heiko").test.case("broken",function() error("not ready") end)"#}});
    let revision =
        block_on_io(common::save(&f.agents, f.id(), None, &bad["files"]))
            .unwrap();
    let error = call_as(&f, "greet", "program_test", revision).unwrap_err();
    assert!(error.contains("not ready"), "{error}");
    assert_eq!(f.agent().queued, 0);
}

#[test]
fn a_self_authored_poll_only_wakes_its_owner_on_a_new_failing_check() {
    let mut f = Fixture::with(QUIET);
    let profile = block_on_io(f.agents.roster().create(
        "monitor".to_owned().try_into().unwrap(),
        "Watch builds".to_owned().try_into().unwrap(),
        ["build-ci".to_owned()].into(),
        Settings::default(),
    ))
    .unwrap();
    let tool = "mcp__build_ci__checks";
    let script = r#"
local program = tools.program_read({})
assert(program.servers[1]=="build-ci")
local example = tools.skill_example({name="heiko-agents",example="checks"})
local draft = tools.workspace_read({})
draft.files = example.files
local revision = tools.workspace_save(draft).revision
local report = tools.program_test(revision)
assert(#report.tests == 2)
return tools.program_publish(revision)
"#;
    let installed: Value = self::script(&f, "monitor", script);
    assert_eq!(installed["installed"], true);
    f.agents = f.restarted();
    for (offset, failed) in [(0, false), (900, true), (1800, true)] {
        f.clock.set(MONDAY_EIGHT + offset);
        f.host.answer(
            tool,
            Ok(json!({"checks":[{"id":"build-7","failed":failed}]})),
        );
        f.tick();
        f.clock.advance(30);
        f.tick();
        assert_eq!(f.turns().len(), usize::from(failed));
    }
    let calls = f.host.called.lock().unwrap();
    assert_eq!(calls.len(), 3);
    assert!(calls.iter().all(|(actor, name, args)| *actor == profile.id
        && name == tool
        && args["state"] == "open"));
    let turns = f.turns();
    assert_eq!(turns[0].actor.id, profile.id);
    assert!(heard(&turns[0])[0].1.contains("build-7"));
}

#[test]
fn default_ceo_lead_is_provisioned_once_and_can_create_specialist_agents() {
    let empty_home = tempfile::tempdir().unwrap();
    let clock = Arc::new(FakeClock::new(MONDAY_EIGHT, 0));
    let empty_host = Host::new(&empty_home.path().join("config"));
    let empty_agents = block_on_io(empty_host.open(empty_home.path(), clock));
    let created = block_on_io(empty_agents.ensure_default_lead())
        .unwrap()
        .expect("provisions default ceo agent when roster is empty");
    assert_eq!(created.name.as_str(), heiko_agents::DEFAULT_LEAD_NAME);
    assert_eq!(created.purpose.as_str(), heiko_agents::DEFAULT_LEAD_PURPOSE);
    // Calling ensure_default_lead again is a no-op once at least one agent exists.
    assert!(
        block_on_io(empty_agents.ensure_default_lead())
            .unwrap()
            .is_none()
    );

    let f = Fixture::new();
    f.create(
        heiko_agents::DEFAULT_LEAD_NAME,
        heiko_agents::DEFAULT_LEAD_PURPOSE,
    );

    let created_peer: Value = script(
        &f,
        "ceo",
        r#"
        local peer = tools.agent_create({
            name = "billing",
            purpose = "Track invoices and renewals",
        })
        local peers = tools.agent_peers({})
        return { peer = peer, peers = peers }
        "#,
    );
    assert_eq!(created_peer["peer"]["agent"], "billing");
    assert_eq!(
        created_peer["peer"]["purpose"],
        "Track invoices and renewals"
    );
    let peers = created_peer["peers"].as_array().unwrap();
    assert!(
        peers.iter().any(|p| p["name"] == "billing"),
        "expected billing in peers: {peers:?}"
    );
}

#[test]
fn program_read_reports_team_enabled_mcp_servers_from_host() {
    let f = Fixture::with(QUIET);
    f.create("reviewer", "Review pull requests");
    *f.host.mcp_servers.lock().unwrap() = Some(
        ["github".to_owned(), "linear".to_owned()]
            .into_iter()
            .collect(),
    );
    let read: Value = script(&f, "reviewer", "return tools.program_read({})");
    assert_eq!(read["servers"], json!(["github", "linear"]));
}

#[test]
fn live_harness_app_reads_team_state_caches_views_and_executes_effects() {
    let f = Fixture::with(QUIET);
    f.create("writer", "Draft product updates");
    let code = r#"
local ui = require("heiko").ui
return {
    init = function() return { count = 0 } end,
    update = function(data, action, args, fields)
        data.count = (data.count or 0) + 1
        if action == "pause_writer" then
            return data, { { effect = "pause", agent = "writer" } }
        elseif action == "hire" then
            return data, { { effect = "create_agent", name = fields.name, purpose = fields.purpose } }
        end
        return data
    end,
    view = function(data, ctx)
        local agents = (ctx and ctx.agents) or {}
        local summary = {}
        for _, a in ipairs(agents) do
            table.insert(summary, a.name .. ":" .. a.status)
        end
        return {
            title = "Team Console",
            reads = { "agents", "notices" },
            pages = {
                {
                    title = "Live",
                    body = ui.stack({
                        ui.text(table.concat(summary, ",")),
                        ui.button("Pause writer", "pause_writer", {}, "ghost"),
                        ui.input("name", { placeholder = "Name" }),
                        ui.input("purpose", { placeholder = "Purpose" }),
                        ui.button("Hire", "hire", {}, "primary"),
                    }),
                },
            },
        }
    end,
}
"#;
    block_on_io(async {
        let revision = common::save(
            &f.agents,
            f.id(),
            Some("console"),
            json!({"app.luau": code}),
        )
        .await
        .unwrap();
        f.agents
            .registry()
            .publish_app(f.id(), serde_json::from_value(revision).unwrap())
            .await
            .unwrap();
    });

    let first_overview = block_on_io(f.agents.overview());
    let app1 = &first_overview.owner(f.id().scope()).unwrap().apps[0];
    let text1 = json!(app1.view)["pages"][0]["body"]["children"][0]["text"]
        .as_str()
        .unwrap()
        .to_owned();
    assert!(text1.contains("writer:waiting"), "got: {text1}");
    assert!(f.turns().is_empty());

    // Repeated overview with unchanged harness state reuses the cached ViewVersion.
    let second_overview = block_on_io(f.agents.overview());
    let app2 = &second_overview.owner(f.id().scope()).unwrap().apps[0];
    assert_eq!(app1.target, app2.target);

    // Pressing button 1 pauses `writer` via AppEffect::Pause.
    let pause_submit: heiko_ui_plugin::agents::apps::Submit =
        serde_json::from_value(json!({
            "target": app2.target,
            "page": 1,
            "button": 1,
            "fields": {},
        }))
        .unwrap();
    block_on_io(f.agents.act(Act::For {
        agent: f.id(),
        operation: AgentAction::SubmitApp(pause_submit),
    }))
    .unwrap();

    let after_pause = block_on_io(f.agents.overview());
    let writer = after_pause.agent("writer").unwrap();
    assert_eq!(writer.status, Status::Paused);
    let app3 = &after_pause.owner(f.id().scope()).unwrap().apps[0];
    let text3 = json!(app3.view)["pages"][0]["body"]["children"][0]["text"]
        .as_str()
        .unwrap()
        .to_owned();
    assert!(text3.contains("writer:paused"), "got: {text3}");

    // Pressing button 2 hires a new agent via AppEffect::CreateAgent.
    let hire_submit: heiko_ui_plugin::agents::apps::Submit =
        serde_json::from_value(json!({
            "target": app3.target,
            "page": 1,
            "button": 2,
            "fields": { "name": "analyst", "purpose": "Track metrics" },
        }))
        .unwrap();
    block_on_io(f.agents.act(Act::For {
        agent: f.id(),
        operation: AgentAction::SubmitApp(hire_submit),
    }))
    .unwrap();

    let after_hire = block_on_io(f.agents.overview());
    assert!(after_hire.agent("analyst").is_some());
    let app4 = &after_hire.owner(f.id().scope()).unwrap().apps[0];
    let text4 = json!(app4.view)["pages"][0]["body"]["children"][0]["text"]
        .as_str()
        .unwrap()
        .to_owned();
    assert!(text4.contains("analyst:waiting"), "got: {text4}");
}

#[test]
fn live_harness_app_rolls_back_data_when_effect_fails() {
    let f = Fixture::with(QUIET);
    let code = r#"
local ui = require("heiko").ui
return {
    init = function() return { clicks = 0 } end,
    update = function(data)
        data.clicks = (data.clicks or 0) + 1
        return data, { { effect = "pause", agent = "missing-agent" } }
    end,
    view = function(data)
        return {
            title = "Rollback Test",
            reads = { "agents" },
            pages = {
                {
                    title = "Main",
                    body = ui.stack({
                        ui.text("clicks=" .. tostring(data.clicks)),
                        ui.button("Fail", "fail", {}, "primary"),
                    }),
                },
            },
        }
    end,
}
"#;
    block_on_io(async {
        let revision = common::save(
            &f.agents,
            f.id(),
            Some("rollback"),
            json!({"app.luau": code}),
        )
        .await
        .unwrap();
        f.agents
            .registry()
            .publish_app(f.id(), serde_json::from_value(revision).unwrap())
            .await
            .unwrap();
    });

    let overview = block_on_io(f.agents.overview());
    let app = &overview.owner(f.id().scope()).unwrap().apps[0];
    let submit: heiko_ui_plugin::agents::apps::Submit =
        serde_json::from_value(json!({
            "target": app.target,
            "page": 1,
            "button": 1,
            "fields": {},
        }))
        .unwrap();
    let err = block_on_io(f.agents.act(Act::For {
        agent: f.id(),
        operation: AgentAction::SubmitApp(submit),
    }))
    .unwrap_err();
    assert!(
        err.to_string().contains("Unknown agent"),
        "unexpected error: {err:#}"
    );

    let read =
        block_on_io(f.agents.registry().read_app(f.id(), &app.target.app))
            .unwrap();
    assert_eq!(read["data"]["clicks"], json!(0));
}

//! What an agent says to the person and to other agents (ADR 0037):
//! notes and questions that wait on the person, answers heard as
//! events, messages between agents, and the guard against ping-pong.

#![allow(
    clippy::disallowed_methods,
    reason = "a test is a synchronous entry point (ADR 0028)"
)]

use std::sync::Arc;

use heiko_agents::{
    Act,
    Agents,
    MAX_HOPS,
    Settings,
    Status,
    clock::FakeClock,
    event::{Batch, Event, Kind, Message},
    message_data,
};
use heiko_testing::block_on_io;
use heiko_ui_plugin::{HostHalf, RepoCtx, RunCtx, Services, Turn};
use serde_json::{Value, json};

use crate::common::{self, MONDAY_EIGHT as NOW, SimpleHost};

/// An agent that hears messages, in its `inbox`.
const LISTENS: &str = r#"
local heiko = require("heiko")
return heiko.agent { triggers = { inbox = { message = true } },
}
"#;

/// An agent that hears none.
const DEAF: &str = r#"
local heiko = require("heiko")
return heiko.agent { triggers = { morning = { at = "09:00" } },
}
"#;

struct Fixture {
    home: tempfile::TempDir,
    clock: Arc<FakeClock>,
    host: Arc<SimpleHost>,
    agents: Agents,
}

impl Fixture {
    /// The agents `triage`, which hears messages, and `digest`, which
    /// does not.
    fn new() -> Self {
        let home = tempfile::tempdir().unwrap();
        let clock = Arc::new(FakeClock::new(NOW, 0));
        let host = SimpleHost::new(&home.path().join("config"));
        let agents = block_on_io(Agents::at(
            home.path().to_owned(),
            home.path().join("state"),
            host.clone(),
            clock.clone(),
        ))
        .unwrap();
        for (name, source) in [("triage", LISTENS), ("digest", DEAF)] {
            block_on_io(common::register(
                &agents,
                name,
                source,
                host.settings.clone(),
            ));
        }
        Self {
            home,
            clock,
            host,
            agents,
        }
    }

    fn id(&self, name: &str) -> heiko_agents::AgentId {
        self.agents.identity(name).unwrap().id
    }
    fn agent(&self, name: &str) -> heiko_agents::Agent {
        block_on_io(self.agents.overview())
            .agent(name)
            .unwrap()
            .clone()
    }

    fn act(&self, act: Act) -> anyhow::Result<()> {
        block_on_io(self.agents.act(act)).map(|_| ())
    }

    /// A tick past the coalescing window: the turns that start.
    fn tick_past_window(&self) -> Vec<Turn> {
        self.clock.advance(Settings::default().window_secs as i64);
        block_on_io(self.agents.tick());
        std::mem::take(&mut *self.host.conversation.turns.lock().unwrap())
    }
}

/// What the turn heard, as the card reads it: each event's trigger,
/// kind and data.
fn heard(turn: &Turn) -> Vec<(String, Kind, Value)> {
    Message::parse(&turn.text)
        .expect("an event message")
        .events
        .into_iter()
        .map(|event| {
            let data = serde_json::from_str(&event.data).unwrap();
            (event.trigger, event.kind, data)
        })
        .collect()
}

#[test]
fn notes_and_questions_wait_on_the_person_until_dealt_with() {
    let f = Fixture::new();
    let note =
        block_on_io(f.agents.notify(f.id("triage"), "Build 2318 failed"))
            .unwrap();
    let question = block_on_io(f.agents.ask(
        f.id("triage"),
        "Quarantine the flaky test?",
        vec!["Yes".into(), "No".into()],
    ))
    .unwrap();
    let agent = f.agent("triage");
    assert_eq!(agent.notices.len(), 2);
    assert!(!agent.notices[0].asks());
    assert_eq!(
        agent.notices[1].choices.as_deref(),
        Some(&["Yes".to_owned(), "No".to_owned()][..])
    );
    assert_eq!(agent.waits_on_you(), 2);
    assert!(agent.needs_you());
    assert_eq!(agent.last.unwrap().line, "said: Build 2318 failed");

    // A note goes when read; a question only with an answer.
    f.act(Act::Dismiss {
        agent: f.id("triage"),
        notice: note,
    })
    .unwrap();
    assert!(
        f.act(Act::Dismiss {
            agent: f.id("triage"),
            notice: question.clone(),
        })
        .is_err()
    );
    assert_eq!(f.agent("triage").waits_on_you(), 1);
    assert!(block_on_io(f.agents.notify(f.id("triage"), "  ")).is_err());
}

#[test]
fn an_agent_keeps_its_latest_notes_and_every_question() {
    let f = Fixture::new();
    block_on_io(f.agents.ask(f.id("triage"), "Which?", Vec::new())).unwrap();
    for n in 0..25 {
        block_on_io(f.agents.notify(f.id("triage"), &format!("note {n}")))
            .unwrap();
    }
    let notices = f.agent("triage").notices;
    assert_eq!(notices.len(), 21);
    assert!(notices[0].asks());
    assert_eq!(notices[1].text, "note 5");
    assert_eq!(notices[20].text, "note 24");
}

#[test]
fn an_answer_reaches_the_agent_as_an_event_in_a_turn_of_its_own() {
    let f = Fixture::new();
    let question =
        block_on_io(f.agents.ask(f.id("triage"), "Quarantine it?", Vec::new()))
            .unwrap();
    // Asking starts no turn.
    assert!(f.tick_past_window().is_empty());
    f.act(Act::Answer {
        agent: f.id("triage"),
        notice: question.clone(),
        answer: "Yes, for a week".into(),
    })
    .unwrap();
    assert!(f.agent("triage").notices.is_empty());
    let turns = f.tick_past_window();
    assert_eq!(turns.len(), 1);
    assert_eq!(
        heard(&turns[0]),
        [(
            "ask".to_owned(),
            Kind::Answer,
            json!({ "question": "Quarantine it?", "answer": "Yes, for a week" })
        )]
    );
    // It was answered once.
    assert!(
        f.act(Act::Answer {
            agent: f.id("triage"),
            notice: question,
            answer: "No".into(),
        })
        .is_err()
    );
}

#[test]
fn only_an_agents_runs_have_its_tools() {
    let f = Fixture::new();
    let run_in = |named: bool| {
        let mut services = Services::default().offer(
            heiko_ui_plugin::services::names::AGENTS,
            Arc::new(f.agents.downgrade())
                as Arc<dyn heiko_ui_plugin::agents::AgentsControl>,
        );
        if named {
            services = services.offer(
                heiko_ui_plugin::services::names::ACTOR,
                f.agents.identity("triage").unwrap(),
            );
        }
        let project = if named {
            f.agents.identity("triage").unwrap().context()
        } else {
            heiko_ui_plugin::ProjectCtx::of_one(RepoCtx {
                id: heiko_ui_plugin::RepoId("repo".into()),
                project: heiko_ui_plugin::ProjectId("project".into()),
                remote: None,
                folder: None,
                name: "triage".into(),
                checkout: f.home.path().join("agents/triage"),
                dir: f.home.path().join("dir"),
                workspaces: f.home.path().join("workspaces"),
            })
        };
        RunCtx {
            repos: project.repos.clone(),
            project,
            model: "gpt-6-luna".into(),
            tier: Some(heiko_ui_plugin::provider::ModelTier::Fast),
            effort: None,
            services,
        }
    };
    let luau_dir = tempfile::tempdir().unwrap();
    let built_in = block_on_io(heiko_luau_plugins::built_in::loaded()).unwrap();
    let registry = heiko_luau_plugins::registry::Registry::at(
        luau_dir.path().to_path_buf(),
        luau_dir.path().join("allowed"),
        || {},
    )
    .with_built_in(built_in);
    block_on_io(registry.load_built_in());
    let tools = |named: bool| -> Vec<String> {
        let mut names: Vec<String> =
            block_on_io(heiko_luau_plugins::LuauPluginsHost.agent_plugins(
                &registry,
                &run_in(named),
                &heiko_luau_plugins::LuauSettings::default(),
            ))
            .unwrap()
            .iter()
            .flat_map(|plugin| plugin.tools())
            .map(|tool| tool.name().to_owned())
            .collect();
        names.sort();
        names
    };
    let agent_tools = tools(true);
    for expected in [
        "notify",
        "ask",
        "pending_asks",
        "agent_send",
        "schedule",
        "scheduled",
        "unschedule",
    ] {
        assert!(
            agent_tools.iter().filter(|name| *name == expected).count() == 1,
            "agent needs exactly one `{expected}`: {agent_tools:?}"
        );
    }
    let repo_tools = tools(false);
    for tool in ["ask", "schedule"] {
        assert_eq!(
            repo_tools.iter().filter(|name| *name == tool).count(),
            1,
            "{repo_tools:?}"
        );
    }
    for agent_only in ["notify", "pending_asks", "agent_send"] {
        assert!(
            !repo_tools.iter().any(|name| name == agent_only),
            "ordinary repo run must not expose agent-only tool `{agent_only}`"
        );
    }
}

#[test]
fn a_message_reaches_an_agent_that_hears_them_and_no_other() {
    let f = Fixture::new();
    block_on_io(f.agents.send(
        f.id("digest"),
        "triage",
        "#412 touches auth",
        1,
    ))
    .unwrap();
    let turns = f.tick_past_window();
    assert_eq!(turns.len(), 1);
    assert_eq!(turns[0].run, format!("chat-of-{}", f.id("triage")));
    assert_eq!(
        heard(&turns[0]),
        [(
            "inbox".to_owned(),
            Kind::Message,
            json!({ "from": "digest", "text": "#412 touches auth", "hops": 1 })
        )]
    );

    let deaf = block_on_io(f.agents.send(f.id("triage"), "digest", "hello", 1))
        .unwrap_err();
    assert!(deaf.contains("hears no messages"), "{deaf}");
    let itself =
        block_on_io(f.agents.send(f.id("triage"), "triage", "hello", 1))
            .unwrap_err();
    assert!(itself.contains("That is you"), "{itself}");
    let nobody =
        block_on_io(f.agents.send(f.id("triage"), "nobody", "hello", 1))
            .unwrap_err();
    assert!(nobody.contains("No agent nobody"), "{nobody}");
}

#[test]
fn a_message_spends_the_receivers_day() {
    let f = Fixture::new();
    // triage used its million tokens today.
    f.host
        .used
        .lock()
        .unwrap()
        .insert(f.id("triage"), 1_500_000);
    block_on_io(f.agents.send(f.id("digest"), "triage", "look at #412", 1))
        .unwrap();
    assert!(f.tick_past_window().is_empty());
    let triage = f.agent("triage");
    assert_eq!(triage.status, Status::AtCap);
    assert_eq!(triage.queued, 1);
}

/// The message a turn heard, with these events.
fn woken_by(events: &[(Kind, Value)]) -> String {
    Batch {
        events: events
            .iter()
            .enumerate()
            .map(|(n, (kind, data))| Event {
                trigger: "inbox".into(),
                kind: *kind,
                id: format!("e{n}"),
                at: NOW,
                data: data.clone(),
            })
            .collect(),
    }
    .message(0)
}

fn hops_of(input: &str) -> u64 {
    block_on_io(crate::built_in_policy().hops_of(input))
        .expect("built-in agent_policy.hops_of")
        .next_hops
}

#[test]
fn a_chain_of_messages_stops_after_its_hops() {
    // The person, or anything but messages, starts a chain afresh.
    assert_eq!(hops_of("Look at #412."), 1);
    assert_eq!(
        hops_of(&woken_by(&[
            (Kind::Message, json!({ "hops": 5 })),
            (Kind::Schedule, json!({ "due": NOW })),
        ])),
        1
    );
    // Only messages: one more than the furthest of them.
    assert_eq!(
        hops_of(&woken_by(&[
            (Kind::Message, json!({ "hops": 2 })),
            (Kind::Message, json!({ "hops": 5 })),
        ])),
        6
    );
    // A message that does not say how far it went counts as far as any.
    assert_eq!(
        hops_of(&woken_by(&[(Kind::Message, json!({ "text": "hi" }))])),
        MAX_HOPS + 1
    );

    let f = Fixture::new();
    block_on_io(f.agents.send(f.id("digest"), "triage", "the 8th", MAX_HOPS))
        .unwrap();
    let refused = block_on_io(f.agents.send(
        f.id("digest"),
        "triage",
        "the 9th",
        MAX_HOPS + 1,
    ))
    .unwrap_err();
    assert!(refused.contains("heiko stops at 8"), "{refused}");
    assert_eq!(f.agent("triage").queued, 1);
}

/// A reply's hop count is one more than the furthest message that woke
/// the turn, however long each was: one past 8 KiB that is kept as an
/// artifact, or one cut where it could not be, says how far it went as
/// one that is read whole does.
#[hegel::test(test_cases = 200)]
fn a_replys_hops_are_one_more_than_the_furthest_message(tc: hegel::TestCase) {
    use hegel::generators as gs;
    let messages: Vec<(u64, usize, &str, bool)> = tc.draw(
        gs::vecs(hegel::tuples!(
            gs::integers::<u64>().max_value(MAX_HOPS - 1),
            hegel::one_of!(
                gs::integers::<usize>().max_value(64),
                gs::integers::<usize>().min_value(8_100).max_value(8_300),
                gs::integers::<usize>().min_value(8_300).max_value(40_000),
            ),
            gs::sampled_from(vec!["a", "é", "\"", "\\", "·", "\n"]),
            gs::booleans(),
        ))
        .min_size(1)
        .max_size(4),
    );
    let events: Vec<(Kind, Value)> = messages
        .iter()
        .map(|(hops, length, letter, kept)| {
            let data = message_data("digest", &letter.repeat(*length), *hops);
            let data = if *kept && heiko_agents::artifacts::too_large(&data) {
                let artifact = serde_json::from_value(serde_json::json!({"id":"0199b283-f06a-722b-8c75-476700ee3488", "digest":"a".repeat(64),"size_bytes":data.to_string().len()})).unwrap();
                heiko_agents::artifacts::reference(&artifact, &data.to_string())
            } else {
                data
            };
            (Kind::Message, data)
        })
        .collect();
    let furthest = messages.iter().map(|(hops, ..)| *hops).max().unwrap();
    assert_eq!(hops_of(&woken_by(&events)), furthest + 1);
}

/// An agent sees what still waits for the person, so it does not ask
/// twice: the same question, while it waits, is the one asked before.
#[test]
fn an_agent_sees_what_still_waits_for_the_person() {
    let f = Fixture::new();
    assert!(
        block_on_io(f.agents.waiting(f.id("triage")))
            .unwrap()
            .is_empty()
    );
    let writes = f.agents.kept_writes();
    let (left, right) = block_on_io(async {
        tokio::join!(
            f.agents.ask(f.id("triage"), "Quarantine it?", vec![]),
            f.agents.ask(f.id("triage"), " Quarantine it? ", vec![]),
        )
    });
    let question = left.unwrap();
    assert_eq!(right.unwrap(), question);
    assert_eq!(f.agents.kept_writes() - writes, 1);
    block_on_io(f.agents.notify(f.id("triage"), "Quarantine it?")).unwrap();
    let waiting = block_on_io(f.agents.waiting(f.id("triage"))).unwrap();
    assert_eq!(waiting.len(), 2);
    assert_eq!(waiting[0].id, question);
    assert!(!waiting[1].asks());
    f.act(Act::Answer {
        agent: f.id("triage"),
        notice: question.clone(),
        answer: "Yes".into(),
    })
    .unwrap();
    let later =
        block_on_io(f.agents.ask(f.id("triage"), "Quarantine it?", vec![]))
            .unwrap();
    assert_ne!(later, question);
}

#[test]
fn a_failed_save_neither_acknowledges_nor_consumes_an_answer() {
    let f = Fixture::new();
    let id =
        block_on_io(f.agents.ask(f.id("triage"), "Ship?", Vec::new())).unwrap();
    let path = f
        .home
        .path()
        .join(format!("state/agents/{}.json", f.id("triage")));
    let saved = path.with_extension("backup");
    let answer = || {
        f.act(Act::Answer {
            agent: f.id("triage"),
            notice: id.clone(),
            answer: "Yes".into(),
        })
    };
    // A directory at the destination forces the final rename to fail, even as root.
    std::fs::rename(&path, &saved).unwrap();
    std::fs::create_dir(&path).unwrap();
    let before = f.agents.kept_writes();
    assert!(answer().is_err());
    assert!(block_on_io(f.agents.notify(f.id("triage"), "lost?")).is_err());
    assert!(
        block_on_io(f.agents.send(f.id("digest"), "triage", "hello", 1))
            .is_err()
    );
    let agent = f.agent("triage");
    assert_eq!(agent.queued, 0);
    assert_eq!(agent.notices.len(), 1);
    assert_eq!(agent.notices[0].id, id);
    assert_eq!(f.agents.kept_writes(), before);
    std::fs::remove_dir(&path).unwrap();
    std::fs::rename(&saved, &path).unwrap();
    answer().unwrap();
    assert_eq!(f.agents.kept_writes(), before + 1);
    let fresh =
        heiko_agents::state::Store::at(path.parent().unwrap().to_owned());
    let persisted =
        block_on_io(fresh.read(f.id("triage"), Clone::clone)).unwrap();
    assert!(persisted.notices.is_empty());
    assert_eq!(persisted.queue.len(), 1);
    assert_eq!(persisted.queue[0].kind, Kind::Answer);
    assert_eq!(persisted.queue[0].data["answer"], "Yes");
}

#[test]
fn an_unreadable_inbox_is_left_intact_and_can_be_repaired_while_running() {
    let mut f = Fixture::new();
    let path = f
        .home
        .path()
        .join(format!("state/agents/{}.json", f.id("triage")));
    // The registry now opens an inbox when it selects the live definition.
    // Corrupt the file while the host is closed.
    for broken in ["{", r#"{"other":"foreign data"}"#] {
        std::fs::write(&path, broken).unwrap();
        f.agents = block_on_io(Agents::at(
            f.home.path().to_owned(),
            f.home.path().join("state"),
            f.host.clone(),
            f.clock.clone(),
        ))
        .unwrap();

        assert!(
            block_on_io(
                f.agents.notify(f.id("triage"), "Do not lose the inbox")
            )
            .is_err()
        );
        assert!(
            matches!(f.agent("triage").status, Status::Broken {error} if error.contains("inbox"))
        );
        assert_eq!(std::fs::read_to_string(&path).unwrap(), broken);
    }
    std::fs::remove_file(&path).unwrap();
    block_on_io(f.agents.notify(f.id("triage"), "Restored")).unwrap();
    assert_eq!(f.agent("triage").notices[0].text, "Restored");
}

#[test]
fn reusing_a_name_does_not_redirect_inbox_messages_timers_or_secrets() {
    let f = Fixture::new();
    block_on_io(async {
        let original = f
            .agents
            .roster()
            .create(
                "review".to_owned().try_into().unwrap(),
                "Review PRs".to_owned().try_into().unwrap(),
                vec![],
                Settings::default(),
            )
            .await
            .unwrap();
        f.agents
            .send(f.id("digest"), "review", "Look at #42", 1)
            .await
            .unwrap();
        f.agents
            .act(Act::SetSecret {
                agent: original.id,
                name: "github".into(),
                value: "secret-a".into(),
            })
            .await
            .unwrap();
        let timer = serde_json::from_value::<heiko_agents::Plan>(json!({
            "name":"break","note":"Take a break","every":"15m","action":"notify"
        }))
        .unwrap();
        f.agents.schedule(original.id, timer).await.unwrap();
        f.agents
            .act(Act::Rename {
                agent: original.id,
                name: "reviewer".to_owned().try_into().unwrap(),
            })
            .await
            .unwrap();
        let new = f
            .agents
            .roster()
            .create(
                original.name,
                "Another agent".to_owned().try_into().unwrap(),
                vec![],
                Settings::default(),
            )
            .await
            .unwrap();
        assert_ne!(original.id, new.id);
        let agents = Agents::at(
            f.home.path().to_owned(),
            f.home.path().join("state"),
            f.host.clone(),
            f.clock.clone(),
        )
        .await
        .unwrap();
        let view = agents.overview().await;
        let reviewer = view.agent("reviewer").unwrap();
        assert_eq!(reviewer.id, original.id);
        assert_eq!(reviewer.queued, 1);
        assert_eq!(reviewer.scheduled.len(), 1);
        assert!(reviewer.chat.is_none());
        assert!(reviewer.versions.is_empty());
        let reused = view.agent("review").unwrap();
        assert_eq!(reused.id, new.id);
        assert_eq!(reused.queued, 0);
        assert!(reused.scheduled.is_empty());
        let keys = |id: heiko_agents::AgentId| {
            common::agent_secrets(&f.host.secrets, &id.to_string())
        };
        assert_eq!(
            keys(original.id)
                .read()
                .await
                .unwrap()
                .get("github")
                .map(String::as_str),
            Some("secret-a")
        );
        assert!(keys(new.id).read().await.unwrap().is_empty());
        assert!(!f.home.path().join("agents").exists());
        assert!(f.host.conversation.turns.lock().unwrap().is_empty());
        f.clock.advance(15 * 60);
        agents.tick().await;
        assert_eq!(agents.waiting(original.id).await.unwrap().len(), 1);
        assert!(agents.waiting(new.id).await.unwrap().is_empty());
        let turns = f.host.conversation.turns.lock().unwrap();
        assert_eq!(turns.len(), 1);
        assert_eq!(turns[0].run, format!("chat-of-{}", original.id));
        assert!(turns[0].text.contains("Look at #42"));
    })
}

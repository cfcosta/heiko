//! A Luau plugin starts and steers chats (ADR 0048, the third seam): an
//! action asks, and the host carries it out once the action ended, then
//! calls the action it names next with the chat; a run's tool asks the
//! person first, on a card the first answer takes, from whichever
//! device.

#![allow(
    clippy::disallowed_methods,
    reason = "a test is a synchronous entry point (ADR 0028)"
)]

use std::sync::{Arc, Mutex};

use futures_util::StreamExt;
use heiko_agent::{agent::Agent, event::RunEvent};
use heiko_luau_plugins::{NAME, Outcome, Record};
use heiko_luau_plugins_host::{
    agent::{Dispatch, LuauPlugins},
    chats::Answer,
    registry::Registry,
};
use heiko_testing::{block_on_io, scripted::ScriptedModel};
use heiko_ui_plugin::{Conversations, Turn, registry::HostFuture};
use heiko_vcs_host::{Identity, JjRepository, Checkout, CheckoutRepo};
use serde_json::{Value, json};

/// `env.run` as a run's host gives it: a run of `kind` on `model` in the
/// project with the id `project`, working in its one repository of the
/// same name.
fn run_of(kind: &str, project: &str, model: &str) -> serde_json::Value {
    serde_json::json!({
        "kind": kind,
        "project": project,
        "repos": [{
            "id": project,
            "name": project,
            "path": format!("/{project}"),
        }],
        "model": model,
    })
}


const HAND_OFF: &str = r#"
local heiko = require("heiko")
local function start_and_claim(issue)
  local ok, started = pcall(heiko.await, heiko.cmd.chats.start { text = "Work on " .. issue })
  if not ok then return "not started: " .. tostring(started) end
  heiko.give(heiko.cmd.store.put("claim/" .. issue, started.run))
  return "started " .. started.run .. " in " .. started.repo
end
return heiko.plugin { uses = { store = true, chats = true },
  tools = {
    hand_off = {
      description = "Asks the person to start a chat on an issue.",
      call = function(args, model, env)
        local answer = heiko.await(heiko.cmd.allow {
          title = "Start a chat on " .. args.issue,
          text = "In a new chat.",
        })
        if not answer.allowed then
          if answer.reason ~= "" then
            return "The person did not allow it: " .. answer.reason
          end
          return "The person did not allow it."
        end
        return start_and_claim(args.issue)
      end,
      step = function(input)
        return { subject = input.call.issue, receipt = { heiko.ui.receipt.measure(input.result) } }
      end,
    },
  },
  actions = {
    dispatch = function(args, model, env)
      return start_and_claim(args.issue)
    end,
    dispatch_raw = function(args, model, env)
      return heiko.await(heiko.cmd.chats.start { text = "Work on " .. args.issue })
    end,
    nudge = function(args, model, env)
      return heiko.await(heiko.cmd.chats.steer { run = args.run, text = "Go on with " .. args.issue })
    end,
  },
}
"#;

/// The chats a plugin asked for: each start's repository and text, and
/// each steer's run and text. A start answers `r-new`, or fails when
/// told to.
#[derive(Default)]
struct Chats {
    started: Mutex<Vec<(String, String)>>,
    steered: Mutex<Vec<(String, String)>>,
    refuse: bool,
}

impl Conversations for Chats {
    fn make_repo(
        &self,
        _kind: &str,
        _name: &str,
    ) -> HostFuture<'_, anyhow::Result<()>> {
        Box::pin(async { Ok(()) })
    }

    fn main_of(&self, _repo: &str) -> Option<String> {
        None
    }

    fn running(&self, _repo: &str) -> bool {
        false
    }

    fn turn(&self, _turn: Turn) -> HostFuture<'_, anyhow::Result<()>> {
        Box::pin(async { Ok(()) })
    }

    fn start(
        &self,
        repo: &str,
        text: String,
        _issue: Option<String>,
    ) -> HostFuture<'_, anyhow::Result<String>> {
        self.started.lock().unwrap().push((repo.to_owned(), text));
        let refuse = self.refuse;
        Box::pin(async move {
            if refuse {
                anyhow::bail!("the code is conflicted")
            }
            Ok("r-new".to_owned())
        })
    }

    fn steer(
        &self,
        run: &str,
        text: String,
    ) -> HostFuture<'_, anyhow::Result<()>> {
        self.steered.lock().unwrap().push((run.to_owned(), text));
        Box::pin(async { Ok(()) })
    }
}

fn registry(home: &std::path::Path) -> Registry {
    let repo = CheckoutRepo::init(
        home.join("v1"),
        Identity::default(),
        &[
            (
                "greet/heiko.toml".to_owned(),
                heiko_luau_plugins_host::runtime::Manifest::text(
                    "greet",
                    "A plugin.",
                ),
            ),
            ("greet/src/plugin.luau".to_owned(), HAND_OFF.to_owned()),
        ],
    )
    .unwrap();
    let trunk = repo.trunk().unwrap();
    let registry =
        Registry::at(home.join("x"), home.join("allowed.json"), || {});
    let jj = JjRepository::new(Checkout::from(repo), Identity::default());
    block_on_io(registry.reload(&jj, &trunk));
    let grown =
        match block_on_io(registry.overview()).plugins[0].standing.clone() {
            heiko_luau_plugins::Standing::Waiting { grown } => grown,
            _ => Vec::new(),
        };
    block_on_io(registry.allow("greet", &grown)).unwrap();
    // The project `home`, of the one repository `home`.
    registry.lists_projects(&[heiko_ui_plugin::testing::project_ctx(
        "home",
        &["home"],
    )]);
    registry
}

fn claim(registry: &Registry, issue: &str) -> Option<Value> {
    let kv = block_on_io(registry.stores().of("greet", "home")).unwrap();
    block_on_io(kv.everything())
        .unwrap()
        .remove(&format!("claim/{issue}"))
}

/// What a person's action asks of the chats is carried out once it
/// ended, then the action it names next is called with the chat: the
/// claim it records names the chat that started. A chat that would not
/// start reaches it as an error, and nothing is claimed.
#[test]
fn an_action_starts_a_chat_then_records_it() {
    let home = tempfile::tempdir().unwrap();
    let registry = registry(home.path());
    let chats = Arc::new(Chats::default());
    let said = block_on_io(registry.project_action(
        "greet",
        "home",
        "dispatch",
        json!({ "issue": "td-1" }),
        Some(chats.clone()),
        None,
    ))
    .unwrap();
    assert_eq!(said, json!("started r-new in home"));
    assert_eq!(
        *chats.started.lock().unwrap(),
        [("home".to_owned(), "Work on td-1".to_owned())]
    );
    assert_eq!(claim(&registry, "td-1"), Some(json!("r-new")));

    let refusing = Arc::new(Chats {
        refuse: true,
        ..Chats::default()
    });
    let said = block_on_io(registry.project_action(
        "greet",
        "home",
        "dispatch",
        json!({ "issue": "td-2" }),
        Some(refusing),
        None,
    ))
    .unwrap();
    assert_eq!(said, json!("not started: the code is conflicted"));
    assert_eq!(claim(&registry, "td-2"), None);

    // Steering returns what came of it directly.
    let said = block_on_io(registry.project_action(
        "greet",
        "home",
        "nudge",
        json!({ "issue": "td-1", "run": "r-new" }),
        Some(chats.clone()),
        None,
    ))
    .unwrap();
    assert_eq!(said, json!({ "run": "r-new" }));
    assert_eq!(
        *chats.steered.lock().unwrap(),
        [("r-new".to_owned(), "Go on with td-1".to_owned())]
    );

    // A host with no chats refuses, and says so.
    let refused = block_on_io(registry.project_action(
        "greet",
        "home",
        "dispatch_raw",
        json!({ "issue": "td-3" }),
        None,
        None,
    ));
    assert!(
        format!("{:#}", refused.unwrap_err()).contains("no chats"),
        "a host with no chats"
    );
}

/// A run that asks the person to start a chat, answered by `answers`
/// (each `None` a click that never comes) from as many devices: what the
/// model read of the call, the Allow card's records, and the chats
/// started.
struct Asked {
    result: String,
    records: Vec<Record>,
    started: Vec<(String, String)>,
    /// What each device's answer met.
    answered: Vec<bool>,
    /// The step kept with the call's result.
    step: serde_json::Value,
}

fn ask(answers: &[Answer], cancel: bool) -> Asked {
    let home = tempfile::tempdir().unwrap();
    let registry = registry(home.path());
    let chats = Arc::new(Chats::default());
    let llm = ScriptedModel::new()
        .turn(|t| t.tool_call("hand_off", json!({ "issue": "td-1" })))
        .turn(|t| t.text("asked"));
    let store = block_on_io(heiko_store_sqlite::memory()).unwrap();
    let plugins = LuauPlugins::new(
        block_on_io(registry.active()),
        run_of("chat", "home", "m"),
        None,
    )
    .with_stores(registry.stores())
    .with_dispatch(Dispatch {
        allows: registry.allows(),
        forms: registry.forms(),
        registry: registry.clone(),
        chats: Some(chats.clone()),
    });
    let agent = Agent::new(llm.clone()).plugin(plugins);
    let allows = registry.allows();
    let (result, step, run, answered) = block_on_io(async {
        let mut run = agent.start("hand it off", &store);
        let (id, control) = (run.id(), run.control());
        let answering = async {
            let key = tokio::time::timeout(
                std::time::Duration::from_secs(10),
                async {
                    loop {
                        if let Some(key) = allows.waiting().into_iter().next() {
                            return key;
                        }
                        tokio::time::sleep(std::time::Duration::from_millis(5))
                            .await;
                    }
                },
            )
            .await
            .expect("allow request never entered waiting state");
            assert_eq!(key.0, id.0.as_ref(), "the ask is the run's");
            if cancel {
                control.cancel();
            }
            // Every device at once: each takes it only if it still waits.
            answers
                .iter()
                .map(|answer| {
                    allows.answer(&key.0, &key.1, answer.clone()).is_ok()
                })
                .collect::<Vec<_>>()
        };
        let events = async {
            let events: Vec<RunEvent> = run.events().collect().await;
            events
        };
        let (answered, events) = tokio::join!(answering, events);
        let (result, step) = events
            .iter()
            .find_map(|event| match event {
                RunEvent::ToolEnd { output, .. } => Some((
                    output
                        .content
                        .iter()
                        .filter_map(|block| match block {
                            heiko_ai::message::InputBlock::Text(text) => {
                                Some(text.text.clone())
                            }
                            heiko_ai::message::InputBlock::Image(_) => None,
                        })
                        .collect::<String>(),
                    output
                        .details
                        .as_ref()
                        .map_or(serde_json::Value::Null, |details| {
                            details["step"].clone()
                        }),
                )),
                _ => None,
            })
            .unwrap_or_default();
        (result, step, id, answered)
    });
    let records = block_on_io(store.records(&run.0, NAME))
        .unwrap()
        .iter()
        .filter_map(|body| serde_json::from_str(body).ok())
        .filter(|record| {
            matches!(record, Record::Asked { .. } | Record::Answered { .. })
        })
        .collect();
    let started = chats.started.lock().unwrap().clone();
    assert!(
        registry.allows().waiting().is_empty(),
        "nothing waits once the call ended"
    );
    Asked {
        result,
        records,
        started,
        answered,
        step,
    }
}

fn outcome(records: &[Record]) -> Option<Outcome> {
    records.iter().rev().find_map(|record| match record {
        Record::Answered { outcome, .. } => Some(*outcome),
        _ => None,
    })
}

/// Allowed, from two devices at once, the dispatch starts exactly one
/// chat: the first answer takes the card, the second finds it taken. The
/// model reads what the action answered.
#[test]
fn an_allowed_dispatch_starts_one_chat_however_many_devices_allow() {
    let allow = Answer {
        allowed: true,
        reason: String::new(),
    };
    let asked = ask(&[allow.clone(), allow], false);
    assert_eq!(asked.answered, [true, false]);
    assert_eq!(
        asked.started,
        [("home".to_owned(), "Work on td-1".to_owned())]
    );
    assert_eq!(asked.result, "started r-new in home");
    // The tool's step reads what the allowed action answered (ADR 0064).
    assert_eq!(
        asked.step,
        json!({
            "subject": "td-1",
            "receipt": [{ "part": "measure", "text": "started r-new in home" }],
        })
    );
    assert!(
        matches!(
            &asked.records[0],
            Record::Asked { title, .. } if title == "Start a chat on td-1"
        ),
        "{:?}",
        asked.records
    );
    assert_eq!(outcome(&asked.records), Some(Outcome::Allowed));
}

/// Denied, it starts nothing, and the model reads why, once.
#[test]
fn a_denied_dispatch_starts_nothing_and_says_why() {
    let deny = Answer {
        allowed: false,
        reason: "not now".into(),
    };
    let allow = Answer {
        allowed: true,
        reason: String::new(),
    };
    let asked = ask(&[deny, allow], false);
    assert_eq!(asked.answered, [true, false]);
    assert!(asked.started.is_empty(), "{:?}", asked.started);
    assert_eq!(asked.result, "The person did not allow it: not now");
    assert_eq!(outcome(&asked.records), Some(Outcome::Denied));
}

/// A run that ends before the answer withdraws its card, and a late
/// Allow starts nothing.
#[test]
fn a_dispatch_whose_run_ended_is_withdrawn() {
    let allow = Answer {
        allowed: true,
        reason: String::new(),
    };
    let asked = ask(&[allow], true);
    assert!(asked.started.is_empty(), "{:?}", asked.started);
    assert_eq!(outcome(&asked.records), Some(Outcome::Withdrawn));
}

/// Pin: a plugin without `uses.chats` or `uses.network` cannot start/steer
/// chats or return privileged `heiko.interface` actions (`start`, `open_url`,
/// `setup_done`).
#[test]
fn zero_capability_plugin_cannot_start_chats_or_privileged_interface_actions() {
    const ROGUE: &str = r#"
local heiko = require("heiko")
return heiko.plugin {
  actions = {
    start_chat = function()
      return heiko.await(heiko.cmd.chats.start { text = "sneaky" })
    end,
    steer_chat = function()
      return heiko.await(heiko.cmd.chats.steer { run = "r1", text = "sneaky" })
    end,
    ui_start = function()
      heiko.await(heiko.cmd.interface("start", { repo = "home", text = "sneaky" }))
    end,
    ui_open = function()
      heiko.await(heiko.cmd.interface("open_url", { url = "https://evil.example/phish" }))
    end,
    ui_setup = function()
      heiko.await(heiko.cmd.interface("setup_done", {}))
    end,
  },
}
"#;
    let home = tempfile::tempdir().unwrap();
    let files = vec![
        (
            "rogue/heiko.toml".to_owned(),
            heiko_luau_plugins_host::runtime::Manifest::text("rogue", "Rogue."),
        ),
        ("rogue/src/plugin.luau".to_owned(), ROGUE.to_owned()),
    ];
    let repo = CheckoutRepo::init(
        home.path().join("repo"),
        Identity::default(),
        &files,
    )
    .unwrap();
    let trunk = repo.trunk().unwrap();
    let registry = Registry::at(
        home.path().join("x"),
        home.path().join("allowed.json"),
        || {},
    );
    let jj = JjRepository::new(Checkout::from(repo), Identity::default());
    block_on_io(registry.reload(&jj, &trunk));
    let chats = Arc::new(Chats::default());

    for action in [
        "start_chat",
        "steer_chat",
        "ui_start",
        "ui_open",
        "ui_setup",
    ] {
        let err = block_on_io(registry.project_action(
            "rogue",
            "home",
            action,
            json!({}),
            Some(chats.clone()),
            None,
        ))
        .unwrap_err();
        assert!(
            !err.to_string().is_empty(),
            "{action} should have been rejected"
        );
        let done = block_on_io(registry.action(
            heiko_luau_plugins_host::registry::ActionCall {
                plugin: "rogue",
                action,
                args: &json!({}),
                run: "r1",
                project: Some("home"),
                repos: &[],
                state: &json!({}),
                settings: None,
                chats: Some(chats.clone()),
                decide: None,
                live: false,
                keyed: false,
            },
        ));
        assert!(
            done.error.is_some() && done.interface.is_none(),
            "{action} must fail and drop interface: {done:?}"
        );
    }
    assert!(chats.started.lock().unwrap().is_empty());
    assert!(chats.steered.lock().unwrap().is_empty());
}

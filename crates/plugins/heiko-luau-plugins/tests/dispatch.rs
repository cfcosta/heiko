//! A Luau plugin starts and steers chats (ADR 0048, the third seam): an
//! action asks, and the host carries it out once the action ended, then
//! calls the action it names next with the chat; a run's tool asks the
//! person first, on a card the first answer takes, from whichever
//! device.

#![allow(
    clippy::disallowed_methods,
    reason = "a test is a synchronous entry point (ADR 0028)"
)]

use std::{sync::Arc, time::Duration};

use futures_util::StreamExt;
use heiko_agent::{agent::Agent, event::RunEvent};
use heiko_luau_plugins::{
    Outcome,
    Record,
    agent::LuauPlugins,
    chats::Answer,
    registry::Registry,
};
use heiko_testing::{block_on_io, scripted::ScriptedModel};
use serde_json::{Value, json};

use crate::common::{
    FakeChats as Chats,
    first_tool_end,
    loaded_registry,
    memory_store,
    plugin_records,
    registry_dispatch,
    run_of,
    wait_first,
};

const HAND_OFF: &str = r#"
local heiko = require("heiko")
local function start_and_claim(issue)
  local ok, started = pcall(heiko.await, heiko.cmd.chats.start { text = "Work on " .. issue })
  if not ok then return "not started: " .. tostring(started) end
  heiko.give(heiko.cmd.store.put("claim/" .. issue, started.run))
  return "started " .. started.run .. " in " .. started.owner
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

fn registry(home: &std::path::Path) -> Registry {
    let registry = loaded_registry(home, "greet", "A plugin.", HAND_OFF, None);
    // The workspace `home`, of the one repository `home`.
    registry
}

fn claim(registry: &Registry, issue: &str) -> Option<Value> {
    let kv = block_on_io(
        registry
            .stores()
            .of("greet", heiko_ui_plugin::OwnerId::Personal),
    )
    .unwrap();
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
    let said = block_on_io(registry.page_action(
        "greet",
        heiko_luau_plugins::Scope::Owner(heiko_ui_plugin::OwnerId::Personal),
        "dispatch",
        json!({ "issue": "td-1" }),
        Some(chats.clone()),
        None,
    ))
    .unwrap();
    assert_eq!(said, json!("started r-new in personal"));
    assert_eq!(
        *chats.started.lock().unwrap(),
        [("personal".to_owned(), "Work on td-1".to_owned())]
    );
    assert_eq!(claim(&registry, "td-1"), Some(json!("r-new")));

    let refusing = Arc::new(Chats {
        refuse: true,
        ..Chats::default()
    });
    let said = block_on_io(registry.page_action(
        "greet",
        heiko_luau_plugins::Scope::Owner(heiko_ui_plugin::OwnerId::Personal),
        "dispatch",
        json!({ "issue": "td-2" }),
        Some(refusing),
        None,
    ))
    .unwrap();
    assert_eq!(said, json!("not started: the code is conflicted"));
    assert_eq!(claim(&registry, "td-2"), None);

    // Steering returns what came of it directly.
    let said = block_on_io(registry.page_action(
        "greet",
        heiko_luau_plugins::Scope::Owner(heiko_ui_plugin::OwnerId::Personal),
        "nudge",
        json!({ "issue": "td-1", "run": "r-new" }),
        Some(chats.clone()),
        None,
    ))
    .unwrap();
    assert_eq!(said, json!({ "run": "r-new" }));
    assert_eq!(
        *chats.steered.lock().unwrap(),
        [(
            "personal".to_owned(),
            "r-new".to_owned(),
            "Go on with td-1".to_owned()
        )]
    );

    // A host with no chats refuses, and says so.
    let refused = block_on_io(registry.page_action(
        "greet",
        heiko_luau_plugins::Scope::Owner(heiko_ui_plugin::OwnerId::Personal),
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
    let store = memory_store();
    let plugins = LuauPlugins::new(
        block_on_io(registry.active()),
        &run_of("m"),
        heiko_luau_plugins::agent::Bindings {
            stores: Some(registry.stores()),
            dispatch: Some(registry_dispatch(&registry, Some(chats.clone()))),
            ..Default::default()
        },
    );
    let agent = Agent::new(llm.clone()).plugin(plugins);
    let allows = registry.allows();
    let (result, step, run, answered) = block_on_io(async {
        let mut run = agent.start("hand it off", &store);
        let (id, control) = (run.id(), run.control());
        let answering = async {
            let key = wait_first(
                Duration::from_secs(10),
                || allows.waiting().into_iter().next(),
                "allow request never entered waiting state",
            )
            .await;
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
        let events = async { run.events().collect::<Vec<RunEvent>>().await };
        let (answered, events) = tokio::join!(answering, events);
        let (result, _, step) = first_tool_end(&events);
        (result, step, id, answered)
    });
    let records = plugin_records(&store, &run)
        .into_iter()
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
        [("personal".to_owned(), "Work on td-1".to_owned())]
    );
    assert_eq!(asked.result, "started r-new in personal");
    // The tool's step reads what the allowed action answered (ADR 0064).
    assert_eq!(
        asked.step,
        json!({
            "subject": "td-1",
            "receipt": [{ "part": "measure", "text": "started r-new in personal" }],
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
      heiko.await(heiko.cmd.interface("start", { repo = "personal", text = "sneaky" }))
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
    let registry = loaded_registry(home.path(), "rogue", "Rogue.", ROGUE, None);
    let chats = Arc::new(Chats::default());

    for action in [
        "start_chat",
        "steer_chat",
        "ui_start",
        "ui_open",
        "ui_setup",
    ] {
        let err = block_on_io(registry.page_action(
            "rogue",
            heiko_luau_plugins::Scope::Owner(
                heiko_ui_plugin::OwnerId::Personal,
            ),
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
            heiko_luau_plugins::registry::ActionCall {
                target: &block_on_io(crate::common::action_target(
                    &registry,
                    "rogue",
                    "r1",
                    &json!({}),
                )),
                action,
                args: &json!({}),

                settings: None,
                chats: Some(chats.clone()),
                decide: None,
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

#[test]
fn a_page_action_must_name_a_real_scope() {
    use heiko_luau_plugins::{Act, Scope};
    use heiko_ui_plugin::{OwnerId, agents::AgentId};
    let mut request = serde_json::json!({
        "act":"page_action","plugin":"notes","action":"save","args":{}
    });
    assert!(serde_json::from_value::<Act>(request.clone()).is_err());
    for invalid in [
        serde_json::Value::Null,
        serde_json::json!({"owner":".app"}),
        serde_json::json!({"owner":"alice"}),
        serde_json::json!({"owner":"../other"}),
    ] {
        request["scope"] = invalid;
        assert!(
            serde_json::from_value::<Act>(request.clone()).is_err(),
            "{request}"
        );
    }
    for scope in [
        Scope::App,
        Scope::Owner(OwnerId::Personal),
        Scope::Owner(AgentId::allocate().scope()),
    ] {
        request["scope"] = serde_json::json!(scope);
        let act = serde_json::from_value::<Act>(request.clone()).unwrap();
        assert!(
            matches!(act,Act::PageAction{scope:actual,..} if actual==scope)
        );
        assert_eq!(serde_json::to_value(act).unwrap(), request);
    }
}

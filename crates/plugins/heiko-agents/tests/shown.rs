//! How the interface words an agent: times relative to now, its
//! triggers, a name from its purpose, and its commands.

use heiko_agents::{
    Agent,
    Overview,
    ScheduleCadence,
    Trigger,
    TriggerKind,
    shown::suggest_name,
    ui::commands,
};

fn trigger(kind: TriggerKind) -> Trigger {
    Trigger {
        name: "t".into(),
        kind,
        last: None,
        next: None,
        error: None,
        live: None,
    }
}

fn agent(name: &str, triggers: Vec<Trigger>) -> Agent {
    Agent {
        triggers,
        used_today: 500_000,
        ..crate::common::stub_agent(name)
    }
}

#[test]
fn every_command_trigger_is_a_composer_command() {
    let overview = Overview {
        agents: vec![
            agent(
                "pr-triage",
                vec![
                    trigger(TriggerKind::Command {
                        command: "triage".into(),
                        hint: Some("<number>".into()),
                    }),
                    trigger(TriggerKind::Schedule(ScheduleCadence::Every {
                        every: "1h".parse().unwrap(),
                    })),
                ],
            ),
            agent(
                "digest",
                vec![trigger(TriggerKind::Command {
                    command: "digest".into(),
                    hint: None,
                })],
            ),
        ],
        ..Overview::default()
    };
    let listed: Vec<(String, String, String)> = commands(&overview)
        .into_iter()
        .map(|command| (command.name, command.args, command.hint))
        .collect();
    assert_eq!(
        listed,
        [
            ("triage".into(), "<number>".into(), "Tell pr-triage".into()),
            ("digest".into(), String::new(), "Tell digest".into()),
        ]
    );
}

#[test]
fn an_agent_is_the_chat_it_talks_in_only() {
    let overview = Overview {
        agents: vec![Agent {
            chat: Some("its-chat".into()),
            ..agent("pr-triage", Vec::new())
        }],
        ..Overview::default()
    };
    assert!(overview.agent_of_chat("pr-triage", "its-chat").is_some());
    // A sub-agent or chat in its repository is not the agent.
    assert!(overview.agent_of_chat("pr-triage", "a-sub-agent").is_none());
    // Before its first turn made its chat, no run is the agent.
    let unnamed = Overview {
        agents: vec![agent("pr-triage", Vec::new())],
        ..Overview::default()
    };
    assert!(unnamed.agent_of_chat("pr-triage", "its-chat").is_none());
}

#[test]
fn the_form_offers_the_person_s_mcp_servers_that_are_on() {
    use heiko_agents::ui::mcp_servers;
    let data = serde_json::json!({
        "started": true,
        "servers": [
            { "name": "github", "enabled": true },
            { "name": "linear" },
            { "name": "off", "enabled": false },
        ],
    });
    assert_eq!(mcp_servers(Some(&data)), ["github", "linear"]);
    // Without heiko-mcp's data, or with a shape it does not know, none.
    assert!(mcp_servers(None).is_empty());
    assert!(mcp_servers(Some(&serde_json::json!([1, 2]))).is_empty());
}

#[test]
fn a_form_left_unnamed_takes_its_purpose_s_name() {
    use heiko_agents::{
        Act,
        ui::{Form, FormState},
    };
    let form = Form {
        name: String::new(),
        purpose: "watch the advisories feed".into(),
        model: None,
        daily_cap: 1_000_000,
        window_secs: 30,
        servers: Default::default(),
        state: FormState::Editing { error: None },
    };
    let suggested = suggest_name(&form.purpose);
    assert_eq!(form.chosen_name(), suggested);
    let Ok(Act::Create { name, .. }) = form.act() else {
        panic!("the form makes an agent: {:?}", form.act())
    };
    assert_eq!(name.as_str(), suggested);
    // A name typed wins; one that is not a name is refused.
    let named = Form {
        name: " deps ".into(),
        ..form.clone()
    };
    assert_eq!(named.chosen_name(), "deps");
    let bad = Form {
        name: "Deps!".into(),
        ..form.clone()
    };
    assert!(bad.act().is_err());
    // Without a purpose there is nothing to do, nor a name from it.
    let empty = Form {
        purpose: " ".into(),
        ..form
    };
    assert_eq!(empty.chosen_name(), "");
    assert!(empty.act().is_err());
}

/// An agent's rows open the Agents page for its project, by the
/// project's id: an agent's repository is a project of one repository
/// under an id of its own, which is not the agent's name.
#[test]
fn an_agents_rows_name_its_project_not_its_name() {
    let greet = agent("greet", Vec::new());
    let entry = heiko_agents::ui::wakes_entry(&greet, "p-7f3a");
    assert_eq!(entry.to.params["project"], "p-7f3a");
    assert_eq!(entry.to.params[heiko_agents::ui::SECTION], "wakes");
    assert!(!entry.to.params.contains_key("repo"));
    // What the host says of the project finds the agent in the overview.
    let of = heiko_agents::OfProject {
        agent: Some("greet".into()),
    };
    let overview = Overview {
        agents: vec![greet],
        ..Overview::default()
    };
    assert!(overview.agent(of.agent.as_deref().unwrap()).is_some());
    assert!(overview.agent("p-7f3a").is_none());
}

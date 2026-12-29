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
                    trigger(TriggerKind::Schedule {
                        cadence: ScheduleCadence::Every {
                            every: "1h".parse().unwrap(),
                        },
                        next: None,
                    }),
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
    let first = &overview.agents[0];
    assert_eq!(
        first.triggers[0].label(&first.name),
        "/triage:pr-triage <number>"
    );
    let listed: Vec<(String, String, String)> = commands(&overview)
        .into_iter()
        .map(|command| (command.name, command.args, command.hint))
        .collect();
    assert_eq!(
        listed,
        [
            (
                "triage:pr-triage".into(),
                "<number>".into(),
                "Tell pr-triage".into()
            ),
            ("digest:digest".into(), String::new(), "Tell digest".into()),
        ]
    );
}

#[test]
fn a_picked_command_belongs_to_the_agent_after_a_rename() {
    let followup = || {
        trigger(TriggerKind::Command {
            command: "followup".into(),
            hint: Some("<customer>".into()),
        })
    };
    let mut overview = Overview {
        agents: vec![agent("milo", vec![followup()])],
        ..Overview::default()
    };
    let picked = commands(&overview).remove(0);
    overview.agents[0].name = "bea".into();
    overview.agents.push(agent("milo", vec![followup()]));
    let now = commands(&overview);
    assert_eq!(picked.name, "followup:milo");
    assert_eq!(now[0].name, "followup:bea");
    assert_eq!(now[0].target, picked.target);
    assert_eq!(now[1].name, picked.name);
    assert_ne!(now[1].target, picked.target);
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
    use heiko_agents::{Act, ui::Form};
    let form = Form {
        name: String::new(),
        purpose: "watch the advisories feed".into(),
        settings: heiko_agents::Settings::default(),
        servers: Default::default(),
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

#[test]
fn rename_keeps_inbox_links_stable_and_a_reused_name_has_its_own_inbox() {
    let original = agent("greet", Vec::new());
    let scope = original.id.scope();
    let entry = heiko_agents::ui::wakes_entry(&original);
    assert_eq!(entry.to.params["owner"], scope.to_string());
    assert_eq!(entry.to.params[heiko_agents::ui::SECTION], "wakes");
    let next = Agent {
        name: "review".into(),
        ..original
    };
    let reused = agent("greet", Vec::new());
    assert_ne!(
        heiko_agents::ui::wakes_entry(&reused).to.params,
        entry.to.params
    );
    assert_eq!(
        heiko_agents::ui::wakes_entry(&next).to.params,
        entry.to.params
    );
    let overview = Overview {
        agents: vec![next, reused],
        ..Overview::default()
    };
    assert_eq!(overview.owner(scope).unwrap().name, "review");
    assert!(overview.owner(heiko_ui_plugin::OwnerId::Personal).is_none());
}

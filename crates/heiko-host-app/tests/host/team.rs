use heiko_agents::{AgentId, NAME, ReasoningEffort};
use heiko_testing::scripted::ScriptedModel;
use heiko_ui::host::Host;
use serde_json::json;

use super::{
    REPO,
    fresh_checkout,
    instructions_of,
    jj_repo,
    open_change,
    register,
    reopen,
    wait_until_done,
};

pub(super) fn first_message(
    host: &Host,
    agent: AgentId,
    text: &str,
) -> heiko_ui_state::view::RunView {
    say(host, agent, text);
    let view = host
        .block_on(host.history())
        .unwrap()
        .into_iter()
        .find(|view| view.owner == agent.scope())
        .unwrap();
    wait_until_done(host, &view.id);
    view
}

pub(super) fn say(host: &Host, agent: AgentId, text: &str) {
    let message = json!({"act":"for","agent":agent,"operation":{"say":text}});
    host.block_on(host.plugin_act(NAME, message)).unwrap();
}

#[test]
fn team_messages_use_the_current_agent_choice_even_after_restart() {
    let data = tempfile::tempdir().unwrap();
    let model = ScriptedModel::new()
        .turn(|t| t.text("initial"))
        .turn(|t| t.text("updated"))
        .turn(|t| t.text("resumed"))
        .turn(|t| t.text("full chat"));
    let (agent, run) = {
        let (host, events) = reopen(data.path(), model.clone());
        let create = json!({
            "act": "create", "name": "milo", "purpose": "Plan the week",
            "settings": {"model": "gpt-6-sol", "effort": "high"}
        });
        let created = host
            .block_on(host.plugin_act(NAME, create))
            .unwrap()
            .unwrap();
        let agent = serde_json::from_value(created["id"].clone()).unwrap();
        let (host, channels) = host.drive(events);
        say(&host, agent, "Plan Monday");
        let run = host.block_on(host.history()).unwrap().remove(0).id;
        wait_until_done(&host, &run);

        let configure = json!({"act":"for","agent":agent,"operation":{"configure":{"field": "effort", "value": "low"}}});
        host.block_on(host.plugin_act(NAME, configure)).unwrap();
        say(&host, agent, "And Tuesday");
        wait_until_done(&host, &run);
        crate::common::host::close(host, channels);
        (agent, run)
    };
    let (host, events) = reopen(data.path(), model.clone());
    let (host, channels) = host.drive(events);
    say(&host, agent, "And Wednesday");
    wait_until_done(&host, &run);
    host.block_on(host.resume(&run, "And Thursday")).unwrap();
    wait_until_done(&host, &run);
    let history = host.block_on(host.history()).unwrap();
    assert_eq!(history.len(), 1);
    assert_eq!(history[0].id, run);
    let requests = model.requests();
    assert_eq!(requests.len(), 4);
    for (request, effort) in requests.iter().zip([
        ReasoningEffort::High,
        ReasoningEffort::Low,
        ReasoningEffort::Low,
        ReasoningEffort::Low,
    ]) {
        assert_eq!(request.settings.model, "gpt-6-sol");
        assert_eq!(request.settings.reasoning, Some(effort));
    }
    crate::common::host::close(host, channels);
}

#[test]
fn an_older_team_chat_remains_available_after_a_cold_start() {
    let home = tempfile::tempdir().unwrap();
    let (milo, chat) = {
        let (host, events) = reopen(home.path(), ScriptedModel::new());
        let host = host
            .with_repository(REPO, jj_repo(fresh_checkout()))
            .unwrap();
        let milo = register(&host, "milo");
        let (host, channels) = host.drive(events);
        let reply = host
            .block_on(host.plugin_act(
                NAME,
                json!({"act":"for","agent":milo,"operation":"chat"}),
            ))
            .unwrap()
            .unwrap();
        let chat = reply["run"].as_str().unwrap().to_owned();
        for _ in 0..51 {
            host.block_on(open_change(&host, milo, REPO)).unwrap();
        }
        crate::common::host::close(host, channels);
        (milo, chat)
    };
    let (host, _events) = reopen(home.path(), ScriptedModel::new());
    let history = host.block_on(host.history()).unwrap();
    assert_eq!(history.len(), 51);
    assert!(
        history
            .iter()
            .any(|run| run.owner == milo.scope() && run.id.0.as_ref() == chat)
    );
}

/// Only the model is scripted. Use the normal Inbox, tool discovery,
/// Codemode, bundle, workspace, app tests and catalog projection.
#[test]
fn a_message_can_build_and_reopen_an_app_without_a_repository() {
    let home = tempfile::tempdir().unwrap();
    let model = ScriptedModel::new()
        .turn(|t| {
            t.tool_call("codemode", json!({"code": r#"
                local draft = tools.workspace_read({app = "customers"})
                local source = tools.skill_example({name = "heiko-apps", example = "customers"})
                draft.files = source.files
                local saved = tools.workspace_save(draft)
                local tested = tools.app_test(saved.revision)
                assert(#tested.tests > 0)
                return tools.app_publish(saved.revision).view.title
            "#}))
        })
        .turn(|t| t.text("Published Customers."));
    let (host, events) = reopen(home.path(), model.clone());
    let milo = register(&host, "milo");
    let (host, channels) = host.drive(events);
    say(&host, milo, "Build me the Customers example.");
    let id = host.block_on(host.history()).unwrap().remove(0).id;
    wait_until_done(&host, &id);
    let requests = model.requests();
    assert_eq!(requests.len(), 2);
    let prompt = instructions_of(&requests[0]);
    assert!(prompt.contains("You are milo, an agent in heiko."));
    assert!(prompt.contains("workspace_read"), "{prompt}");
    let published = |host: &Host| {
        let catalog = host.block_on(host.catalog());
        let team = catalog.plugin_data[NAME].get::<heiko_agents::Overview>();
        let Some(app) = team
            .apps
            .iter()
            .find(|app| app.target.app.as_str() == "customers")
        else {
            panic!("Expected a published app. {:?}", requests[1].transcript);
        };
        assert_eq!(app.made_by, milo);
        assert_eq!(app.view.title(), "Customers");
        assert!(
            app.view
                .pages()
                .iter()
                .any(|p| p.title.as_str() == "Pipeline")
        );
        app.target.clone()
    };
    let app = published(&host);
    crate::common::host::close(host, channels);
    let (restarted, _events) = reopen(home.path(), ScriptedModel::new());
    assert_eq!(published(&restarted), app);
    assert!(
        home.path()
            .join("plugins/heiko-agents/apps/customers/app.luau")
            .is_file()
    );
}

/// The real host runs the answer in a session of its own, and both the
/// words and the steps behind them are there after a restart.
#[test]
fn an_agent_answers_in_the_chat_of_an_app_and_it_all_stays() {
    use heiko_agents::Overview;
    use heiko_ui_plugin::agents::chat::Said;

    let home = tempfile::tempdir().unwrap();
    let model = ScriptedModel::new()
        .turn(|t| {
            t.tool_call("codemode", json!({"code": r#"
                local draft = tools.workspace_read({app = "customers"})
                local source = tools.skill_example({name = "heiko-apps", example = "customers"})
                draft.files = source.files
                local saved = tools.workspace_save(draft)
                tools.app_test(saved.revision)
                return tools.app_publish(saved.revision).view.title
            "#}))
        })
        .turn(|t| t.text("Published Customers."))
        .turn(|t| {
            t.tool_call("codemode", json!({"code": r#"
                return #tools.app_chat({app = "customers"}).messages
            "#}))
        })
        .turn(|t| t.text("There are no customers yet."));
    let chat = |host: &Host| {
        let catalog = host.block_on(host.catalog());
        let team = catalog.plugin_data[NAME].get::<Overview>();
        let chat = team
            .chats
            .iter()
            .find(|chat| chat.app.as_str() == "customers");
        chat.expect("the chat of Customers").clone()
    };
    let answer = |host: &Host| {
        chat(host).messages.into_iter().find_map(|m| match m.said {
            Said::Agent { text, steps, .. } => Some((text, steps.unwrap())),
            _ => None,
        })
    };
    let (host, events) = reopen(home.path(), model.clone());
    let host = host
        .with_repository(REPO, jj_repo(fresh_checkout()))
        .unwrap();
    let milo = register(&host, "milo");
    let (host, channels) = host.drive(events);
    first_message(&host, milo, "Build me the Customers example.");
    let message = json!({"act": "app", "say": {
        "app": "customers", "text": "How many customers are there?",
    }});
    host.block_on(host.plugin_act(NAME, message)).unwrap();
    let end = std::time::Instant::now() + std::time::Duration::from_secs(30);
    let (text, steps) = loop {
        if let Some(answer) = answer(&host) {
            break answer;
        }
        assert!(std::time::Instant::now() < end, "{:?}", chat(&host));
        std::thread::sleep(std::time::Duration::from_millis(20));
    };
    assert_eq!(text, "There are no customers yet.");
    let heard = model.requests()[2].transcript.clone();
    assert!(
        format!("{heard:?}").contains("How many customers are there?"),
        "{heard:?}"
    );
    for _ in 0..51 {
        host.block_on(open_change(&host, milo, REPO)).unwrap();
    }
    crate::common::host::close(host, channels);

    let (host, _events) = reopen(home.path(), ScriptedModel::new());
    assert_eq!(answer(&host).unwrap(), (text, steps.clone()));
    let history = host.block_on(host.history()).unwrap();
    let seat = history.iter().find(|run| run.id == steps.run).unwrap();
    assert_eq!(seat.owner, milo.scope());
    assert!(seat.items.iter().any(|item| matches!(
        item,
        heiko_ui_state::view::Item::Events(card)
            if card.events[0].id == steps.event
    )));
}

#[test]
fn repository_grants_follow_agent_identity_until_the_checkout_is_removed() {
    use heiko_ui_plugin::agents::work::{
        RepositoryGrant,
        RepositoryPermission,
    };

    let home = tempfile::tempdir().unwrap();
    let remote = tempfile::tempdir().unwrap();
    super::served(remote.path(), "team/tracker");
    let open = || {
        let (host, events) = reopen(home.path(), ScriptedModel::new());
        (super::on_github(host, remote.path()), events)
    };
    let choice = |host: &Host, agent| {
        let catalog = host.block_on(host.catalog());
        let repo = catalog.repo("tracker").unwrap();
        let access = repo.agent_access.as_ref().unwrap();
        access.change(&repo.id, agent, RepositoryPermission::Checkout, true)
    };
    let granted = |host: &Host, agent| {
        let catalog = host.block_on(host.catalog());
        catalog
            .repo("tracker")
            .unwrap()
            .agent_access
            .as_ref()
            .unwrap()
            .checkout_grant(agent)
            .is_some()
    };

    let (milo, replacement, grant) = {
        let (host, _events) = open();
        host.block_on(host.clone_from_forge("team/tracker"))
            .unwrap();
        let milo = register(&host, "milo");
        assert!(!granted(&host, milo));
        let grant = choice(&host, milo);
        assert!(
            host.block_on(host.set_agent_repository(RepositoryGrant {
                agent: AgentId::allocate(),
                ..grant.clone()
            }))
            .is_err()
        );
        host.block_on(host.set_agent_repository(grant.clone()))
            .unwrap();
        assert!(granted(&host, milo));

        host.block_on(host.plugin_act(
            NAME,
            json!({"act":"for","agent":milo,"operation":{"rename":"atlas"}}),
        ))
        .unwrap();
        let replacement = register(&host, "milo");
        assert!(!granted(&host, replacement));
        (milo, replacement, grant)
    };

    let (host, _events) = open();
    assert!(granted(&host, milo));
    let peer = choice(&host, replacement);
    assert!(!granted(&host, replacement));
    // A pending click could still carry the last valid version before removal.
    let pending = RepositoryGrant {
        agent: replacement,
        version: peer.version,
        ..grant.clone()
    };
    host.block_on(host.remove_repo("tracker")).unwrap();
    let catalog = host.block_on(host.catalog());
    assert!(
        catalog
            .repo_by_id(&grant.repo)
            .unwrap()
            .agent_access
            .is_none()
    );
    assert!(
        host.block_on(host.set_agent_repository(pending.clone()))
            .is_err()
    );

    let again = host
        .block_on(host.clone_from_forge("team/tracker"))
        .unwrap();
    assert_eq!(again.id, grant.repo);
    assert!(!granted(&host, milo));
    assert_ne!(choice(&host, replacement).version, peer.version);
    for stale in [grant, pending] {
        assert!(host.block_on(host.set_agent_repository(stale)).is_err());
    }
    assert!(!granted(&host, milo));
    assert!(!granted(&host, replacement));
}

fn assert_tools_succeeded(model: &ScriptedModel, expected: &str) {
    let mut found = false;
    for request in model.requests() {
        for message in &request.transcript {
            if let heiko_ai::message::Message::ToolResult(result) = message {
                assert!(!result.is_error, "{:?}", result.content);
                found |= format!("{:?}", result.content).contains(expected);
            }
        }
    }
    assert!(found, "missing tool result {expected}");
}

/// The guide to teams was once longer than what a tool's output keeps in
/// the conversation, so every agent that loaded it read only its start.
#[test]
fn an_agent_reads_the_whole_of_a_guide_it_loads() {
    let home = tempfile::tempdir().unwrap();
    let skills = home.path().join("skills/long-guide");
    std::fs::create_dir_all(&skills).unwrap();
    let long = format!(
        "---\nname: long-guide\ndescription: Long.\n---\n{}The last line.",
        "A line of a long guide.\n".repeat(2000)
    );
    std::fs::write(skills.join("SKILL.md"), long).unwrap();
    let model = ScriptedModel::new()
        .turn(|t| t.tool_call("skill", json!({"name": "heiko-agents"})))
        .turn(|t| {
            t.tool_call(
                "skill",
                json!({
                    "name": "heiko-agents",
                    "reference": "references/repository-work.md",
                }),
            )
        })
        .turn(|t| t.tool_call("skill", json!({"name": "long-guide"})))
        .turn(|t| t.text("Read."));
    let (host, events) = reopen(home.path(), model.clone());
    let milo = register(&host, "milo");
    let (host, _channels) = host.drive(events);
    first_message(&host, milo, "Read your guides.");
    let read: Vec<String> = model
        .requests()
        .last()
        .unwrap()
        .transcript
        .iter()
        .filter_map(|message| match message {
            heiko_ai::message::Message::ToolResult(result) => {
                Some(heiko_ai::message::text_of(&result.content))
            }
            _ => None,
        })
        .collect();
    let [team, work, long] = read.as_slice() else {
        panic!("{read:?}");
    };
    assert!(team.contains("## Hand work over"), "{team}");
    assert!(team.contains("## Events"), "{team}");
    assert!(work.contains("## Open or merge"), "{work}");
    assert!(long.ends_with("The last line."), "{}", long.len());
}

mod changes;
mod github;
mod live;
mod rehearsal;
mod restore;

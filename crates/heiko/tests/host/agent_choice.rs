use heiko_agents::{AgentId, NAME, ReasoningEffort};
use heiko_testing::scripted::ScriptedModel;
use heiko_ui::host::Host;
use serde_json::json;

use super::{reopen, wait_until_done};

fn say(host: &Host, agent: AgentId, text: &str) {
    let message = json!({"act":"say", "agent":agent, "text":text});
    host.block_on(host.plugin_act(NAME, message)).unwrap();
}

#[test]
fn team_messages_use_the_current_agent_choice_even_after_restart() {
    let data = tempfile::tempdir().unwrap();
    let model = ScriptedModel::new()
        .turn(|t| t.text("initial"))
        .turn(|t| t.text("updated"))
        .turn(|t| t.text("resumed"));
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

        let configure = json!({
            "act": "configure", "agent": agent,
            "change": {"field": "effort", "value": "low"}
        });
        host.block_on(host.plugin_act(NAME, configure)).unwrap();
        say(&host, agent, "And Tuesday");
        wait_until_done(&host, &run);
        channels.closed.cancel();
        drop(channels);
        host.detach();
        (agent, run)
    };
    let (host, events) = reopen(data.path(), model.clone());
    let (host, channels) = host.drive(events);
    say(&host, agent, "And Wednesday");
    wait_until_done(&host, &run);
    let history = host.block_on(host.history()).unwrap();
    assert_eq!(history.len(), 1);
    assert_eq!(history[0].id, run);
    let requests = model.requests();
    assert_eq!(requests.len(), 3);
    for (request, effort) in requests.iter().zip([
        ReasoningEffort::High,
        ReasoningEffort::Low,
        ReasoningEffort::Low,
    ]) {
        assert_eq!(request.settings.model, "gpt-6-sol");
        assert_eq!(request.settings.reasoning, Some(effort));
    }
    channels.closed.cancel();
    drop(channels);
    host.detach();
}

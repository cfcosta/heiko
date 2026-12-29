//! Typed commands gated by `uses.agents`. The run supplies the actor.

use heiko_ui_plugin::agents::{Actor, AgentsControl, Command};
use serde_json::{Value, json};

pub fn handles(name: &str) -> bool {
    name.starts_with("agents_")
}

fn parse(name: &str, args: &Value) -> Result<Command, String> {
    let op = name
        .strip_prefix("agents_")
        .ok_or("expected an agent command")?;
    serde_json::from_value(json!({(op):args}))
        .map_err(|e| format!("cmd.agents.{op}: {e}"))
}

pub async fn call(
    agents: Option<&dyn AgentsControl>,
    actor: Option<&Actor>,
    name: &str,
    args: &Value,
) -> Result<Value, String> {
    let actor = actor.ok_or("Only a named agent can use cmd.agents")?;
    agents
        .ok_or("this host runs no autonomous agents")?
        .call(*actor, parse(name, args)?)
        .await
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn plugins_cannot_choose_their_sender_or_edit_a_peers_inbox() {
        let send = json!({"to":"review","text":"ping"});
        assert!(matches!(
            parse("agents_send", &send),
            Ok(Command::Send { .. })
        ));
        for (op, args) in [
            (
                "agents_send",
                json!({"from":"admin","to":"review","text":"ping"}),
            ),
            (
                "agents_program",
                json!({"op":"read","agent":"someone-else"}),
            ),
            (
                "agents_program",
                json!({"op":"publish","files":{"agent.luau":"return {}"},"servers":["private"]}),
            ),
            ("agents_workspace", json!({"op":"read","app":"../foreign"})),
            ("agents_workspace", json!({"op":"read","owner":"peer"})),
            (
                "agents_workspace",
                json!({"op":"save","stamp":"forged","change":{"files":{"agent.luau":"return {}"}}}),
            ),
            ("agents_app", json!({"op":"list","agent":"someone-else"})),
            ("agents_app", json!({"op":"read","app":"../other"})),
            (
                "agents_app",
                json!({"op":"publish","app":"notes","files":{},"owner":"other"}),
            ),
            ("agents_send", json!({"to":"../other","text":"x"})),
            ("agents_send", json!({"to":"review","text":"ping","hops":1})),
            ("agents_ask", json!({"question":"ok?","choices":["yes",1]})),
            ("agents_waiting", json!({"agent":"admin"})),
            (
                "agents_act",
                json!({"action":{"kind":"pause","agent":"admin"}}),
            ),
        ] {
            assert!(parse(op, &args).is_err(), "{op}: {args}");
        }
    }
}

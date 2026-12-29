//! Typed commands gated by `uses.agents`. The run supplies the actor.

use heiko_ui_plugin::agents::{
    Actor,
    AgentsControl,
    Command,
    github::Read,
    work::StartChange,
};
use serde_json::{Value, json};

pub fn handles(name: &str) -> bool {
    name.starts_with("agents_")
}

// Repository requests require the live tool context. They never enter
// the shared command enum used by lifecycle hooks.
pub(crate) fn repositories(args: &Value) -> Result<(), String> {
    if args.as_object().is_some_and(serde_json::Map::is_empty) {
        Ok(())
    } else {
        Err("cmd.agents.repositories takes no arguments".into())
    }
}

pub(crate) fn change(args: Value) -> Result<StartChange, String> {
    if !args.is_object() {
        return Err("cmd.agents.change expects an issue and repository".into());
    }
    serde_json::from_value(args).map_err(|e| format!("cmd.agents.change: {e}"))
}

pub(crate) fn github(args: Value) -> Result<Read, String> {
    if !args.is_object() {
        return Err("cmd.agents.github expects a repo, kind and number".into());
    }
    serde_json::from_value(args).map_err(|e| format!("cmd.agents.github: {e}"))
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
    fn github_reads_are_tool_only_and_cannot_supply_authority() {
        let request = json!({"repo":"team/api","kind":"pull","number":42});
        assert!(parse("agents_github", &request).is_err());
        assert_eq!(github(request.clone()).unwrap().number.get(), 42);
        for (field, value) in [
            ("repo", json!("team/api/other")),
            ("number", json!(0)),
            ("number", json!(1.5)),
            ("number", json!(9_007_199_254_740_992_u64)),
            ("kind", json!("merge")),
            ("caller", json!({"agent":"other","run":"some-run"})),
            ("run", json!("some-run")),
            ("agent", json!("other")),
        ] {
            let mut invalid = request.clone();
            invalid[field] = value;
            assert!(github(invalid).is_err(), "{field}");
        }
        assert!(github(json!(["team/api", "issue", 42])).is_err());
    }

    #[test]
    fn checkout_requests_are_tool_only_and_cannot_choose_a_caller() {
        let request = json!({"issue":"is-1","repository":"repo-a"});
        assert!(parse("agents_repositories", &json!({})).is_err());
        assert!(parse("agents_change", &request).is_err());
        assert!(repositories(&json!({})).is_ok());
        assert!(repositories(&json!({"agent":"other"})).is_err());
        assert!(repositories(&json!([])).is_err());
        assert!(change(request.clone()).is_ok());
        for field in ["agent", "inbox", "run"] {
            let mut forged = request.clone();
            forged[field] = json!("other");
            assert!(change(forged).is_err());
        }
        assert!(change(json!(["is-1", "repo-a"])).is_err());
    }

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

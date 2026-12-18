//! What a Luau plugin asks of autonomous agents (`heiko.cmd.agents.*`,
//! ADR 0071), gated by `uses.agents`.

use heiko_ui_plugin::agents::AgentsControl;
use serde_json::{Value, json};

/// Whether `name` is an `agents_*` command handled by this bridge.
pub fn handles(name: &str) -> bool {
    matches!(
        name,
        "agents_overview"
            | "agents_notify"
            | "agents_asked"
            | "agents_ask"
            | "agents_waiting"
            | "agents_hops_of"
            | "agents_send"
            | "agents_schedule"
            | "agents_scheduled"
            | "agents_unschedule"
            | "agents_act"
    )
}

fn agent_of<'a>(
    args: &'a Value,
    field: &str,
    default_repo: Option<&'a str>,
) -> Result<&'a str, String> {
    args[field]
        .as_str()
        .filter(|s| !s.is_empty())
        .or(default_repo)
        .ok_or_else(|| format!("missing `{field}` agent name"))
}

/// Dispatch an `agents_*` command against `agents`, using `default_repo` when
/// an explicit agent name is omitted.
pub async fn call(
    agents: Option<&dyn AgentsControl>,
    default_repo: Option<&str>,
    name: &str,
    args: &Value,
) -> Result<Value, String> {
    let agents = agents.ok_or("this host runs no autonomous agents")?;
    match name {
        "agents_overview" => Ok(agents.overview().await),
        "agents_notify" => {
            let agent = agent_of(args, "agent", default_repo)?;
            let text = args["text"]
                .as_str()
                .ok_or("`cmd.agents.notify` takes a `text` string")?;
            agents.notify(agent, text).await?;
            Ok(json!({ "ok": true }))
        }
        "agents_asked" => {
            let agent = agent_of(args, "agent", default_repo)?;
            let question = args["question"]
                .as_str()
                .ok_or("`cmd.agents.asked` takes a `question` string")?;
            let id = agents.asked(agent, question).await;
            Ok(json!({ "id": id }))
        }
        "agents_ask" => {
            let agent = agent_of(args, "agent", default_repo)?;
            let question = args["question"]
                .as_str()
                .ok_or("`cmd.agents.ask` takes a `question` string")?;
            let choices: Vec<String> = args["choices"]
                .as_array()
                .map(|list| {
                    list.iter()
                        .filter_map(|v| v.as_str().map(str::to_owned))
                        .collect()
                })
                .unwrap_or_default();
            let id = agents.ask(agent, question, choices).await?;
            Ok(json!({ "id": id }))
        }
        "agents_waiting" => {
            let agent = agent_of(args, "agent", default_repo)?;
            Ok(agents.waiting(agent).await)
        }
        "agents_hops_of" => {
            let input = args["input"].as_str().unwrap_or_default();
            let hops = agents.hops_of(input).await?;
            Ok(json!({ "hops": hops }))
        }
        "agents_send" => {
            let from = agent_of(args, "from", default_repo)?;
            let to = args["to"]
                .as_str()
                .ok_or("`cmd.agents.send` takes a `to` string")?;
            let text = args["text"]
                .as_str()
                .ok_or("`cmd.agents.send` takes a `text` string")?;
            let hops = args["hops"].as_u64().unwrap_or(1);
            agents.send_message(from, to, text, hops).await?;
            Ok(json!({ "ok": true }))
        }
        "agents_schedule" => {
            let agent = agent_of(args, "agent", default_repo)?;
            let plan =
                args.get("plan").cloned().unwrap_or_else(|| args.clone());
            agents.schedule(agent, plan).await
        }
        "agents_scheduled" => {
            let agent = agent_of(args, "agent", default_repo)?;
            Ok(agents.scheduled(agent).await)
        }
        "agents_unschedule" => {
            let agent = agent_of(args, "agent", default_repo)?;
            let sched_name = args["name"]
                .as_str()
                .ok_or("`cmd.agents.unschedule` takes a `name` string")?;
            let removed = agents.unschedule(agent, sched_name).await;
            Ok(json!({ "removed": removed }))
        }
        "agents_act" => {
            let action = args
                .get("action")
                .cloned()
                .ok_or("`cmd.agents.act` takes an `action` value")?;
            let answer = agents.act(action).await?;
            Ok(answer.unwrap_or(Value::Null))
        }
        _ => Err(format!("unknown agents command `{name}`")),
    }
}

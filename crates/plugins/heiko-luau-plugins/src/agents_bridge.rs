//! Typed commands gated by `uses.agents`. The run supplies the actor.

use heiko_ui_plugin::agents::{
    Actor,
    AgentsControl,
    Command,
    apps::Step,
    github::{Pull, Read},
    work::{Decide, IssueId, Report, StartChange},
};
use serde_json::Value;

pub fn operation(name: &str) -> Option<&str> {
    name.strip_prefix("agents_")
}

/// Tool calls are parsed once into the vocabulary of the required port.
/// Lifecycle hooks can only decode the separate agent command vocabulary.
pub(crate) enum Live {
    Inbox(InboxCommand),
    Worker(Report),
}

pub(crate) enum InboxCommand {
    Repositories,
    RequestRepository {
        repo: heiko_ui_plugin::forge::RepositoryName,
    },
    Github(Read),
    Pull(Pull),
    Change(StartChange),
    Inspect(IssueId),
    Review(Decide),
}

#[derive(serde::Deserialize)]
#[serde(deny_unknown_fields)]
struct Empty {}

#[derive(serde::Deserialize)]
#[serde(deny_unknown_fields)]
struct RequestRepository {
    repo: heiko_ui_plugin::forge::RepositoryName,
}

#[derive(serde::Deserialize)]
#[serde(deny_unknown_fields)]
struct Inspect {
    issue: IssueId,
}

fn fields<T: serde::de::DeserializeOwned>(
    op: &str,
    args: &mut Value,
) -> Result<T, String> {
    if !args.is_object() {
        return Err(format!("cmd.agents.{op} expects an object"));
    }
    serde_json::from_value(args.take())
        .map_err(|e| format!("cmd.agents.{op}: {e}"))
}

pub(crate) fn live(op: &str, args: &mut Value) -> Result<Option<Live>, String> {
    use InboxCommand as Inbox;
    let command = match op {
        "report" => return fields(op, args).map(Live::Worker).map(Some),
        "repositories" => {
            let Empty {} = fields(op, args)?;
            Inbox::Repositories
        }
        "request_repository" => {
            let RequestRepository { repo } = fields(op, args)?;
            Inbox::RequestRepository { repo }
        }
        "github" => Inbox::Github(fields(op, args)?),
        "pull" => Inbox::Pull(fields(op, args)?),
        "change" => Inbox::Change(fields(op, args)?),
        "change_status" => {
            let Inspect { issue } = fields(op, args)?;
            Inbox::Inspect(issue)
        }
        "review_change" => Inbox::Review(fields(op, args)?),
        _ => return Ok(None),
    };
    Ok(Some(Live::Inbox(command)))
}

fn parse(op: &str, args: Value) -> Result<Command, String> {
    // Move workspace files into the externally tagged command.
    serde_json::from_value([(op, args)].into_iter().collect())
        .map_err(|e| format!("cmd.agents.{op}: {e}"))
}

pub async fn call(
    agents: Option<&dyn AgentsControl>,
    actor: Option<&Actor>,
    step: Option<Step>,
    op: &str,
    args: Value,
) -> Result<Value, String> {
    let actor = actor.ok_or("Only a named agent can use cmd.agents")?;
    agents
        .ok_or("this host runs no autonomous agents")?
        .call(*actor, step, parse(op, args)?)
        .await
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    fn repository(op: &str, mut args: Value) -> Result<InboxCommand, String> {
        match live(op, &mut args)? {
            Some(Live::Inbox(request)) => Ok(request),
            _ => Err("expected an Inbox command".into()),
        }
    }

    #[test]
    fn only_typed_reports_and_reviews_can_reach_the_host() {
        let candidate = json!({"kind":"candidate", "summary":"Ready", "evidence":["verified file"]});
        assert!(matches!(
            live("report", &mut candidate.clone()),
            Ok(Some(Live::Worker(_)))
        ));
        assert!(parse("report", candidate.clone()).is_err());
        for (key, value) in [
            ("revision", json!("forged")),
            ("actor", json!("milo")),
            ("run", json!("x")),
            ("evidence", json!([])),
            ("evidence", json!([" "])),
            ("verified", json!(true)),
        ] {
            let mut forged = candidate.clone();
            forged[key] = value;
            assert!(live("report", &mut forged).is_err(), "{key}");
        }
        let accept = json!({"issue":"is-1", "receipt":"b276131d-1bb0-4194-a944-c7e750c49c01",
            "decision":{"kind":"accept", "findings":["satisfied"], "answer":"done"}});
        assert!(matches!(
            repository("review_change", accept.clone()),
            Ok(InboxCommand::Review(_))
        ));
        assert!(parse("review_change", accept.clone()).is_err());
        for key in ["issue", "receipt", "decision"] {
            let mut missing = accept.clone();
            missing.as_object_mut().unwrap().remove(key);
            assert!(repository("review_change", missing).is_err());
        }
        assert!(repository("change_status", json!(["is-1"])).is_err());
        assert!(
            repository(
                "change_status",
                json!({"issue":"is-1","agent":"other"})
            )
            .is_err()
        );
    }

    #[test]
    fn a_repository_request_only_names_a_clone_and_requires_a_tool() {
        let op = "request_repository";
        let args = json!({"repo":"team/api"});
        assert!(parse(op, args.clone()).is_err());
        assert!(matches!(
            repository(op, args.clone()),
            Ok(InboxCommand::RequestRepository { repo }) if repo.as_str() == "team/api"
        ));
        for bad in [
            json!({}),
            json!(["team/api"]),
            json!({"repo":"https://github.com/team/api"}),
            json!({"repo":"team/.."}),
        ] {
            assert!(repository(op, bad).is_err());
        }
        for field in ["allow", "agent", "actor", "run", "issue", "grant"] {
            let mut forged = args.clone();
            forged[field] = json!(true);
            assert!(repository(op, forged).is_err(), "{field}");
        }
    }

    #[test]
    fn github_reads_are_tool_only_and_cannot_supply_authority() {
        let request = json!({"repo":"team/api","kind":"pull","number":42});
        assert!(parse("github", request.clone()).is_err());
        assert!(
            matches!(repository("github", request.clone()),Ok(InboxCommand::Github(read)) if read.number.map(heiko_ui_plugin::agents::github::Number::get)==Some(42))
        );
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
            assert!(repository("github", invalid).is_err(), "{field}");
        }
        assert!(
            repository("github", json!(["team/api", "issue", 42])).is_err()
        );
    }

    #[test]
    fn a_pull_action_cannot_retarget_a_checkout_or_supply_authority() {
        let request =
            |action| json!({"repo":"acme/api","issue":"is-1","action":action});
        let sha = "1".repeat(40);
        let merge = request(json!({"kind":"merge","number":12,"head_sha":sha}));
        assert!(parse("pull", merge.clone()).is_err());
        assert!(matches!(
            repository("pull", merge.clone()),
            Ok(InboxCommand::Pull(_))
        ));
        for action in [
            json!({"kind":"prepare","run":"another"}),
            json!({"kind":"open","proposal":"a branch"}),
            json!({"kind":"open","proposal":"b276131d-1bb0-4194-a944-c7e750c49c01","keep_pushing":true}),
            json!({"kind":"merge","number":12,"head_sha":"main"}),
            json!({"kind":"merge","number":12,"head_sha":sha,"method":"rebase"}),
            json!({"kind":"merge","number":0,"head_sha":sha}),
        ] {
            assert!(
                repository("pull", request(action.clone())).is_err(),
                "{action}"
            );
        }
        for key in ["agent", "run", "token", "url", "grant"] {
            let mut forged = merge.clone();
            forged[key] = json!("other");
            assert!(repository("pull", forged).is_err(), "{key}");
        }
    }

    #[test]
    fn checkout_requests_are_tool_only_and_cannot_choose_a_caller() {
        let request = json!({"issue":"is-1","repository":"repo-a"});
        assert!(parse("repositories", json!({})).is_err());
        assert!(parse("change", request.clone()).is_err());
        assert!(repository("repositories", json!({})).is_ok());
        assert!(repository("repositories", json!({"agent":"other"})).is_err());
        assert!(repository("repositories", json!([])).is_err());
        assert!(repository("change", request.clone()).is_ok());
        for field in ["agent", "inbox", "run"] {
            let mut forged = request.clone();
            forged[field] = json!("other");
            assert!(repository("change", forged).is_err());
        }
        assert!(repository("change", json!(["is-1", "repo-a"])).is_err());
    }

    #[test]
    fn plugins_cannot_choose_their_sender_or_edit_a_peers_inbox() {
        let send = json!({"to":"review","text":"ping"});
        assert!(matches!(parse("send", send), Ok(Command::Send { .. })));
        let create =
            json!({"name":"research","purpose":"Track competitor releases"});
        assert!(matches!(
            parse("create", create),
            Ok(Command::Create { .. })
        ));
        for (op, args) in [
            (
                "create",
                json!({"name":"research","purpose":"Track","servers":["github"]}),
            ),
            ("create", json!({"name":"Bad Name","purpose":"Track"})),
            ("create", json!({"name":"research","purpose":"   "})),
            ("send", json!({"from":"admin","to":"review","text":"ping"})),
            ("program", json!({"op":"read","agent":"someone-else"})),
            (
                "program",
                json!({"op":"publish","files":{"agent.luau":"return {}"},"servers":["private"]}),
            ),
            ("workspace", json!({"op":"read","app":"../foreign"})),
            ("workspace", json!({"op":"read","owner":"peer"})),
            (
                "workspace",
                json!({"op":"save","stamp":"forged","change":{"files":{"agent.luau":"return {}"}}}),
            ),
            ("app", json!({"op":"list","agent":"someone-else"})),
            ("app", json!({"op":"read","app":"../other"})),
            (
                "app",
                json!({"op":"publish","app":"notes","files":{},"owner":"other"}),
            ),
            ("send", json!({"to":"../other","text":"x"})),
            ("send", json!({"to":"review","text":"ping","hops":1})),
            ("ask", json!({"question":"ok?","choices":["yes",1]})),
            ("waiting", json!({"agent":"admin"})),
            ("act", json!({"action":{"kind":"pause","agent":"admin"}})),
        ] {
            assert!(parse(op, args).is_err(), "{op}");
        }
    }
}

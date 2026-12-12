//! A click may queue work for the desktop without changing the widget tree.
//! Inspect the typed requests, never execute them or print clipboard contents.
use std::path::Path;

use serde_json::{Value, json};

use super::{App, Transition, actions::Outcome, label};

pub(super) struct Requests {
    actions: Vec<Value>,
    pub(super) clipboard: Vec<String>,
}

impl Requests {
    pub(super) fn drain(app: &mut App) -> Result<Self, String> {
        let actions = app.call(json!({"op":"take_desktop_actions"}))?;
        let clipboard = app.call(json!({"op":"take_clipboard"}))?;
        Ok(Self {
            actions: serde_json::from_value(actions)
                .map_err(|e| e.to_string())?,
            clipboard: serde_json::from_value(clipboard)
                .map_err(|e| e.to_string())?,
        })
    }

    pub(super) fn kinds(&self) -> Vec<&Value> {
        self.actions.iter().map(|a| &a["action"]).collect()
    }

    pub(super) fn check(
        &self,
        edge: &Transition<'_>,
        id: &str,
        commands: &[&str],
    ) -> Outcome {
        let caption = label(edge.before, id).unwrap_or_default();
        let mut copy = false;
        let target = match (edge.screen, caption) {
            ("pr-opened" | "ship-ready" | "ship-stale", _)
                if id == "pr-github-btn" =>
            {
                "https://github.com/cfcosta/heiko-agent/pull/142"
            }
            ("github", "Copy code and open GitHub again") => {
                copy = true;
                "https://github.com/login/device"
            }
            (
                "github-signed-in",
                "Give heiko's GitHub App access to more repositories",
            ) => {
                "https://github.com/apps/ascend-repository-cfcosta/installations/new"
            }
            ("model-signed-in", "Manage usage") => {
                "https://chatgpt.com/#settings/Usage"
            }
            ("plan-signing-in", "Open the page again") => {
                heiko_demo::DEMO_AUTHORIZE_URL
            }
            ("not-eligible", "Learn more") => "https://help.openai.com",
            ("skills", "Open folder") => "person-skills",
            _ if self.actions.is_empty() && self.clipboard.is_empty() => {
                return Ok(None);
            }
            _ => return Err("unexpected desktop or clipboard request".into()),
        };
        let correct = if target == "person-skills" {
            matches!(&self.actions[..], [action] if action["action"]=="reveal_path"
                && action["target"].as_str().is_some_and(|p| Path::new(p).is_absolute() && Path::new(p).ends_with(target)))
        } else {
            self.actions == [json!({"action":"open_url","target":target})]
        };
        let copied = if copy {
            self.clipboard == [heiko_demo::github::DEVICE_CODE]
        } else {
            self.clipboard.is_empty()
        };
        if correct && copied && commands.is_empty() && edge.from == edge.to {
            Ok(Some("command"))
        } else {
            Err(format!(
                "incorrect desktop action or clipboard for {caption:?}"
            ))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn require_exact_target_and_one_matching_clipboard_write() {
        let page = json!("Setup");
        let button =
            json!([{"id":"code","text":"Copy code and open GitHub again"}]);
        let edge = Transition {
            screen: "github",
            mode: "phone",
            from: &page,
            to: &page,
            before: &button,
            after: &button,
            events: &Value::Null,
        };
        let url = json!({"action":"open_url","target":"https://github.com/login/device"});
        let mut requests = Requests {
            actions: vec![url.clone()],
            clipboard: vec![heiko_demo::github::DEVICE_CODE.to_owned()],
        };
        assert_eq!(requests.check(&edge, "code", &[]), Ok(Some("command")));
        assert!(requests.check(&edge, "other", &[]).is_err());
        assert!(requests.check(&edge, "code", &["PluginAct"]).is_err());
        requests.actions.push(url);
        assert!(requests.check(&edge, "code", &[]).is_err());
        requests.actions.pop();
        requests.clipboard.clear();
        assert!(requests.check(&edge, "code", &[]).is_err());
        requests.clipboard.push("wrong".into());
        assert!(requests.check(&edge, "code", &[]).is_err());
        requests.clipboard[0] = heiko_demo::github::DEVICE_CODE.to_owned();
        requests.actions[0]["target"] = json!("https://github.com");
        assert!(requests.check(&edge, "code", &[]).is_err());
    }
}

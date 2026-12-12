//! Check the destination independently of the emitted command. Generated
//! plugin control IDs contain layout offsets, so use the fixture and caption.
use serde_json::json;

use super::{Transition, actions::Outcome, label};

impl Transition<'_> {
    pub(super) fn plugin_action(&self, id: &str, commands: &[&str]) -> Outcome {
        let caption = label(self.before, id).unwrap_or_default();
        let event = &self.events[0];
        let envelope = &event["PluginAct"];
        let act = &envelope["action"];
        let args = &act["args"];
        let sent = |plugin: &str, matches: bool| {
            if commands == ["PluginAct"]
                && envelope["plugin"] == plugin
                && matches
            {
                Ok(Some("command"))
            } else {
                Err(format!(
                    "expected one {plugin} command for {caption:?} on {}",
                    self.screen
                ))
            }
        };
        let luau = |plugin: &str, kind: &str, matches: bool| {
            sent(
                "heiko-luau-plugins",
                act["project"] == "heiko-agent"
                    && act["plugin"] == plugin
                    && act["act"] == kind
                    && matches,
            )
        };
        if let Some(key) = id.strip_prefix("inbox-plugin-act-") {
            let Some((target, _)) = key.rsplit_once('-') else {
                return Ok(None);
            };
            match caption {
                "Send it back" | "Let it through" => {
                    return luau(
                        "heiko-constitution",
                        "project_action",
                        act["action"]
                            == if caption == "Send it back" {
                                "send_back"
                            } else {
                                "fine"
                            }
                            && args["ids"] == json!([target]),
                    );
                }
                "Approve" | "Not now" if target.starts_with("server:") => {
                    return sent(
                        "heiko-mcp",
                        act["act"]
                            == if caption == "Approve" {
                                "approve"
                            } else {
                                "later"
                            }
                            && act["project"] == "heiko-agent"
                            && target
                                == format!(
                                    "server:{}:{}",
                                    act["server"].as_str().unwrap_or_default(),
                                    act["hash"].as_str().unwrap_or_default()
                                ),
                    );
                }
                _ => return Ok(None),
            }
        }
        if id.starts_with("issue-priority-") || id.starts_with("issue-triage-")
        {
            let issue = args["issue"].as_str().unwrap_or_default();
            let correct =
                if let Some(priority) = id.strip_prefix("issue-priority-") {
                    act["action"] == "edit" && args["priority"] == priority
                } else {
                    act["action"] == "triage"
                        && id
                            == format!(
                                "issue-triage-{issue}-{}",
                                args["to"].as_str().unwrap_or_default()
                            )
                };
            return luau(
                "heiko-issues",
                "project_action",
                correct
                    && self.from == &format!("Issue {{ issue: {issue:?} }}"),
            );
        }
        for decision in ["confirm", "refuse"] {
            if let Some(key) = id.strip_prefix(&format!("move-{decision}-")) {
                return luau(
                    "heiko-issues",
                    "project_action",
                    act["action"] == decision && args["move"] == key,
                );
            }
        }
        if id.starts_with("heiko-luau-plugins-heiko.run.")
            && id.ends_with(":button")
        {
            let plugin = match self.screen.split('-').next() {
                Some("ask") => "heiko-ask",
                Some("goal") => "heiko-goal",
                Some("outputs") => "heiko-outputs",
                Some("plan") => "heiko-plan",
                Some("scheduled") => "heiko-schedule",
                Some("watcher") => "heiko-watcher",
                _ => return Ok(None),
            };
            if caption == "Cancel the run" {
                return if commands == ["Cancel"]
                    && event["Cancel"]["run"] == "retry-after"
                {
                    Ok(Some("command"))
                } else {
                    Err("expected cancellation of retry-after".into())
                };
            }
            let run = act["run"].as_str().unwrap_or_default();
            let correct = match caption {
                "Approve v1" | "Approve v2" => {
                    act["action"] == "approve"
                        && caption == format!("Approve v{}", args["version"])
                }
                "pause" | "clear" | "edit" => {
                    act["action"] == "act" && args["what"] == caption
                }
                "Cancel" if plugin == "heiko-plan" => {
                    act["action"] == "cancel_edit"
                }
                "Cancel" | "Reschedule" if plugin == "heiko-schedule" => {
                    // The compose form precedes the rows. The reschedule form
                    // replaces the last row. Both forms also say Cancel.
                    let ordinal = self.before.as_array().and_then(|elements| {
                        elements
                            .iter()
                            .filter(|el| {
                                el["text"] == caption
                                    && el["id"].as_str().is_some_and(|key| {
                                        key.starts_with(
                                            "heiko-luau-plugins-heiko.run.",
                                        )
                                    })
                            })
                            .position(|el| el["id"] == id)
                    });
                    let targets: &[&str] = match (self.screen, caption) {
                        ("scheduled-composing", "Cancel") => {
                            &["", "recheck-415", "release-notes"]
                        }
                        ("scheduled-rescheduling", _) => {
                            &["recheck-415", "follow-up", ""]
                        }
                        _ => &["recheck-415", "release-notes"],
                    };
                    match ordinal.and_then(|n| targets.get(n)).copied() {
                        Some("") => {
                            act["action"] == "close_form"
                                && args.get("name").is_none()
                        }
                        Some(name) => {
                            args["name"] == name
                                && act["action"]
                                    == if caption == "Cancel" {
                                        "cancel"
                                    } else {
                                        "reschedule_open"
                                    }
                        }
                        None => false,
                    }
                }
                "Send answers" => act["action"] == "send",
                "Decline" => act["action"] == "decline",
                "Next" => act["action"] == "next",
                _ => {
                    act["action"].as_str().is_some_and(|name| !name.is_empty())
                }
            };
            return luau(
                plugin,
                "action",
                correct
                    && !run.is_empty()
                    && self.from == &format!("Run(RunId({run:?}))"),
            );
        }
        if id.starts_with("heiko-phones-page-phones.") {
            let expected = match caption {
                "On" | "Off" => json!({"act":"allow","allow":caption=="On"}),
                "wlan0" => json!({"act":"listen-on","ip":"192.168.1.20"}),
                "Revoke" => json!({"act":"revoke","id":"d1"}),
                "New code" => json!({"act":"show-code"}),
                _ => return Ok(None),
            };
            return sent("heiko-phones", act == &expected);
        }
        if id.starts_with("heiko-direnv-heiko.run.composer-")
            && matches!(caption, "Load it" | "Run without it")
        {
            return sent(
                "heiko-direnv",
                act["act"] == "decide"
                    && act["load"] == (caption == "Load it")
                    && act["repo"] == "heiko-agent",
            );
        }
        Ok(None)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reject_cross_run_and_stale_plan_approval() {
        let id = "heiko-luau-plugins-heiko.run.test:button";
        let before = json!([{"id":id,"text":"Approve v2"}]);
        let route = json!(r#"Run(RunId("current"))"#);
        for (run, version, ok) in [
            ("current", 2, true),
            ("other", 2, false),
            ("current", 1, false),
        ] {
            let events = json!([{"PluginAct":{
                "plugin":"heiko-luau-plugins",
                "action":{"act":"action","action":"approve","plugin":"heiko-plan",
                    "project":"heiko-agent","run":run,"args":{"version":version}}
            }}]);
            let edge = Transition {
                screen: "plan-first-edited",
                mode: "desktop",
                from: &route,
                to: &route,
                before: &before,
                after: &before,
                events: &events,
            };
            let result = edge.check(id, &["PluginAct"]);
            if ok {
                assert_eq!(result, Ok(Some("command")));
            } else {
                assert!(result.is_err());
            }
        }
    }
}

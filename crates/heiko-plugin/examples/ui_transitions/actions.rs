//! Expectations for controls whose IDs identify a command or linked object.
//! Unknown actions stay in the coverage gaps.
use serde_json::{Value, json};

use super::{Transition, label};

pub(super) type Outcome = Result<Option<&'static str>, String>;

pub(super) fn check(ok: bool, kind: &'static str, expected: &str) -> Outcome {
    if ok {
        Ok(Some(kind))
    } else {
        Err(format!("expected {expected}"))
    }
}

impl Transition<'_> {
    pub(super) fn ui_change(
        &self,
        commands: &[&str],
        plugin: &str,
        key: &str,
        value: Value,
    ) -> Outcome {
        let event = &self.events[0]["Ui"]["event"];
        check(
            self.from == self.to
                && commands == ["Ui"]
                && event["plugin"] == plugin
                && event["key"] == key
                && event.get("value") == Some(&value),
            "selection",
            &format!("{plugin} UI change to {key}"),
        )
    }

    pub(super) fn plugin_command(
        &self,
        commands: &[&str],
        plugin: &str,
        payload: Value,
    ) -> Outcome {
        let sent = &self.events[0]["PluginAct"];
        check(
            self.from == self.to
                && commands == ["PluginAct"]
                && sent["plugin"] == plugin
                && sent["action"] == payload,
            "command",
            &format!(
                "one {plugin} action with the expected target and arguments"
            ),
        )
    }

    pub(super) fn local_route(
        &self,
        commands: &[&str],
        route: &str,
    ) -> Outcome {
        check(self.to == route && commands.is_empty(), "route", route)
    }

    pub(super) fn action(&self, id: &str, commands: &[&str]) -> Outcome {
        let event = &self.events[0];
        let local = self.from == self.to && commands.is_empty();
        let command = |kind: &str, ok: bool| {
            check(commands == [kind] && ok, "command", kind)
        };
        let route = |to: &str| check(self.to == to, "route", to);
        let shown = |key: &str| {
            check(local && label(self.after, key).is_some(), "overlay", key)
        };
        if let Some(call) = id.strip_prefix("tool-toggle-") {
            let key = format!("tool-body-{call}");
            return check(
                local
                    && label(self.before, &key).is_some()
                        != label(self.after, &key).is_some(),
                "overlay",
                "tool body visibility to toggle",
            );
        }
        if let Some(run) = id.strip_prefix("active-close-") {
            return command(
                "CloseRun",
                event["CloseRun"]["run"] == run
                    && label(self.after, &format!("active-run-{run}"))
                        .is_none(),
            );
        }
        if let Some(run) = id.strip_prefix("inbox-done-item-inbox-done-") {
            return if self.mode == "phone" {
                route(&format!("Run(RunId({run:?}))"))
            } else {
                route(&format!(
                    "Inbox {{ done: true, item: Some(\"inbox-done-{run}\") }}"
                ))
            };
        }
        if let Some(name) = id.strip_prefix("plugin-toggle-") {
            let enabled = match label(self.before, id) {
                Some("on") => false,
                Some("off") => true,
                _ => return Err("missing initial plugin status".into()),
            };
            return command(
                "PluginAct",
                event["PluginAct"]["plugin"] == "heiko-luau-plugins"
                    && event["PluginAct"]["action"]
                        == json!({"act":"set_enabled","enabled":enabled,"plugin":name})
                    && label(self.after, id)
                        == Some(if enabled { "on" } else { "off" }),
            );
        }
        if let Some(name) = id
            .strip_prefix("plugin-")
            .filter(|_| self.from == "Plugins")
        {
            return route(&format!(
                r#"Plugin {{ plugin: "heiko-luau-plugins", page: "luau-plugins", params: {{"entry": "{name}"}} }}"#
            ));
        }
        if let Some(num) = id.strip_prefix("outbox-discard-") {
            let seq = num.parse::<u64>().map_err(|e| e.to_string())?;
            return command("Pair", event["Pair"] == json!({"Discard":seq}));
        }
        if let Some(project) = id.strip_prefix("repo-move-heiko-plugins-") {
            return command(
                "MoveRepo",
                event["MoveRepo"]
                    == json!({"project":project,"repo":"heiko-plugins"}),
            );
        }
        if let Some(run) = id.strip_prefix("ws-pick-target-") {
            return check(
                local
                    && label(self.after, "ws-btn-move-to-run")
                        == Some(&format!("Move to {run}")),
                "selection",
                "selected run in Move button",
            );
        }
        if let Some(key) = id.strip_prefix("ws-combined-file-") {
            let (repo, path) = match key {
                "1" => ("heiko-agent", "crates/heiko-ai/src/ws/io/driver.rs"),
                "2" => ("heiko-agent", "crates/heiko-ai/tests/retry_after.rs"),
                "3" => ("heiko-plugins", "plugins/heiko-checks/init.luau"),
                _ => return Ok(None),
            };
            let load = &event["LoadProjectWorkspaceFileDiff"];
            return command(
                "LoadProjectWorkspaceFileDiff",
                load["project"] == "heiko-agent"
                    && load["repo"] == repo
                    && load["path"] == path,
            );
        }
        match id {
            "pair-retry-btn" | "outbox-send-now" => {
                command("Pair", event["Pair"] == "Retry")
            }
            "pair-trust-btn" => command("Pair", event["Pair"] == "Trust"),
            "pair-cancel-btn" => command("Pair", event["Pair"] == "Cancel"),
            "repo-update-heiko-plugins" => command(
                "UpdateRepo",
                event["UpdateRepo"]["repo"] == "heiko-plugins",
            ),
            "repo-remove-heiko-plugins" => command(
                "RemoveRepo",
                event["RemoveRepo"]["repo"] == "heiko-plugins",
            ),
            "add-repository" => {
                command("RefreshRepos", self.to == "Setup(Repos)")
            }
            "ws-btn-discard" => shown("ws-discard-confirm"),
            "ws-primary-terminal" | "ws-header-terminal" => {
                shown("ws-terminal-picker")
            }
            "ws-primary-resolve" => command(
                "ResolveWorkspaceConflictsWithAgent",
                event["ResolveWorkspaceConflictsWithAgent"]["project"]
                    == "heiko-agent",
            ),
            "ws-cancel-queued" | "ws-routing-cancel-queued" => command(
                "CancelQueuedWorkspaceRoute",
                event["CancelQueuedWorkspaceRoute"]["project"] == "heiko-agent",
            ),
            "ws-dirty-open-0" | "ws-dirty-open-1" | "ws-conflict-open-0" => {
                let file = if id.ends_with("-1") {
                    json!(["heiko-plugins", "plugins/heiko-checks/init.luau"])
                } else {
                    json!(["heiko-agent", "crates/heiko-ai/src/retry.rs"])
                };
                command(
                    "OpenProjectInEditor",
                    event["OpenProjectInEditor"]["project"] == "heiko-agent"
                        && event["OpenProjectInEditor"]["file"] == file,
                )
            }
            "issue-back-btn" => {
                route("Issues { view: Board, column: None, filters: {} }")
            }
            "issue-edit" | "issue-edit-cancel" => check(
                self.from == self.to
                    && commands.iter().all(|c| *c == "Ui")
                    && label(self.after, "issue-edit-form").is_some()
                        == (id == "issue-edit"),
                "overlay",
                "issue edit form to toggle",
            ),
            "setup-cancel" => route("Inbox { done: false, item: None }"),
            "inbox-open-run" => route(
                if self
                    .from
                    .as_str()
                    .is_some_and(|s| s.starts_with("Inbox { done: true"))
                {
                    r#"Run(RunId("backoff"))"#
                } else {
                    r#"Run(RunId("rotation-jitter"))"#
                },
            ),
            "run-review-ship" => route(r#"PullRequest(RunId("retry-after"))"#),
            _ => self.plugin_action(id, commands),
        }
    }
}

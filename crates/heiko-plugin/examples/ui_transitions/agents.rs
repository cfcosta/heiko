//! The same captions appear in other plugins. Bind these expectations to
//! the two agent pages and check numeric units at the UI boundary.
use serde_json::json;

use super::{Transition, actions::Outcome, label};

const PLUGIN: &str = "heiko-agents";
const FORM: &str =
    r#"Plugin { plugin: "heiko-agents", page: "new-agent", params: {} }"#;
const OVERVIEW: &str =
    r#"Plugin { plugin: "heiko-agents", page: "agents", params: {} }"#;

impl Transition<'_> {
    pub(super) fn agent_action(&self, id: &str, commands: &[&str]) -> Outcome {
        let caption = label(self.before, id).ok_or("missing agent control")?;
        if self.screen == "agents" {
            return match caption {
                "New agent" => self.local_route(commands, FORM),
                "Open" => self
                    .local_route(commands, r#"Run(RunId("agent-pr-triage"))"#),
                _ => Ok(None),
            };
        }
        if self.screen != "agent-new" {
            return Ok(None);
        }
        let (key, value) = match caption {
            "Cancel" => return self.local_route(commands, OVERVIEW),
            "Start it" => {
                let error = "A name is lower-case letters, digits and dashes, starting with a letter.";
                if !self
                    .after
                    .as_array()
                    .is_some_and(|els| els.iter().any(|el| el["text"] == error))
                {
                    return Err(
                        "missing validation for the empty agent name".into()
                    );
                }
                return if commands.is_empty() && self.from == self.to {
                    Ok(Some("selection"))
                } else {
                    Err("invalid agent form submitted an action".into())
                };
            }
            "gpt-6.2-sol" | "gpt-6.1-mini" | "gpt-5.4" | "gpt-5.4-mini" => {
                ("model", json!(caption))
            }
            "250k" => ("cap", json!(250_000)),
            "500k" => ("cap", json!(500_000)),
            "1M" => ("cap", json!(1_000_000)),
            "2M" => ("cap", json!(2_000_000)),
            "5M" => ("cap", json!(5_000_000)),
            "10 s" => ("window", json!(10)),
            "30 s" => ("window", json!(30)),
            "1 min" => ("window", json!(60)),
            "5 min" => ("window", json!(300)),
            _ => return Ok(None),
        };
        self.ui_change(commands, PLUGIN, &format!("new-agent.{key}"), value)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reject_minutes_sent_as_seconds_and_wrong_setting() {
        let page = json!(FORM);
        let rows = json!([{"id":"choice","text":"5 min"}]);
        for (key, value, valid) in [
            ("window", 300, true),
            ("window", 5, false),
            ("cap", 300, false),
        ] {
            let events = json!([{"Ui":{"event":{
                "plugin":PLUGIN,"key":format!("new-agent.{key}"),"value":value
            }}}]);
            let edge = Transition {
                screen: "agent-new",
                mode: "desktop",
                from: &page,
                to: &page,
                before: &rows,
                after: &rows,
                events: &events,
            };
            assert_eq!(
                edge.agent_action("choice", &["Ui"]) == Ok(Some("selection")),
                valid
            );
        }
    }
}

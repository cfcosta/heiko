//! Expected outcomes for account, consent and setup controls. Scope by
//! fixture because labels such as Continue and Cancel are shared.
use serde_json::{Value, json};

use super::{
    Transition,
    actions::{Outcome, check},
    label,
};

impl Transition<'_> {
    pub(super) fn setup_action(&self, id: &str, commands: &[&str]) -> Outcome {
        let idle = self.from == self.to
            && commands.is_empty()
            && self.before == self.after;
        let empty = |input: &str| {
            check(
                idle && label(self.before, input) == Some(""),
                "command",
                "empty form to remain unchanged",
            )
        };
        match id {
            "composer-save-later" => return empty("composer-input"),
            "first-run" => return empty("setup-first-task"),
            "clone" => return empty("input-project-name"),
            "repos-skip" if self.screen == "new-project" => {
                return self.local_route(
                    commands,
                    "Inbox { done: false, item: None }",
                );
            }
            "repos-skip" if self.screen == "repos" => {
                let next = r#"Setup(Plugin { plugin: "heiko-luau-plugins", step: "heiko-memory/memories" })"#;
                return self.local_route(commands, next);
            }
            "setup-provider-heiko-chatgpt" => {
                let current = r#"Setup(Plugin { plugin: "heiko-chatgpt", step: "sign-in" })"#;
                return check(
                    idle && self.from == current,
                    "selection",
                    "current ChatGPT setup step without another login",
                );
            }
            "phone-unsent" if self.screen == "outbox" => {
                return check(
                    idle && self.from == "Pair(Unreachable)"
                        && label(self.after, "outbox-send-now").is_some(),
                    "route",
                    "unsent messages to stay on the open outbox",
                );
            }
            _ => {}
        }
        if !id.starts_with("heiko-") {
            return Ok(None);
        }
        let caption = label(self.before, id).unwrap_or_default();
        let github = |action: &str, args: Value| {
            let body = json!({
                "act": "app_action", "plugin": "heiko-github",
                "action": action, "args": args,
            });
            self.plugin_command(commands, "heiko-luau-plugins", body)
        };
        match (self.screen, caption) {
            ("github", "On GitHub") => self.ui_change(
                commands,
                "heiko-luau-plugins",
                "heiko-github/on-github.open",
                json!(false),
            ),
            ("github", "Use a personal access token")
            | ("token", "Back to the device code") => {
                github("token_form", json!({"open": self.screen == "github"}))
            }
            ("github-signed-in", "Continue") => {
                self.local_route(commands, "Setup(Repos)")
            }
            ("model-signed-in", "Continue") => {
                let next = r#"Setup(Plugin { plugin: "heiko-luau-plugins", step: "heiko-github/sign-in" })"#;
                self.local_route(commands, next)
            }
            ("models", "Sign out") => github("sign_out", json!({})),
            ("models", "Sign in with OpenRouter") => self.plugin_command(
                commands,
                "heiko-openrouter",
                json!({"do": "sign_in"}),
            ),
            ("plan-signing-in", "Cancel") => self.plugin_command(
                commands,
                "heiko-chatgpt",
                json!({"do": "cancel"}),
            ),
            ("models", "Continue with ChatGPT")
            | ("model", "Continue with ChatGPT →")
            | ("not-eligible", "Use another ChatGPT account")
            | (
                "plan-declined",
                "Use another account" | "Enable ChatGPT plan use",
            ) => {
                let consent = caption == "Enable ChatGPT plan use";
                let body = json!({"do": "sign_in", "account": null, "consent": consent});
                self.plugin_command(commands, "heiko-chatgpt", body)
            }
            _ => Ok(None),
        }
    }
}

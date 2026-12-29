//! Agent-facing app operations. Only the owner can act on live data.

use heiko_ui_plugin::agents::{Actor, apps::Command};
use serde_json::{Value, json};

use super::Agents;

impl Agents {
    pub(crate) async fn app_command(
        &self,
        actor: Actor,
        request: Command,
    ) -> anyhow::Result<Value> {
        let registry = self.registry();
        let owner = actor.id;
        let response = match request {
            Command::List {} => {
                let apps = registry.apps(owner).await?;
                return Ok(Value::Array(
                    apps.into_iter()
                        .map(|app| {
                            json!({
                                "target": app.target,
                                "title": app.view.title(),
                                "can_revert": app.can_revert,
                            })
                        })
                        .collect(),
                ));
            }
            Command::Read { app } => {
                return registry.read_app(owner, &app).await;
            }
            Command::Checkout { request } => {
                let share = self.assignment(owner, &request).await?;
                return registry.checkout(&share).await;
            }
            Command::Propose {
                request,
                files,
                summary,
            } => {
                let share = self.assignment(owner, &request).await?;
                let proposal = registry.propose(&share, files, summary).await?;
                self.return_proposal(actor, request, proposal).await?;
                return Ok(json!({"submitted":true}));
            }
            Command::Review { key } => {
                let (share, proposal) = self.proposal(owner, &key).await?;
                return registry.review(owner, &share, &proposal).await;
            }
            Command::Test(request) => {
                return registry.preview_app(owner, request).await;
            }
            Command::Publish(publish) => {
                registry.publish_app(owner, publish).await?
            }
            Command::Press(submit) => {
                registry.submit_app(owner, submit).await?
            }
            Command::Revert(target) => {
                registry.revert_app(owner, target).await?
            }
        };
        Ok(json!(response))
    }
}

//! Agent-facing app operations. Only the owner can act on live data.

use heiko_ui_plugin::agents::{
    Actor,
    AgentId,
    apps::{App, Command, Step},
    work::Answer,
};
use serde_json::{Value, json};

use super::Agents;

/// The first tick after startup or local midnight checks every owner.
/// Keep only failed owners for the next attempt, never a copy of their apps.
pub(super) struct Calendar {
    day: i64,
    retry: Option<(i64, Vec<AgentId>)>,
}

impl Agents {
    pub(super) fn refresh_apps(
        &self,
        now: i64,
        owners: impl Iterator<Item = AgentId>,
        ticks: &mut tokio::task::JoinSet<()>,
    ) {
        let day = crate::clock::midnight(self.0.clock.as_ref(), now);
        let mut calendar = self.0.calendar.lock().expect("not poisoned");
        let (due, first) = match calendar.as_mut() {
            Some(today) if today.day == day => {
                let Some((_, failed)) =
                    today.retry.take_if(|(at, _)| now >= *at)
                else {
                    return;
                };
                (failed, false)
            }
            _ => {
                *calendar = Some(Calendar { day, retry: None });
                (owners.collect(), true)
            }
        };
        let agents = self.worker();
        ticks.spawn(async move {
            let mut failed = Vec::new();
            for owner in due {
                if let Err(error) = agents.registry().refresh_daily(owner).await
                {
                    if first {
                        eprintln!(
                            "{}: {owner}: cannot refresh apps: {error:#}",
                            crate::NAME
                        );
                    }
                    failed.push(owner);
                }
            }
            let mut calendar = agents.0.calendar.lock().expect("not poisoned");
            if !failed.is_empty()
                && let Some(today) =
                    calendar.as_mut().filter(|today| today.day == day)
            {
                today.retry =
                    Some((agents.0.clock.now().saturating_add(60), failed));
            }
        });
    }

    pub(crate) async fn app_command(
        &self,
        actor: Actor,
        step: Option<Step>,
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
                self.send_answer(actor, request, Answer::Proposal(proposal))
                    .await?;
                return Ok(json!({"submitted":true}));
            }
            Command::Review { key } => {
                let (share, proposal) = self.proposal(owner, &key).await?;
                return registry.review(owner, &share, &proposal).await;
            }
            Command::Test(request) => {
                let ctx = self.full_app_context().await;
                return registry
                    .preview_app_with_ctx(owner, request, ctx)
                    .await;
            }
            Command::Publish(publish) => {
                let ctx = self.full_app_context().await;
                let app =
                    registry.publish_app_with_ctx(owner, publish, ctx).await?;
                self.0.live_views.invalidate(owner, &app.target.app);
                app
            }
            Command::Press(submit) => {
                let (app, changed) =
                    self.submit_app(owner, submit, step).await?;
                let mut result = published(app);
                result["changed"] = json!(changed);
                return Ok(result);
            }
            Command::Revert(target) => {
                let app_id = target.app.clone();
                let ctx = self.full_app_context().await;
                let app =
                    registry.revert_app_with_ctx(owner, target, ctx).await?;
                self.0.live_views.invalidate(owner, &app_id);
                app
            }
        };
        Ok(published(response))
    }
}

/// The app as its owner reads it. The presses it remembers are for the
/// person's window.
fn published(mut app: App) -> Value {
    app.changes.clear();
    json!(app)
}

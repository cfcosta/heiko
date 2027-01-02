//! What agents and the person do with apps. Any agent can change any app
//! and act on its records (ADR 0096).

use std::collections::BTreeMap;

use heiko_ui_plugin::agents::{
    Actor,
    apps::{App, AppId, Command, Editor, Step},
};
use serde_json::{Value, json};

use super::Agents;
use crate::{AppAction, registry::apps::published};

/// The first tick after startup or local midnight checks every app. Keep
/// only the ones that failed for the next attempt, never a copy of them.
pub(super) struct Calendar {
    day: i64,
    retry: Option<(i64, Vec<AppId>)>,
}

impl Agents {
    pub(super) fn refresh_apps(
        &self,
        now: i64,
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
                (Some(failed), false)
            }
            _ => {
                *calendar = Some(Calendar { day, retry: None });
                (None, true)
            }
        };
        let agents = self.worker();
        ticks.spawn(async move {
            let registry = agents.registry();
            let mut failed = Vec::new();
            let due = match due {
                Some(failed) => failed,
                None => registry.app_ids().await.unwrap_or_else(|error| {
                    eprintln!(
                        "{}: cannot list the apps: {error:#}",
                        crate::NAME
                    );
                    Vec::new()
                }),
            };
            for app in due {
                if let Err(error) = registry.refresh_daily(app.clone()).await {
                    if first {
                        eprintln!(
                            "{}: cannot refresh the app {app}: {error:#}",
                            crate::NAME
                        );
                    }
                    failed.push(app);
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
        let by = |step| Editor::Agent {
            agent: actor.id,
            step,
        };
        let response = match request {
            Command::List {} => {
                let team: BTreeMap<_, _> = self.roster().collect(|agent, _| {
                    (agent.id, agent.name.as_str().to_owned())
                });
                let name = |id| {
                    team.get(&id)
                        .cloned()
                        .unwrap_or_else(|| "a removed agent".to_owned())
                };
                let listed = registry.apps().await?.into_iter().map(|app| {
                    json!({
                        "target": app.target,
                        "title": app.view.title(),
                        "can_revert": app.can_revert,
                        "made_by": name(app.made_by),
                        "changed_by": match app.edited.by.agent() {
                            Some(agent) => name(agent),
                            None => "the person".to_owned(),
                        },
                        "changed_at": self.local_time(app.edited.at),
                    })
                });
                return Ok(listed.collect());
            }
            Command::Read { app } => {
                return registry.read_app(&app).await;
            }
            Command::Test(request) => {
                let ctx = self.full_app_context().await;
                return registry
                    .preview_app_with_ctx(by(step), request, ctx)
                    .await;
            }
            Command::Publish(publish) => {
                let ctx = self.full_app_context().await;
                let app = registry
                    .publish_app_with_ctx(by(step), publish, ctx)
                    .await?;
                self.0.live_views.invalidate(&app.target.app);
                app
            }
            Command::Press(submit) => {
                let (app, changed) = self.submit_app(by(step), submit).await?;
                let mut result = published(&app);
                result["changed"] = json!(changed);
                return Ok(result);
            }
            Command::Revert(target) => self.undo_app(by(step), target).await?,
        };
        Ok(published(&response))
    }

    async fn undo_app(
        &self,
        by: Editor,
        target: heiko_ui_plugin::agents::apps::Target,
    ) -> anyhow::Result<App> {
        let ctx = self.full_app_context().await;
        let app = self.registry().revert_app_with_ctx(by, target, ctx).await?;
        self.0.live_views.invalidate(&app.target.app);
        Ok(app)
    }

    /// What the person does in an app.
    pub(super) async fn app_action(
        &self,
        action: AppAction,
    ) -> anyhow::Result<Option<Value>> {
        match action {
            AppAction::Submit(submit) => {
                self.submit_app(Editor::Person, submit).await?;
                Ok(None)
            }
            AppAction::Export(export) => {
                let sheet = self.export_app(export).await?;
                Ok(Some(serde_json::to_value(sheet)?))
            }
            AppAction::Undo(target) => {
                self.undo_app(Editor::Person, target).await?;
                self.0.env.refresh();
                Ok(None)
            }
        }
    }
}

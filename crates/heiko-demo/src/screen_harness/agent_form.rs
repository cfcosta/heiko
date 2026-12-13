use std::{collections::BTreeMap, time::Instant};

use heiko_luau_plugins_host::registry::agent_effects::creation_pin;
use heiko_ui_client::{
    PackageId,
    agent_form::BUNDLED_PACKAGE,
    operation::{
        OperationId,
        create::{
            Outcome,
            Receipt,
            confirmation::{Context, Gate, Summary},
        },
    },
};
use heiko_ui_plugin::{PluginValue, client_services::Origin};
use heiko_ui_rune::{
    RuneScreenRunner,
    ShellAction,
    ShellRoute,
    shell::{
        AgentFormConnection,
        AgentFormSubmission,
        EffectDecision,
        EffectWindow,
    },
};
use heiko_ui_state::{
    catalog::{Project, Repo},
    route::Route,
    update::HostUpdate,
};
use serde_json::{Value, json};

use super::{RuneSession, ScreenProfile, ScreenRoot, client_graph};

#[derive(Default)]
pub(super) struct Fixture {
    active: String,
    windows: BTreeMap<String, RuneScreenRunner>,
    attempts: BTreeMap<OperationId, Attempt>,
    gate: Gate,
}

struct Attempt {
    context: Context,
    submission: AgentFormSubmission,
    approved: bool,
}

impl RuneSession {
    pub(super) fn handle_agent_form(
        &mut self,
        args: &Value,
    ) -> Result<Value, String> {
        let choice = required(args, "action")?;
        let mut response = Value::Null;
        match choice {
            "window" => {
                let window = required(args, "window")?;
                if self.agent_form.active != window {
                    let next = if let Some(runner) =
                        self.agent_form.windows.remove(window)
                    {
                        runner
                    } else {
                        let profile = ScreenProfile {
                            platform: self.profile.platform,
                            root: ScreenRoot::Packaged(
                                client_graph::packaged()?
                            ),
                        };
                        Self::from_catalog(
                            self.host.clone(),
                            self.initial.clone(),
                            profile,
                        )?
                        .runner
                    };
                    let previous = std::mem::replace(&mut self.runner, next);
                    let old = std::mem::replace(
                        &mut self.agent_form.active,
                        window.to_owned(),
                    );
                    self.agent_form.windows.insert(old, previous);
                }
            }
            "open" => {
                self.runner.state_mut().navigate_workspace(Route::Plugin {
                    plugin: "heiko-agents".into(),
                    page: "new-agent".into(),
                    params: Default::default(),
                });
                self.runner
                    .state_mut()
                    .connect_agent_form(Some(connection()));
            }
            "leave" => self
                .runner
                .state_mut()
                .apply(ShellAction::Navigate(ShellRoute::Inbox)),
            "field" => {
                let label = required(args, "label")?;
                let field = self.runner.elements().into_iter().find(|element| {
                    !element.exiting && element.role == "textbox" && element.label.as_deref() == Some(label)
                }).and_then(|element| element.key)
                    .ok_or_else(|| format!("no live New Agent text field with the label {label:?}"))?;
                response = json!(field);
            }
            "disconnect" => self.runner.state_mut().connect_agent_form(None),
            "reconnect" => self
                .runner
                .state_mut()
                .connect_agent_form(Some(connection())),
            "review" => {
                let state = self.runner.state_mut();
                let mut requests = Vec::new();
                for submitted in state.take_agent_form_submissions() {
                    let request = submitted.request.request();
                    let context = Context {
                        host: submitted.origin.host.clone(),
                        principal: submitted.origin.principal.clone(),
                        owner: submitted.owner.clone(),
                        mount: submitted.mount,
                        grant_revision: Default::default(),
                    };
                    let review = self
                        .agent_form
                        .gate
                        .review(
                            context.clone(),
                            creation_pin(),
                            submitted.request.clone(),
                            Summary {
                                purpose: "Create a persistent agent",
                                target: required(
                                    &json!(request.arguments),
                                    "name",
                                )?
                                .to_owned(),
                                options: request.arguments.len(),
                            },
                            Instant::now(),
                        )
                        .map_err(|error| {
                            format!(
                                "could not review the exact request: {error:?}"
                            )
                        })?;
                    state.bind_effect_window(Some(EffectWindow {
                        window: context.owner.window,
                        host: context.host.clone(),
                        principal: context.principal.clone(),
                    }));
                    if !state.present_effect_confirmation(review) {
                        return Err(
                            "the native window refused the effect prompt"
                                .into(),
                        );
                    }
                    requests.push(json!({
                        "request": request,
                        "window": context.owner.window,
                        "owner": context.owner.package.as_str(),
                    }));
                    self.agent_form.attempts.insert(
                        request.id,
                        Attempt {
                            context,
                            submission: submitted,
                            approved: false,
                        },
                    );
                }
                response = json!(requests);
            }
            "decision" => {
                let state = self.runner.state_mut();
                let mut decided = Vec::new();
                for decision in state.take_effect_decisions() {
                    let (ticket, confirmed) = match decision {
                        EffectDecision::Confirm(ticket) => (ticket, true),
                        EffectDecision::Cancel(ticket) => (ticket, false),
                    };
                    let id = ticket.id();
                    let attempt = self
                        .agent_form
                        .attempts
                        .get_mut(&id)
                        .ok_or("unrecognized review ticket")?;
                    if confirmed {
                        self.agent_form
                            .gate
                            .approve(
                                ticket,
                                &attempt.context,
                                creation_pin(),
                                &attempt.submission.request,
                                Instant::now(),
                            )
                            .map_err(|error| {
                                format!("native confirmation denied: {error:?}")
                            })?;
                        attempt.approved = true;
                    } else {
                        self.agent_form
                            .gate
                            .decline(ticket, &attempt.context, Instant::now())
                            .map_err(|error| {
                                format!("native cancellation denied: {error:?}")
                            })?;
                        state.report_agent_form(
                            attempt.submission.mount,
                            &Receipt {
                                id,
                                outcome: Outcome::Rejected,
                            },
                        );
                    }
                    decided.push(json!({ "id": id, "confirmed": confirmed }));
                }
                response = json!(decided);
            }
            "reply" => {
                let id =
                    serde_json::from_value::<OperationId>(args["id"].clone())
                        .map_err(|error| error.to_string())?;
                let attempt = self
                    .agent_form
                    .attempts
                    .get(&id)
                    .ok_or("unknown operation")?;
                if !attempt.approved {
                    return Err("the fixture cannot deliver a reply before native confirmation".into());
                }
                let outcome =
                    if let Some(repository) = args["repository"].as_str() {
                        Outcome::Created {
                            repository: repository
                                .to_owned()
                                .try_into()
                                .map_err(|error| format!("{error:?}"))?,
                        }
                    } else {
                        Outcome::Rejected
                    };
                response = json!(self.runner.state_mut().report_agent_form(
                    attempt.submission.mount,
                    &Receipt { id, outcome },
                ));
            }
            "catalog" => {
                let state = self.runner.state_mut();
                let mut catalog = state.with_workspace(|workspace| {
                    workspace.synced.catalog.clone()
                });
                catalog.plugin_data.insert("heiko-mcp".into(), PluginValue::from_json(json!({
                    "servers": [{ "name": "files", "enabled": true }, { "name": "disabled", "enabled": false }],
                })));
                let mut agents = catalog
                    .plugin_data
                    .get("heiko-agents")
                    .and_then(|overview| overview.json()["agents"].as_array())
                    .cloned()
                    .unwrap_or_default();
                for entry in args["agents"].as_array().into_iter().flatten() {
                    let name = required(entry, "name")?;
                    let project = required(entry, "project")?;
                    let id = required(entry, "repository")?;
                    let mut repo = Repo::new(name, "").in_project(project);
                    repo.id.0 = id.to_owned();
                    repo.kind = Some("agent".into());
                    catalog.projects.push(Project::new(
                        project,
                        name,
                        [repo.id.clone()],
                    ));
                    catalog.repos.push(repo);
                    agents.push(json!({
                        "name": name,
                        "chat": required(entry, "chat")?,
                        "purpose": "Scripted agent",
                        "status": { "state": "waiting" },
                        "triggers": [], "versions": [], "used_today": 0, "cap_today": 1000000,
                        "queued": 0, "model": "gpt-6-luna", "effort": "low",
                    }));
                }
                catalog.plugin_data.insert(
                    "heiko-agents".into(),
                    PluginValue::from_json(json!({
                        "agents": agents,
                        "default_model": args["default_model"].as_str(),
                    })),
                );
                state.apply_host_update(
                    &HostUpdate::Catalog(Box::new(catalog)),
                    0,
                );
            }
            _ => {
                return Err(format!(
                    "unknown New Agent fixture action {choice:?}"
                ));
            }
        }
        self.runner.state_mut().open_created_agent_chat();
        self.settle();
        Ok(response)
    }
}

fn required<'a>(args: &'a Value, key: &str) -> Result<&'a str, String> {
    args[key]
        .as_str()
        .ok_or_else(|| format!("the New Agent fixture requires {key}"))
}

fn connection() -> AgentFormConnection {
    AgentFormConnection {
        origin: Origin {
            host: "headless-agent-host".into(),
            principal: "headless-agent-principal".into(),
            package: PackageId::new(BUNDLED_PACKAGE),
        },
        pin: creation_pin().clone(),
    }
}

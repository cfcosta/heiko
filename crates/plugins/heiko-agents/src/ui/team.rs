//! Keep the conversation close to the work. A draft belongs to the
//! selected agent, independently of which of its pages is open.

use std::collections::BTreeMap;

use heiko_agent::tool::RunId;
use heiko_ai::responses::request::ReasoningEffort;
use heiko_ui_plugin::{
    PluginValue,
    agents::{Delivery, inbox_draft_key as field},
    client_surface::{
        ActionResult,
        ClientActionHost,
        ClientSurface,
        ClientSurfaceExt,
        ClientSurfaceHost,
        ClientSurfaceOutput,
        SurfaceRoute,
        canonical_digest as digest,
        display_capped as display,
        submission::{Reply, Submission},
    },
};
use serde_json::{Value, json};

use crate::{
    Agent,
    AgentAction,
    AgentId,
    ChatMessage,
    NAME,
    Overview,
    Setting,
    apps::write_about,
};

const TEAM: &str = "agent_team";
type Drafts = BTreeMap<AgentId, Submission>;

const APP: &str =
    "Build me an app for tracking projects, deadlines and next steps.";
const ROUTINE: &str =
    "Every Monday at 9 am, ask me for my priorities and help me plan the week.";

fn can_suggest(host: &dyn ClientSurfaceHost, agent: AgentId) -> bool {
    matches!(
        host.plugin_input_draft(&field(agent)),
        None | Some("" | APP | ROUTINE)
    )
}

fn suggest(agent: AgentId, host: &mut dyn ClientActionHost, text: &str) {
    if can_suggest(host, agent) {
        host.set_plugin_input(field(agent), text.into(), false);
    }
}

fn selected<'a>(
    host: &dyn ClientSurfaceHost,
    catalog: &'a PluginValue,
) -> Option<&'a Agent> {
    if host.plugin_scope_denied(NAME) {
        return None;
    }
    let owner = host.active_owner();
    match host.route() {
        SurfaceRoute::Home | SurfaceRoute::Issues => (),
        SurfaceRoute::Plugin { plugin, page, .. }
            if plugin == NAME && page == super::apps::PAGE => {}
        _ => return None,
    }
    catalog.get::<Overview>().owner(owner)
}

pub(super) struct TeamSurface;

/// Whether the agent has given work to another, or has work from one.
fn shares_work(overview: &Overview, agent: AgentId) -> bool {
    overview.handoffs.iter().any(|order| {
        order.sender == agent
            || order.recipient == agent
                && matches!(order.delivery, Delivery::Assigned { .. })
    })
}

fn capture_status(view: &mut Value, agent: &Agent) {
    match &agent.status {
        crate::Status::Waiting => {}
        crate::Status::Working => {
            view["status"] = json!("working");
            view["status_label"] = json!("Working");
        }
        crate::Status::Paused => {
            view["status"] = json!("paused");
            view["status_label"] = json!("Paused");
        }
        crate::Status::AtCap => {
            view["status"] = json!("at_cap");
            view["status_label"] = json!("At daily limit");
        }
        crate::Status::Broken { error: err, .. } => {
            view["status"] = json!("broken");
            view["status_label"] = json!("Broken");
            if !err.trim().is_empty() {
                view["broken_error"] = json!(display(err.trim(), 200));
            }
        }
    }
}

impl ClientSurface for TeamSurface {
    fn key(&self) -> &'static str {
        TEAM
    }

    fn capture(
        &self,
        host: &dyn ClientSurfaceHost,
    ) -> Option<ClientSurfaceOutput> {
        let catalog = host.catalog_plugin_data(NAME)?;
        let agent = selected(host, &catalog)?;
        let recent = agent
            .chat
            .as_deref()
            .and_then(|id| host.recent_chat(&RunId(id.into())));
        let drafts: Drafts = host.local_ui(NAME, TEAM);
        let mut view = json!({
            "name": agent.name, "purpose":agent.purpose, "token":digest(agent.id),
        });
        view["can_suggest"] = json!(can_suggest(host, agent.id));
        capture_status(&mut view, agent);
        if matches!(host.route(), SurfaceRoute::Home)
            && agent.chat.is_none()
            && !shares_work(catalog.get::<Overview>(), agent.id)
            && agent.queued == 0
            && !agent.needs_you()
            && matches!(agent.status, crate::Status::Waiting)
        {
            view["first_request"] = json!(true);
        }
        let about = super::apps::pointed(host, agent.id);
        if !about.is_empty() {
            view["about"] =
                about.iter().map(|record| json!(record.name())).collect();
        }
        if let Some(recent) = recent {
            view["recent"] = json!(recent);
        }
        if let Some(save) = drafts.get(&agent.id) {
            if save.pending() {
                view["pending"] = json!(true);
            } else if let Some(error) = save.error() {
                view["error"] = json!(error);
            }
        }
        view["revision"] = json!(digest(&view));
        Some(ClientSurfaceOutput::view_only(view))
    }

    fn dispatch(
        &self,
        kind: &str,
        payload: &Value,
        host: &mut dyn ClientActionHost,
    ) -> bool {
        if kind == "agent_drop_about" {
            if let Some(agent) = verified_agent(host, payload)
                && let Some(at) = payload["at"]
                    .as_u64()
                    .and_then(|at| usize::try_from(at).ok())
            {
                let mut about = super::apps::pointed(host, agent);
                if at < about.len() {
                    about.remove(at);
                    super::apps::set_pointed(host, agent, &about);
                }
            }
            return true;
        }
        if kind == "agent_set_model" {
            if let Some(agent) = verified_agent(host, payload)
                && let Some(model) =
                    payload["model"].as_str().filter(|m| !m.is_empty())
            {
                host.emit_plugin_act(
                    NAME,
                    json!(
                        AgentAction::Configure(Setting::Model(
                            model.to_owned()
                        ))
                        .for_agent(agent)
                    ),
                );
            }
            return true;
        }
        if kind == "agent_set_effort" {
            if let Some(agent) = verified_agent(host, payload)
                && let Ok(effort) = serde_json::from_value::<ReasoningEffort>(
                    payload["effort"].clone(),
                )
            {
                host.emit_plugin_act(
                    NAME,
                    json!(
                        AgentAction::Configure(Setting::Effort(effort))
                            .for_agent(agent)
                    ),
                );
            }
            return true;
        }
        let action: fn(AgentId, &mut dyn ClientActionHost) = match kind {
            "agent_suggest_app" => |agent, host| suggest(agent, host, APP),
            "agent_suggest_routine" => {
                |agent, host| suggest(agent, host, ROUTINE)
            }
            "agent_workspace_settings" => |agent, host| {
                let link = heiko_ui_plugin::agents::settings_link(agent);
                host.navigate_plugin(NAME, &link.page, link.params);
            },
            "agent_message" => send_message,
            _ => return false,
        };
        let Some(agent) = verified_agent(host, payload) else {
            return true;
        };
        action(agent, host);
        true
    }

    fn on_plugin_action_finished(
        &self,
        event: &ActionResult<'_>,
        host: &mut dyn ClientActionHost,
    ) {
        if event.plugin != NAME {
            return;
        }
        let mut drafts: Drafts = host.local_ui(NAME, TEAM);
        for (&agent, phase) in &mut drafts {
            let key = field(agent);
            let current = || {
                (
                    host.plugin_input_text(&key),
                    super::apps::pointed(host, agent),
                )
            };
            match phase.finish(event, current) {
                Reply::Unrelated => continue,
                Reply::Keep => (),
                Reply::Clear(_) => {
                    host.remove_plugin_input(&key);
                    super::apps::set_pointed(host, agent, &[]);
                    drafts.remove(&agent);
                }
            }
            host.save_local_ui(NAME, TEAM, &drafts);
            break;
        }
    }
}

fn verified_agent(
    host: &dyn ClientActionHost,
    payload: &Value,
) -> Option<AgentId> {
    host.catalog_plugin_data(NAME)
        .and_then(|catalog| selected(host, &catalog).map(|a| a.id))
        .filter(|&agent| payload["token"] == digest(agent))
}

fn send_message(agent: AgentId, host: &mut dyn ClientActionHost) {
    let mut drafts: Drafts = host.local_ui(NAME, TEAM);
    let raw = host.plugin_input_text(&field(agent));
    let about = super::apps::pointed(host, agent);
    // The person's own words are required. Records alone ask for nothing.
    let act = ChatMessage::try_from(raw.as_str())
        .and_then(|_| ChatMessage::try_from(write_about(raw.trim(), &about)))
        .map(|text| AgentAction::Say(text).for_agent(agent))
        .map_err(String::from);
    let request =
        drafts
            .entry(agent)
            .or_default()
            .begin(NAME, act, (&raw, &about));
    host.save_local_ui(NAME, TEAM, &drafts);
    if let Some((id, act)) = request {
        host.emit_plugin_act_with_request(NAME, json!(act), Some(id));
    }
}

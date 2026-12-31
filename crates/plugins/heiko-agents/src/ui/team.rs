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
    apps::{App, Page, Proposed, Step, write_about},
};

const TEAM: &str = "agent_team";
const HANDOFFS: &str = "agent_handoffs";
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
        SurfaceRoute::Plugin {
            plugin,
            page,
            params,
        } if plugin == NAME
            && page == super::apps::PAGE
            && params.get("owner")? == &owner.to_string() => {}
        _ => return None,
    }
    catalog.get::<Overview>().owner(owner)
}

/// While a change to an app shows, so does the session that proposed it.
fn proposal_on_show<'a>(
    host: &dyn ClientSurfaceHost,
    agent: &'a Agent,
) -> Option<(&'a Proposed, &'a Step)> {
    let change = super::apps::change_on_show(host, agent)?;
    let step = change.step.as_ref()?;
    host.open_run_owner(&step.run)?;
    Some((change, step))
}

pub(super) struct TeamSurface;

// Never carry a page number across publications. A tab might have
// moved, or another app might use the same name.
fn tab_token(owner: AgentId, app: &App, page: &Page) -> String {
    digest((owner, app.installation, &app.target, &page.title))
}

fn app_links(agent: &Agent) -> Vec<Value> {
    agent
        .apps
        .iter()
        .map(|app| {
            let tabs = app
                .view
                .pages()
                .iter()
                .map(|page| {
                    json!({
                        "title": page.title,
                        "token": tab_token(agent.id, app, page),
                    })
                })
                .collect::<Vec<_>>();
            json!({"title": app.view.title(), "tabs": tabs})
        })
        .collect()
}

fn open_tab(host: &mut dyn ClientActionHost, token: &str) {
    let Some(catalog) = host.catalog_plugin_data(NAME) else {
        return;
    };
    let Some(agent) = selected(host, &catalog) else {
        return;
    };
    for app in &agent.apps {
        if let Some(page) = app
            .view
            .pages()
            .iter()
            .find(|page| tab_token(agent.id, app, page) == token)
        {
            super::apps::open_tab(host, agent, app, page);
            return;
        }
    }
}

/// A pending request belongs to the sender until the recipient's
/// tracker acknowledges it. Resolve names by identity even after a rename.
fn handoffs(overview: &Overview, agent: AgentId) -> Vec<Value> {
    overview
        .handoffs
        .iter()
        .filter_map(|order| {
            let incoming = order.recipient == agent;
            let peer = if incoming
                && matches!(order.delivery, Delivery::Assigned { .. })
            {
                order.sender
            } else if order.sender == agent {
                order.recipient
            } else {
                return None;
            };
            let name = overview
                .owner(peer.scope())
                .map_or("Former teammate", |a| a.name.as_str());
            Some(json!({
                "incoming": incoming, "peer": name, "title":order.title,
                "delivery":order.delivery,
            }))
        })
        .collect()
}

fn routines(agent: &Agent) -> Vec<Value> {
    const LIMIT: usize = 6;
    let mut rows: Vec<Value> = agent
        .triggers
        .iter()
        .take(LIMIT)
        .map(|trigger| {
            json!({
                "kind": trigger.kind_label(),
                "label": display(&trigger.label(&agent.name), 120),
                "error": trigger.error().is_some(),
            })
        })
        .collect();
    for item in agent
        .scheduled
        .iter()
        .take(LIMIT.saturating_sub(rows.len()))
    {
        rows.push(json!({
            "kind": item.timer.when.label(),
            "label": display(item.name.as_str(), 120),
            "error": false,
        }));
    }
    rows
}

fn capture_home_fields(
    view: &mut Value,
    host: &dyn ClientSurfaceHost,
    agent: &Agent,
) {
    if !agent.apps.is_empty() {
        view["apps"] = Value::Array(app_links(agent));
    }
    view["can_suggest"] = json!(can_suggest(host, agent.id));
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
    let items = routines(agent);
    if !items.is_empty() {
        view["routines"] = Value::Array(items);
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
        let orders = handoffs(catalog.get::<Overview>(), agent.id);
        if matches!(host.route(), SurfaceRoute::Home) {
            capture_home_fields(&mut view, host, agent);
        }
        if matches!(host.route(), SurfaceRoute::Home)
            && agent.chat.is_none()
            && agent.apps.is_empty()
            && orders.is_empty()
            && agent.queued == 0
            && !agent.needs_you()
            && matches!(agent.status, crate::Status::Waiting)
        {
            view["first_request"] = json!(true);
        }
        if !orders.is_empty() {
            view["handoffs"] = Value::Array(orders);
            if host.local_ui::<Option<AgentId>>(NAME, HANDOFFS)
                == Some(agent.id)
            {
                view["show_handoffs"] = json!(true);
            }
        }
        if let Some((change, step)) = proposal_on_show(host, agent) {
            let author = catalog.get::<Overview>().owner(change.from.scope());
            view["proposer"] = json!({
                "run": step.run,
                "name": author.map_or("Former teammate", |a| a.name.as_str()),
            });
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
        if kind == "agent_open_tab" {
            if let Some(token) = payload["token"].as_str() {
                open_tab(host, token);
            }
            return true;
        }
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
            "agent_workspace_wakes" => |agent, host| {
                let link =
                    heiko_ui_plugin::agents::management::AgentSection::Wakes
                        .link(agent);
                host.navigate_plugin(NAME, &link.page, link.params);
            },
            "agent_show_handoffs" => {
                |agent, host| host.save_local_ui(NAME, HANDOFFS, &agent)
            }
            "agent_hide_handoffs" => {
                |_, host| host.local_ui_remove(NAME, HANDOFFS)
            }
            "agent_open_chat" => |agent, host| {
                host.emit_plugin_act(
                    NAME,
                    json!(AgentAction::Chat.for_agent(agent)),
                )
            },
            "agent_open_proposer" => |_, host| {
                let run = host.catalog_plugin_data(NAME).and_then(|catalog| {
                    let agent = selected(host, &catalog)?;
                    let (_, step) = proposal_on_show(host, agent)?;
                    Some(step.run.clone())
                });
                if let Some(run) = run {
                    host.navigate_run(run);
                }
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

//! The roster and an open conversation share the same allowance and status.
use heiko_agent::tool::RunId;
use heiko_ui_plugin::client_surface::{
    ClientSurfaceHost,
    display_capped as display,
};
use serde::Serialize;

use crate::{
    Agent,
    AgentId,
    Allowance,
    DeliveryControl,
    Overview,
    Status as AgentStatus,
};

#[derive(Serialize)]
struct AgentWakeChip {
    kind: &'static str,
    label: String,
    error: bool,
}

#[derive(Serialize)]
struct AllowanceMeter {
    #[serde(skip_serializing_if = "Option::is_none")]
    extend: Option<Allowance>,
    percent: String,
    lit: u32,
    total: u32,
}

#[derive(Serialize)]
struct AgentOverviewRow {
    id: AgentId,
    name: String,
    purpose: String,
    status: &'static str,
    #[serde(skip_serializing_if = "Option::is_none")]
    caption: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    sandbox_warning: Option<String>,
    wakes: Vec<AgentWakeChip>,
    #[serde(skip_serializing_if = "Option::is_none")]
    last_line: Option<String>,
    allowance: AllowanceMeter,
    has_chat: bool,
}

#[derive(Serialize)]
pub(super) struct AgentsOverviewState {
    waits: usize,
    rows: Vec<AgentOverviewRow>,
}

#[derive(Serialize)]
pub(super) struct AgentPanelState {
    agent_name: String,
    agent: AgentId,
    status: &'static str,
    status_label: &'static str,
    model: String,
    effort: String,
    queued: usize,
    waits: usize,
    allowance: AllowanceMeter,
    delivery: DeliveryControl,
    #[serde(skip_serializing_if = "Option::is_none")]
    sandbox_warning: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    broken_error: Option<String>,
}

const ALLOWANCE_BARS: u32 = 12;

fn status_str(status: &AgentStatus) -> &'static str {
    match status {
        AgentStatus::Working => "working",
        AgentStatus::Waiting => "waiting",
        AgentStatus::Paused => "paused",
        AgentStatus::AtCap => "at_cap",
        AgentStatus::Broken { .. } => "broken",
    }
}

fn allowance_meter(agent: &Agent) -> AllowanceMeter {
    let share = agent.used_share();
    let lit = (share * ALLOWANCE_BARS as f32).round() as u32;
    AllowanceMeter {
        percent: format!("{:.0}%", share * 100.0),
        lit: if share > 0.0 { lit.max(1) } else { 0 },
        total: ALLOWANCE_BARS,
        extend: agent.extension(),
    }
}

fn events_label(count: usize) -> String {
    if count == 0 {
        "no events".to_owned()
    } else {
        heiko_ui_data::format::counted(count, "event")
    }
}

pub(super) fn chat(
    host: &dyn ClientSurfaceHost,
    agent: &Agent,
) -> Option<RunId> {
    let id = RunId(agent.chat.as_deref()?.into());
    (host.open_run_owner(&id)? == agent.id.scope()).then_some(id)
}

pub(super) fn overview(
    host: &dyn ClientSurfaceHost,
    data: &Overview,
) -> AgentsOverviewState {
    let agents = &data.agents;
    let mut rows = Vec::with_capacity(agents.len());
    let mut waits = 0usize;

    for agent in agents {
        let has_chat = chat(host, agent).is_some();
        waits = waits.saturating_add(agent.waits_on_you());

        let next_wake = agent.next();
        let caption = match (&agent.status, next_wake) {
            (AgentStatus::Working, _) => Some(events_label(agent.queued)),
            (AgentStatus::Paused | AgentStatus::AtCap, _) => {
                Some(format!("{} waiting", events_label(agent.queued)))
            }
            (AgentStatus::Waiting, Some(_)) => Some("scheduled".to_owned()),
            _ => None,
        };
        let wakes = agent
            .triggers
            .iter()
            .take(8)
            .map(|t| AgentWakeChip {
                kind: t.kind_label(),
                label: display(&t.label(&agent.name), 120),
                error: t.error().is_some(),
            })
            .collect();
        let last_line = agent.last.as_ref().map(|l| display(&l.line, 160));

        rows.push(AgentOverviewRow {
            id: agent.id,
            name: display(&agent.name, 80),
            purpose: display(&agent.purpose, 240),
            status: status_str(&agent.status),
            caption,
            sandbox_warning: agent.sandbox.as_deref().map(|w| display(w, 200)),
            wakes,
            last_line,
            allowance: allowance_meter(agent),
            has_chat,
        });
    }

    AgentsOverviewState { waits, rows }
}

fn sanitize_panel_diagnostic(raw: &str) -> Option<String> {
    let first_line = raw.lines().map(str::trim).find(|l| !l.is_empty())?;
    let cleaned: String =
        first_line.chars().filter(|ch| !ch.is_control()).collect();
    let trimmed = cleaned.trim();
    (!trimmed.is_empty()).then(|| display(trimmed, 240))
}

pub(super) fn panel(agent: &Agent) -> AgentPanelState {
    let waits = agent.waits_on_you();
    let sandbox_warning =
        agent.sandbox.as_deref().and_then(sanitize_panel_diagnostic);
    let broken_error = match &agent.status {
        AgentStatus::Broken { error, .. } => sanitize_panel_diagnostic(error),
        _ => None,
    };
    let model =
        display(agent.settings.model.as_deref().unwrap_or("Default"), 80);
    let effort = agent.settings.effort.as_str().to_owned();

    AgentPanelState {
        agent: agent.id,
        agent_name: agent.name.clone(),
        status: status_str(&agent.status),
        status_label: agent.status.label(),
        model,
        effort,
        queued: agent.queued,
        waits,
        allowance: allowance_meter(agent),
        delivery: agent.status.delivery_control(),
        sandbox_warning,
        broken_error,
    }
}

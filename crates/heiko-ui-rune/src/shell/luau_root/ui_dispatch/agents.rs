//! Direct-bridge dispatch handler for the remaining shell-side `heiko-agents`
//! screens (`agents_overview`, `agents_notices`, `agent_panel`, `agent_wakes`).
//!
//! Validates every incoming payload cleanly against live [`RuneShellState`]
//! without `BoundSlice` tickets or `admits()`.

use std::collections::BTreeMap;

use heiko_agent::tool::RunId;
use heiko_ui_client::bridge::state::agents::{
    AgentPlacement,
    AgentSection,
    Cancellation,
    NoticeTarget,
};
use heiko_ui_plugin::{
    agents::{Agent, AgentId, NAME as AGENTS_PLUGIN, NoticeKind, ScheduleId},
    client_surface::{OperationId, PluginActionFinished},
};
use serde_json::json;

use super::DispatchCx;
use crate::{
    RuneShellState,
    shell::luau_root::{plugin_helpers as ph, ui_state::agents as st},
    state::submission::{Save, Status},
};

const AGENTS_NEW_PAGE: &str = "new-agent";
/// Applies an Agents domain command against live shell state.
pub(super) fn apply(
    cx: &mut DispatchCx<'_>,
    command: heiko_ui_client::bridge::AgentsCommand,
) {
    let state = &mut *cx.state;
    use heiko_ui_client::bridge::AgentsCommand as C;
    match command {
        // 1. agents_overview
        C::AgentsOverviewOpenChat { id } => {
            if let Some(chat) = state.with_workspace(|ws| {
                let agent = overview_agent(ws, id)?;
                Some(st::live_chat_run(ws, id.scope(), agent.chat.as_deref()))
            }) {
                if let Some(chat) = chat {
                    let run_id = RunId(chat.into());
                    state.update_workspace(|ws| ((), ws.open_active(&run_id)));
                } else {
                    ph::emit_plugin_act(
                        state,
                        AGENTS_PLUGIN,
                        json!({"act":"chat","agent":id}),
                    );
                }
            }
        }
        C::AgentsOverviewOpenSettings { id } => {
            if state.with_workspace(|ws| overview_agent(ws, id).is_some()) {
                cx.nav_plugin(
                    AGENTS_PLUGIN,
                    "settings",
                    BTreeMap::from([("agent".to_owned(), id.to_string())]),
                );
            }
        }
        C::AgentsOverviewNewAgent => {
            if state.with_workspace(st::is_overview_route) {
                cx.nav_plugin(AGENTS_PLUGIN, AGENTS_NEW_PAGE, BTreeMap::new());
            }
        }
        C::AgentsAllowMore { agent, expected } => {
            if state.with_workspace(|ws| {
                overview_agent(ws, agent)
                    .or_else(|| panel_agent(ws, agent))
                    .and_then(Agent::extension)
                    == Some(expected)
            }) {
                ph::emit_plugin_act(
                    state,
                    AGENTS_PLUGIN,
                    json!({ "act": "allow_more", "agent": agent, "expected": expected }),
                );
            }
        }

        // 2. agents_notices
        C::AgentsNoticesDismiss { target } => {
            submit_notice(state, target, Reply::Dismiss)
        }
        C::AgentsNoticesChoose { target, answer } => {
            submit_notice(state, target, Reply::Choose(answer))
        }
        C::AgentsNoticesSubmit { target } => {
            submit_notice(state, target, Reply::Submit)
        }

        // 3. agent_panel
        C::AgentPanelDelivery { agent, delivery } => {
            if state.with_workspace(|ws| {
                panel_agent(ws, agent).is_some_and(|live| {
                    live.status.delivery_control() == delivery
                })
            }) {
                ph::emit_plugin_act(
                    state,
                    AGENTS_PLUGIN,
                    json!({ "act": delivery, "agent": agent }),
                );
            }
        }

        C::AgentSectionOpen { agent, section } => {
            if state.with_workspace(|ws| panel_agent(ws, agent).is_some()) {
                clear_wake_confirm(state);
                cx.nav_plugin(
                    AGENTS_PLUGIN,
                    st::AGENTS_OVERVIEW_PAGE,
                    BTreeMap::from([
                        (
                            heiko_ui_state::route::PROJECT_PARAM.to_owned(),
                            agent.scope().to_string(),
                        ),
                        (
                            st::SECTION_PARAM.to_owned(),
                            section.as_str().to_owned(),
                        ),
                    ]),
                );
            }
        }
        C::AgentSectionBack { agent, section } => {
            if state.with_workspace(|ws| {
                st::agent_section(ws, section).is_some_and(
                    |(placement, live)| {
                        placement == AgentPlacement::FullPage
                            && live.id == agent
                    },
                )
            }) {
                clear_wake_confirm(state);
                if state.with_workspace(|ws| ws.can_go_back()) {
                    state.update_workspace(|ws| ((), ws.go_back()));
                } else {
                    cx.nav_plugin(
                        AGENTS_PLUGIN,
                        st::AGENTS_OVERVIEW_PAGE,
                        BTreeMap::new(),
                    );
                }
            }
        }
        C::AgentKeysBegin { agent, intent } => {
            super::super::agent_keys::begin(state, agent, intent);
        }
        C::AgentWakesRequestUnschedule { agent, schedule } => {
            let target = (agent, schedule);
            if live_schedule(state, target)
                && !matches!(
                    state.cancellations.get(&target),
                    Some(Cancellation::Pending { .. })
                )
            {
                clear_wake_confirm(state);
                state.cancellations.insert(target, Cancellation::Confirming);
            }
        }
        C::AgentWakesCancelConfirm { agent, schedule } => {
            let target = (agent, schedule);
            if matches!(
                state.cancellations.get(&target),
                Some(Cancellation::Confirming)
            ) {
                state.cancellations.remove(&target);
            }
        }
        C::AgentWakesConfirmUnschedule { agent, schedule } => {
            let target = (agent, schedule);
            if matches!(
                state.cancellations.get(&target),
                Some(Cancellation::Confirming)
            ) && live_schedule(state, target)
            {
                let request = OperationId::new();
                state
                    .cancellations
                    .insert(target, Cancellation::Pending { request });
                ph::emit_plugin_act_with_request(
                    state,
                    AGENTS_PLUGIN,
                    json!({"act":"unschedule","agent":agent,"schedule":schedule}),
                    Some(request),
                );
            }
        }
    }
}

// ---------------------------------------------------------------------------
// 1. agents_overview
// ---------------------------------------------------------------------------

fn overview_agent(
    ws: &heiko_ui_state::workspace::headless::HeadlessWorkspace,
    id: AgentId,
) -> Option<&Agent> {
    st::is_overview_route(ws).then_some(())?;
    ph::read_overview(ws)?.owner(id.scope())
}
// ---------------------------------------------------------------------------
// 2. agents_notices
// ---------------------------------------------------------------------------

pub(crate) type NoticeSaves =
    std::collections::HashMap<NoticeTarget, Save<Option<String>>>;

enum Reply {
    Dismiss,
    Choose(String),
    Submit,
}

fn submit_notice(
    state: &mut RuneShellState,
    target: NoticeTarget,
    reply: Reply,
) {
    let NoticeTarget { agent, notice_id } = target;
    let Some(kind) = st::live_notice(state, target) else {
        return;
    };
    let (action, draft) = match (&kind, reply) {
        (NoticeKind::Note, Reply::Dismiss) => (
            json!({"act":"dismiss","agent":agent,"notice":notice_id}),
            None,
        ),
        (NoticeKind::Choices { .. }, Reply::Choose(answer))
            if kind.accepts(&answer) =>
        {
            (
                json!({"act":"answer","agent":agent,"notice":notice_id,"answer":answer}),
                None,
            )
        }
        (NoticeKind::FreeText, Reply::Submit) => {
            let Some(edit) = state.plugin_inputs.get(&target.input_key())
            else {
                return;
            };
            let text = edit.text.trim();
            if !kind.accepts(text) {
                return;
            }
            (
                json!({"act":"answer","agent":agent,"notice":notice_id,"answer":text}),
                Some(edit.text.clone()),
            )
        }
        _ => return,
    };
    let request = OperationId::new();
    state.notice_saves.insert(
        target,
        Save {
            draft,
            status: Status::Pending {
                plugin: AGENTS_PLUGIN,
                request,
            },
        },
    );
    ph::emit_plugin_act_with_request(
        state,
        AGENTS_PLUGIN,
        action,
        Some(request),
    );
}

fn panel_agent(
    ws: &heiko_ui_state::workspace::headless::HeadlessWorkspace,
    id: AgentId,
) -> Option<&Agent> {
    st::panel_agent(ws).filter(|live| live.id == id)
}

// ---------------------------------------------------------------------------
// 4. agent_wakes
// ---------------------------------------------------------------------------

type Target = (AgentId, ScheduleId);
pub(crate) type Cancellations = BTreeMap<Target, Cancellation>;

fn live_schedule(state: &RuneShellState, (agent, schedule): Target) -> bool {
    state.with_workspace(|ws| {
        st::agent_section(ws, AgentSection::Wakes).is_some_and(|(_, live)| {
            live.id == agent && live.scheduled.iter().any(|s| s.id == schedule)
        })
    })
}

fn clear_wake_confirm(state: &mut RuneShellState) {
    state
        .cancellations
        .retain(|_, c| !matches!(c, Cancellation::Confirming));
}

// ---------------------------------------------------------------------------
// Host completion callbacks & native slot helpers
// ---------------------------------------------------------------------------

pub(crate) fn finish_notice_action(
    state: &mut RuneShellState,
    receipt: &PluginActionFinished,
) {
    if let Some((target, Some(submitted))) =
        Save::finish(&mut state.notice_saves, receipt)
    {
        let key = target.input_key();
        if state
            .plugin_inputs
            .get(&key)
            .is_some_and(|draft| draft.text == submitted)
        {
            state.plugin_inputs.remove(&key);
        }
    }
}

pub(crate) fn finish_wake_action(
    state: &mut RuneShellState,
    receipt: &PluginActionFinished,
) {
    if receipt.plugin != AGENTS_PLUGIN {
        return;
    }
    state.cancellations.retain(|_, cancel| {
        if let Cancellation::Pending { request } = cancel
            && *request == receipt.request
        {
            let Some(message) = &receipt.error else {
                return false;
            };
            *cancel = Cancellation::Failed {
                error: crate::shell::luau_root::display_capped(message, 240),
            };
        }
        true
    });
}

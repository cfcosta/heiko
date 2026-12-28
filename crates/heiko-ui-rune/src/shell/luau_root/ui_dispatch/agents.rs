//! Direct-bridge dispatch handler for the remaining shell-side `heiko-agents`
//! screens (`agents_overview`, `agents_notices`, `agent_panel`, `agent_wakes`).
//!
//! Validates every incoming payload cleanly against live [`RuneShellState`]
//! without `BoundSlice` tickets or `admits()`.

use std::collections::BTreeMap;

use heiko_agent::tool::RunId;
use heiko_ui_client::bridge::state::agents::{
    Cancellation,
    NoticeTarget,
    WakePlacement,
};
use heiko_ui_plugin::{
    agents::{
        Agent,
        AgentId,
        NAME as AGENTS_PLUGIN,
        NoticeKind,
        ScheduleId,
        Status as AgentStatus,
    },
    client_surface::{OperationId, PluginActionFinished},
};
use serde_json::json;

use super::DispatchCx;
use crate::{
    RuneShellState,
    ShellAction,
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
        C::AgentsOverviewAllowMore { id } => {
            if state.with_workspace(|ws| {
                overview_agent(ws, id).is_some_and(|agent| {
                    matches!(agent.status, AgentStatus::AtCap)
                })
            }) {
                ph::emit_plugin_act(
                    state,
                    AGENTS_PLUGIN,
                    json!({ "act": "allow_more", "agent": id }),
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
        C::AgentPanelOpenDetails => {
            if state
                .with_workspace(|ws| st::live_panel_run_and_agent(ws).is_some())
                && !state.inspector_visible()
            {
                state.apply(ShellAction::ToggleInspector);
            }
        }
        C::AgentPanelPause { agent } => {
            apply_agent_panel_act(state, agent, "pause");
        }
        C::AgentPanelResume { agent } => {
            apply_agent_panel_act(state, agent, "resume");
        }
        C::AgentPanelAllowMore { agent } => {
            apply_agent_panel_act(state, agent, "allow_more");
        }

        // 4. agent_wakes
        C::AgentWakesOpenFull { agent } => {
            if live_wakes(state, |placement, live| {
                placement == WakePlacement::InspectorPreview && live.id == agent
            }) {
                clear_wake_confirm(state);
                DispatchCx { state }.nav_plugin(
                    AGENTS_PLUGIN,
                    st::AGENTS_OVERVIEW_PAGE,
                    BTreeMap::from([
                        (
                            heiko_ui_state::route::PROJECT_PARAM.to_owned(),
                            agent.scope().to_string(),
                        ),
                        (
                            st::SECTION_PARAM.to_owned(),
                            st::WAKES_SECTION.to_owned(),
                        ),
                    ]),
                );
            }
        }
        C::AgentWakesBack => {
            if live_wakes(state, |placement, _| {
                placement == WakePlacement::FullPage
            }) && state.with_workspace(|ws| ws.can_go_back())
            {
                clear_wake_confirm(state);
                state.update_workspace(|ws| ((), ws.go_back()));
            }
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

// ---------------------------------------------------------------------------
// 3. agent_panel
// ---------------------------------------------------------------------------

fn apply_agent_panel_act(
    state: &mut RuneShellState,
    agent: AgentId,
    act: &str,
) {
    let allowed = state.with_workspace(|ws| {
        let (_, live) = st::live_panel_run_and_agent(ws)?;
        if live.id != agent {
            return None;
        }
        match act {
            "pause" => !matches!(live.status, AgentStatus::Paused),
            "resume" => matches!(live.status, AgentStatus::Paused),
            "allow_more" => matches!(live.status, AgentStatus::AtCap),
            _ => false,
        }
        .then_some(())
    });
    if allowed.is_some() {
        ph::emit_plugin_act(
            state,
            AGENTS_PLUGIN,
            json!({ "act": act, "agent": agent }),
        );
    }
}

// ---------------------------------------------------------------------------
// 4. agent_wakes
// ---------------------------------------------------------------------------

type Target = (AgentId, ScheduleId);
pub(crate) type Cancellations = BTreeMap<Target, Cancellation>;

fn live_wakes(
    state: &RuneShellState,
    accepts: impl FnOnce(WakePlacement, &Agent) -> bool,
) -> bool {
    state.with_workspace(|ws| {
        let Some(overview) = ph::read_overview(ws) else {
            return false;
        };
        st::wakes_active_placement(ws, overview)
            .is_some_and(|(placement, live)| accepts(placement, live))
    })
}

fn live_schedule(state: &RuneShellState, (agent, schedule): Target) -> bool {
    live_wakes(state, |_, live| {
        live.id == agent && live.scheduled.iter().any(|s| s.id == schedule)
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

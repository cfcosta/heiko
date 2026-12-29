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
    RepositoryDecision,
};
use heiko_ui_plugin::{
    agents::{Agent, AgentId, NAME as AGENTS_PLUGIN, NoticeKind, ScheduleId},
    client_surface::{ActionResult, OperationId},
};
use serde_json::json;

use super::DispatchCx;
use crate::{
    RuneShellState,
    shell::luau_root::{plugin_helpers as ph, ui_state::agents as st},
    state::submission::PendingSaves,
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
                let link = heiko_ui_plugin::agents::settings_link(id);
                cx.nav_plugin(AGENTS_PLUGIN, link.page, link.params);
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
        C::AgentsNoticesRepository { target, decision } => {
            submit_notice(state, target, Reply::Repository(decision))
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
                state.cancellations.clear_confirm();
                cx.nav_plugin(
                    AGENTS_PLUGIN,
                    st::AGENTS_OVERVIEW_PAGE,
                    BTreeMap::from([
                        (
                            heiko_ui_state::route::OWNER_PARAM.to_owned(),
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
                state.cancellations.clear_confirm();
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
            if live_schedule(state, target) {
                state.cancellations.request(target);
            }
        }
        C::AgentWakesCancelConfirm { agent, schedule } => {
            state.cancellations.cancel_confirm((agent, schedule));
        }
        C::AgentWakesConfirmUnschedule { agent, schedule } => {
            let target = (agent, schedule);
            if live_schedule(state, target)
                && let Some(request) = state.cancellations.confirm(target)
            {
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

pub(crate) type NoticeSaves = PendingSaves<NoticeTarget, Option<String>>;

/// A phone can get a fresh snapshot after losing the action receipt.
/// Offer another decision only for a request the host still lists.
pub(crate) fn resync_repository_notices(
    saves: &mut NoticeSaves,
    ws: &heiko_ui_state::workspace::headless::HeadlessWorkspace,
) {
    saves.retain(|target, save| {
        !save.pending()
            || !matches!(
                st::notice_kind(ws, *target),
                Some(NoticeKind::Repository { .. })
            )
    });
}

enum Reply {
    Dismiss,
    Choose(String),
    Repository(RepositoryDecision),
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
        (NoticeKind::Note | NoticeKind::Reminder { .. }, Reply::Dismiss) => (
            json!({"act":"dismiss","agent":agent,"notice":notice_id}),
            None,
        ),
        (NoticeKind::Repository { .. }, Reply::Repository(decision)) => (
            json!({"act":"repository","agent":agent,"notice":notice_id,"decision":decision}),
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
    state
        .notice_saves
        .insert_pending(target, AGENTS_PLUGIN, request, draft);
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

#[derive(Clone, Default)]
pub(crate) struct Cancellations {
    confirming: Option<Target>,
    saves: PendingSaves<Target, OperationId>,
}

impl Cancellations {
    fn request(&mut self, target: Target) {
        if self.saves.is_pending(&target) {
            return;
        }
        self.saves.remove(&target);
        self.confirming = Some(target);
    }

    fn clear_confirm(&mut self) {
        self.confirming = None;
    }

    fn cancel_confirm(&mut self, target: Target) {
        if self.confirming == Some(target) {
            self.confirming = None;
        }
    }

    fn confirm(&mut self, target: Target) -> Option<OperationId> {
        if self.confirming != Some(target) {
            return None;
        }
        self.confirming = None;
        let request = OperationId::new();
        self.saves
            .insert_pending(target, AGENTS_PLUGIN, request, request);
        Some(request)
    }

    pub(crate) fn get(&self, target: &Target) -> Option<Cancellation> {
        if self.confirming.as_ref() == Some(target) {
            return Some(Cancellation::Confirming);
        }
        let save = self.saves.get(target)?;
        if save.pending() {
            Some(Cancellation::Pending { request: save.draft })
        } else {
            Some(Cancellation::Failed {
                error: crate::shell::luau_root::display_capped(save.error()?, 240),
            })
        }
    }

    pub(crate) fn finish(&mut self, receipt: &ActionResult<'_>) {
        self.saves.finish(receipt);
    }
}

fn live_schedule(state: &RuneShellState, (agent, schedule): Target) -> bool {
    state.with_workspace(|ws| {
        st::agent_section(ws, AgentSection::Wakes).is_some_and(|(_, live)| {
            live.id == agent && live.scheduled.iter().any(|s| s.id == schedule)
        })
    })
}

// ---------------------------------------------------------------------------
// Host completion callbacks & native slot helpers
// ---------------------------------------------------------------------------

pub(crate) fn finish_notice_action(
    state: &mut RuneShellState,
    receipt: &ActionResult<'_>,
) {
    if let Some((target, Some(submitted))) = state.notice_saves.finish(receipt)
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
    receipt: &ActionResult<'_>,
) {
    state.cancellations.finish(receipt);
}

#[cfg(test)]
mod cancellation_tests {
    use super::*;

    fn target() -> Target {
        (AgentId::allocate(), ScheduleId::allocate())
    }

    fn receipt<'a>(
        plugin: &'a str,
        request: OperationId,
        error: Option<&'a str>,
    ) -> heiko_ui_plugin::client_surface::ActionResult<'a> {
        use heiko_ui_plugin::client_surface::submission::Resolution;
        heiko_ui_plugin::client_surface::ActionResult {
            plugin,
            request,
            outcome: error.map_or(Resolution::Applied, Resolution::Rejected),
        }
    }

    #[test]
    fn cancellations_enforce_single_confirm_and_match_receipts() {
        let mut tracker = Cancellations::default();
        let a = target();
        let b = target();

        tracker.request(a);
        assert_eq!(tracker.get(&a), Some(Cancellation::Confirming));

        // Requesting another target replaces the confirming slot.
        tracker.request(b);
        assert_eq!(tracker.get(&a), None);
        assert_eq!(tracker.get(&b), Some(Cancellation::Confirming));

        // Confirming transitions to Pending and emits a request id.
        let req = tracker.confirm(b).expect("pending request");
        assert_eq!(
            tracker.get(&b),
            Some(Cancellation::Pending { request: req })
        );

        // Re-requesting or cancelling while Pending is ignored.
        tracker.request(b);
        tracker.cancel_confirm(b);
        assert_eq!(
            tracker.get(&b),
            Some(Cancellation::Pending { request: req })
        );

        // Error receipt transitions to Failed; re-request + cancel clears it.
        tracker.finish(&receipt(AGENTS_PLUGIN, req, Some("host busy")));
        assert_eq!(
            tracker.get(&b),
            Some(Cancellation::Failed {
                error: "host busy".to_owned()
            })
        );
        tracker.request(b);
        assert_eq!(tracker.get(&b), Some(Cancellation::Confirming));
        tracker.cancel_confirm(b);
        assert_eq!(tracker.get(&b), None);
    }

    #[test]
    fn cancellations_success_receipt_clears_entry() {
        let mut tracker = Cancellations::default();
        let a = target();
        tracker.request(a);
        let req = tracker.confirm(a).expect("pending request");

        // Wrong plugin does not clear.
        tracker.finish(&receipt("other", req, None));
        assert!(matches!(
            tracker.get(&a),
            Some(Cancellation::Pending { .. })
        ));

        // Matching plugin + request clears.
        tracker.finish(&receipt(AGENTS_PLUGIN, req, None));
        assert_eq!(tracker.get(&a), None);
    }
}

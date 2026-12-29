//! A cancellation can only follow confirmation for the displayed timer.
use heiko_ui_plugin::{
    agents::management::AgentPlacement,
    client_surface::{
        ClientActionHost,
        ClientSurfaceHost,
        canonical_digest,
        display_capped as display,
        submission::Submission,
    },
};
use serde::{Deserialize, Serialize};
use serde_json::json;
use statig::{
    Outcome::{self, Handled, Transition},
    blocking::StateMachine,
    state_machine,
};

use super::{AgentPage, AgentSection, Controls, Overview, Target};
use crate::{
    Agent,
    AgentAction,
    AgentId,
    NAME,
    ScheduleId,
    Scheduled,
    TimerAction,
    When,
};

#[derive(Serialize)]
struct AgentTriggerRow {
    kind_label: &'static str,
    label: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    connection: Option<&'static str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    live: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    next_check: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    error: Option<String>,
}

#[derive(Serialize)]
#[serde(tag = "status", rename_all = "snake_case")]
enum Cancellation {
    Confirming,
    Pending,
    Failed { error: String },
}

#[derive(Serialize)]
struct AgentScheduledRow {
    agent: AgentId,
    id: ScheduleId,
    name: String,
    repeats: bool,
    note: String,
    #[serde(flatten)]
    cancellation: Option<Cancellation>,
}

#[derive(Serialize)]
pub(super) struct AgentWakesState {
    agent_name: String,
    placement: AgentPlacement,
    agent: AgentId,
    total_count: usize,
    triggers: Vec<AgentTriggerRow>,
    scheduled: Vec<AgentScheduledRow>,
    can_go_back: bool,
}

fn scheduled_note(scheduled: &Scheduled) -> String {
    let mut text = String::new();
    if scheduled.timer.action == TimerAction::Notify {
        text.push_str("Notify · ");
    }
    if let When::Repeat(cadence) = &scheduled.timer.when {
        text.push_str(&cadence.label());
        text.push_str(" · ");
    }
    text.push_str(scheduled.timer.note.as_str());
    text
}

pub(super) fn capture(
    host: &dyn ClientSurfaceHost,
    agent: &Agent,
    placement: AgentPlacement,
    controls: &Controls,
) -> AgentWakesState {
    let total_count =
        agent.triggers.len().saturating_add(agent.scheduled.len());
    let (room, limit) = match placement {
        AgentPlacement::InspectorPreview => (22, PREVIEW),
        AgentPlacement::FullPage => (96, total_count),
    };
    let mut triggers = Vec::new();
    for t in agent.triggers.iter().take(limit) {
        triggers.push(AgentTriggerRow {
            kind_label: t.kind_label(),
            label: display(&t.label(&agent.name), room),
            connection: t.connection(),
            live: t.live(),
            next_check: t.next_check(),
            error: t.error().map(|e| display(e, 200)),
        });
    }

    let scheduled = visible_timers(agent, placement)
        .iter()
        .map(|item| AgentScheduledRow {
            id: item.timer.id,
            agent: agent.id,
            name: item.name.as_str().to_owned(),
            repeats: matches!(item.timer.when, When::Repeat(_)),
            note: display(&scheduled_note(item), 240),
            cancellation: controls.cancellation(agent.id, item, placement),
        })
        .collect();
    AgentWakesState {
        placement,
        agent: agent.id,
        agent_name: agent.name.clone(),
        total_count,
        triggers,
        scheduled,
        can_go_back: host.can_go_back(),
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "snake_case")]
pub(super) enum Action {
    Request,
    Keep,
    Confirm,
}

#[derive(
    Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Deserialize, Serialize,
)]
#[serde(deny_unknown_fields)]
pub(super) struct Timer {
    agent: AgentId,
    schedule: ScheduleId,
}

#[derive(Clone, PartialEq, Eq, Deserialize, Serialize)]
pub(super) struct Selection {
    target: Timer,
    placement: AgentPlacement,
    revision: String,
}

impl Selection {
    fn of(
        agent: AgentId,
        timer: &Scheduled,
        placement: AgentPlacement,
    ) -> Self {
        Self {
            target: Timer {
                agent,
                schedule: timer.timer.id,
            },
            placement,
            revision: canonical_digest(timer),
        }
    }
}

#[derive(Default, Serialize, Deserialize)]
pub(super) struct Confirmation(StateMachine<Prompt>);

#[derive(Default, Serialize, Deserialize)]
struct Prompt;

enum Event {
    Ask(Selection),
    Keep(Selection),
    Confirm(Selection),
    Clear,
}

/// Only this transition issues an authorization to cancel a timer.
struct Confirmed(Timer);

#[state_machine(
    initial = "State::idle()",
    state(derive(Serialize, Deserialize))
)]
impl Prompt {
    #[state]
    fn idle(event: &Event) -> Outcome<State> {
        match event {
            Event::Ask(item) => Transition(State::confirming(item.clone())),
            _ => Handled,
        }
    }
    #[state]
    fn confirming(
        item: &mut Selection,
        event: &Event,
        context: &mut Option<Confirmed>,
    ) -> Outcome<State> {
        match event {
            Event::Ask(next) => Transition(State::confirming(next.clone())),
            Event::Clear => Transition(State::idle()),
            Event::Keep(next) if next == item => Transition(State::idle()),
            Event::Confirm(next) if next == item => {
                *context = Some(Confirmed(item.target));
                Transition(State::idle())
            }
            _ => Handled,
        }
    }
}

impl Confirmation {
    pub(super) fn idle(&self) -> bool {
        matches!(self.0.state(), State::Idle {})
    }
    pub(super) fn clear(&mut self) {
        self.0.handle_with_context(&Event::Clear, &mut None);
    }
    fn handle(
        &mut self,
        selection: Selection,
        action: Action,
    ) -> Option<Confirmed> {
        let event = match action {
            Action::Request => Event::Ask(selection),
            Action::Keep => Event::Keep(selection),
            Action::Confirm => Event::Confirm(selection),
        };
        let mut result = None;
        self.0.handle_with_context(&event, &mut result);
        result
    }
}

impl Controls {
    pub(super) fn timer(
        &mut self,
        host: &mut dyn ClientActionHost,
        data: &Overview,
        page: AgentPage,
        target: Timer,
        action: Action,
    ) {
        let Some((placement, agent)) = page.section(AgentSection::Wakes) else {
            return;
        };
        if agent != target.agent
            || self
                .requests
                .get(&Target::Timer(target))
                .is_some_and(Submission::pending)
        {
            return;
        }
        let Some(live) = data.owner(agent.scope()) else {
            return;
        };
        let Some(item) = visible_timers(live, placement)
            .iter()
            .find(|item| item.timer.id == target.schedule)
        else {
            return;
        };
        let selection = Selection::of(agent, item, placement);
        if let Some(Confirmed(timer)) =
            self.confirmation.handle(selection, action)
            && let Some(request) = self.begin(host, Target::Timer(timer))
        {
            let cancel =
                AgentAction::Unschedule(timer.schedule).for_agent(timer.agent);
            host.emit_plugin_act_with_request(
                NAME,
                json!(cancel),
                Some(request),
            );
        }
    }

    fn cancellation(
        &self,
        agent: AgentId,
        item: &Scheduled,
        placement: AgentPlacement,
    ) -> Option<Cancellation> {
        if let State::Confirming { item: selection } =
            self.confirmation.0.state()
            && selection.target.schedule == item.timer.id
            && *selection == Selection::of(agent, item, placement)
        {
            return Some(Cancellation::Confirming);
        }
        let request = self.requests.get(&Target::Timer(Timer {
            agent,
            schedule: item.timer.id,
        }))?;
        if request.pending() {
            return Some(Cancellation::Pending);
        }
        request.error().map(|error| Cancellation::Failed {
            error: display(error, 240),
        })
    }
}

const PREVIEW: usize = 4;
fn visible_timers(agent: &Agent, placement: AgentPlacement) -> &[Scheduled] {
    let timers = &agent.scheduled;
    match placement {
        AgentPlacement::InspectorPreview => {
            &timers[..PREVIEW
                .saturating_sub(agent.triggers.len())
                .min(timers.len())]
        }
        AgentPlacement::FullPage => timers,
    }
}

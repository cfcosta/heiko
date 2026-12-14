//! Bounded host projection for cross-project Active work (issue #328).

use heiko_agent::tool::RunId;
use heiko_ui_client::active_work::{
    Action,
    Binding,
    Lane as ClientLane,
    MAX_ROWS,
    Row,
    View,
};
use heiko_ui_kit_rune::assets::State;
use heiko_ui_state::{
    active::{ActiveRun, Lane},
    route::Route,
    workspace::headless::HeadlessWorkspace,
};

use super::{canonical_digest as digest, display_capped as display};
use crate::{format::run_state, state::RuneShellState};

fn active_state(s: &RuneShellState, row: &ActiveRun) -> State {
    s.runs
        .iter()
        .find(|run| run.id == row.run.0.as_ref())
        .map_or(State::Idle, run_state)
}

#[derive(PartialEq)]
pub(super) struct ActiveWork {
    pub(super) view: View,
}

fn lane_key(lane: Lane) -> &'static str {
    match lane {
        Lane::NeedsYou => "needs_you",
        Lane::Working => "working",
        Lane::Idle => "idle",
    }
}

fn state_tone(state: State) -> &'static str {
    match state {
        State::Working => "info",
        State::Asks
        | State::Flagged
        | State::Held
        | State::Limit
        | State::Cap => "warn",
        State::Failing => "bad",
        State::ReadyToLand | State::Met | State::Goal => "good",
        State::Idle => "neutral",
    }
}

fn row_context(item: &ActiveRun) -> String {
    let project = display(&item.project_name, 120);
    match &item.issue {
        Some(issue) if !issue.is_empty() => {
            format!("{project} · {}", display(issue, 80))
        }
        _ => project,
    }
}

impl ActiveWork {
    pub(super) fn capture(
        state: &RuneShellState,
        workspace: &HeadlessWorkspace,
    ) -> Option<Self> {
        if !matches!(workspace.route(), Route::Active) {
            return None;
        }
        let work = workspace.active_work();
        let mut lanes = Vec::new();
        let mut remaining = MAX_ROWS;

        for lane in Lane::ALL {
            if remaining == 0 {
                break;
            }
            let key = lane_key(lane);
            let lane_rows: Vec<&ActiveRun> = work.lane(lane).collect();
            if lane_rows.is_empty() {
                continue;
            }
            let count = lane_rows.len();
            let mut rows = Vec::with_capacity(count.min(remaining));
            for item in lane_rows.into_iter().take(remaining) {
                let cancelling = item.live
                    && state.cancelling_runs.contains(item.run.0.as_ref());
                let tone = state_tone(active_state(state, item));
                let unread_label = (item.unread > 0).then(|| {
                    heiko_ui_data::format::counted(item.unread, "new reply")
                });
                let revision = digest(&(
                    item.run.0.as_ref(),
                    item.project.0.as_str(),
                    key,
                    item.live,
                    cancelling,
                ));
                rows.push(Row {
                    run: item.run.0.to_string(),
                    revision,
                    project: item.project.0.clone(),
                    title: display(&item.title, 200),
                    context: row_context(item),
                    tone: tone.to_owned(),
                    unread_label,
                    live: item.live,
                    cancelling,
                });
            }
            remaining = remaining.saturating_sub(rows.len());
            lanes.push(ClientLane {
                key: key.to_owned(),
                title: lane.title().to_owned(),
                count,
                accent: lane == Lane::NeedsYou,
                rows,
            });
        }

        let revision = digest(&lanes);
        Some(Self {
            view: View {
                revision,
                title: "Active work".to_owned(),
                empty_message: "No run is open in any project.".to_owned(),
                lanes,
            },
        })
    }

    pub(super) fn admits(&self, binding: &Binding) -> bool {
        self.view.admits(binding)
    }

    pub(super) fn apply(&self, state: &mut RuneShellState, binding: &Binding) {
        match &binding.action {
            Action::Open { run, .. } => {
                let run = RunId(run.clone().into());
                state.update_workspace(|ws| ((), ws.open_active(&run)));
            }
            Action::Stop { run } => {
                state.stop_run(&RunId(run.clone().into()));
            }
            Action::Close { run } => {
                let run = RunId(run.clone().into());
                let now = heiko_ui_state::class_a::now_nanos();
                state
                    .update_workspace(|ws| ((), vec![ws.close_run(&run, now)]));
            }
        }
    }
}

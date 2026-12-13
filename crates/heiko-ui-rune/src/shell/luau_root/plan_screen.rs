//! Bounded host projection and approval binding for the Plan screen (issue #354).

use std::collections::BTreeSet;

use heiko_agent::tool::RunId;
use heiko_ui_client::plan_screen::{
    APPROVAL_MESSAGE,
    Action,
    ApprovalChoice,
    Binding,
    MAX_PLAN_FIELDS,
    MAX_PLUGIN_FIELDS,
    MAX_STEPS,
    PlanField,
    PluginField,
    StepItem,
    View,
};
use heiko_ui_kit_rune::theme::{size, sp};
use heiko_ui_plugin::points::{self, AtRun};
use heiko_ui_state::{
    plugins::Origin,
    route::Route,
    view::{Item, RunStatus, RunView},
    workspace::WorkspaceEvent,
};

use super::{canonical_digest as digest, display_capped as display};
use crate::state::{RuneShellState, ShellLayout};

pub(super) const STEPS_SLOT: &str = "native/plan-plugin-steps";

const LUAU_PLUGINS: &str = "heiko-luau-plugins";
const PLAN_PLUGIN: &str = "heiko-plan";
const PLAN_APPROVE_ACTION: &str = "luau/heiko-plan/approve";

#[derive(Clone, Debug, PartialEq, Eq)]
enum ApprovalTarget {
    Normal,
    PlanFirst { version: u64 },
}

#[derive(PartialEq)]
pub(super) struct PlanScreen {
    pub(super) run_id: RunId,
    pub(super) view: View,
    target: Option<ApprovalTarget>,
}

struct PlanFirstState {
    state: String,
    latest_version: Option<u64>,
    latest_text: String,
    editing: bool,
}

fn run_status_label(status: &RunStatus) -> &'static str {
    match status {
        RunStatus::Planning => "Planning",
        RunStatus::Running => "Running",
        RunStatus::Finished(_) => "Finished",
        RunStatus::Interrupted => "Interrupted",
    }
}

fn read_plan_first(run: &RunView) -> Option<PlanFirstState> {
    let luau = run.plugin_states.get(LUAU_PLUGINS)?.json();
    let entry = luau.get("plugins")?.get(PLAN_PLUGIN)?;
    if entry.get("off").is_some_and(|off| !off.is_null()) {
        return None;
    }
    let state_obj = entry.get("state")?;
    let plan = state_obj.get("plan")?;
    let plan_state = plan.get("state")?.as_str()?;
    if plan_state == "off" {
        return None;
    }
    let latest = plan
        .get("versions")
        .and_then(|v| v.as_array())
        .and_then(|versions| versions.last());
    let latest_version =
        latest.and_then(|v| v.get("n")).and_then(|n| n.as_u64());
    let latest_text = latest
        .and_then(|v| v.get("text"))
        .and_then(|t| t.as_str())
        .unwrap_or_default()
        .to_owned();
    let editing = state_obj
        .get("editing")
        .and_then(|e| e.as_bool())
        .unwrap_or(false);
    Some(PlanFirstState {
        state: plan_state.to_owned(),
        latest_version,
        latest_text,
        editing,
    })
}

impl PlanScreen {
    pub(super) fn capture(
        state: &RuneShellState,
        approved_plans: &BTreeSet<(RunId, String)>,
    ) -> Option<Self> {
        let (run_id, run) = state.with_workspace(|workspace| {
            let Route::Plan(run_id) = workspace.route() else {
                return None;
            };
            let run_id = run_id.clone();
            let run = workspace
                .synced
                .runs
                .iter()
                .find(|r| r.id == run_id)
                .cloned();
            Some((run_id, run))
        })?;

        let Some(run) = run.as_ref() else {
            let revision = digest(("missing", run_id.0.as_ref()));
            return Some(Self {
                run_id: run_id.clone(),
                view: View {
                    run: run_id.0.to_string(),
                    revision,
                    plan_version: String::new(),
                    found: false,
                    title: String::new(),
                    status: String::new(),
                    model: String::new(),
                    turn: 0,
                    plugin_fields: Vec::new(),
                    plan_fields: Vec::new(),
                    steps: Vec::new(),
                    has_plugin_steps: false,
                    approval: None,
                },
                target: None,
            });
        };

        let at_run = AtRun { run: run.info() };
        let plugin_fields: Vec<PluginField> =
            crate::plugins::contributions_by(state, points::PLAN, &at_run)
                .into_iter()
                .take(MAX_PLUGIN_FIELDS)
                .map(|(_, field)| PluginField {
                    name: display(&field.name, 120),
                    value: display(&field.value, 320),
                })
                .collect();
        let has_plugin_steps = !crate::plugins::contributions_by(
            state,
            points::PLAN_STEPS,
            &at_run,
        )
        .is_empty();

        let plan_fields: Vec<PlanField> = run
            .plan
            .iter()
            .take(MAX_PLAN_FIELDS)
            .map(|field| PlanField {
                name: display(&field.name, 120),
                value: display(&field.value, 320),
                set_by: field.set_by.as_deref().map(|by| display(by, 80)),
            })
            .collect();

        let steps: Vec<StepItem> = run
            .items
            .iter()
            .filter_map(|item| match item {
                Item::User(msg) if !msg.trim().is_empty() => Some(StepItem {
                    kind: "Prompt".to_owned(),
                    summary: display(msg.trim(), 480),
                }),
                Item::Text(msg) if !msg.trim().is_empty() => Some(StepItem {
                    kind: "Plan".to_owned(),
                    summary: display(msg.trim(), 480),
                }),
                Item::Tool(card) => Some(StepItem {
                    kind: display(&card.tool, 120),
                    summary: display(
                        if card.summary.is_empty() {
                            &card.call_id
                        } else {
                            &card.summary
                        },
                        480,
                    ),
                }),
                _ => None,
            })
            .take(MAX_STEPS)
            .collect();

        let title = display(&run.title, 200);
        let status = run_status_label(&run.status).to_owned();
        let model = display(&run.model, 120);
        let turn = run.turn;

        let (plan_version, approval, target) =
            if let Some(plan_first) = read_plan_first(run) {
                let version_key = match plan_first.latest_version {
                    Some(n) => format!(
                        "plan-first:v{n}:{}",
                        digest((
                            n,
                            plan_first.latest_text.as_str(),
                            plan_first.state.as_str(),
                        ))
                    ),
                    None => format!(
                        "plan-first:{}:{}",
                        plan_first.state,
                        digest(plan_first.state.as_str())
                    ),
                };
                let already_approved = approved_plans
                    .contains(&(run_id.clone(), version_key.clone()));
                if plan_first.state == "proposed"
                    && !plan_first.editing
                    && !already_approved
                    && let Some(n) = plan_first.latest_version
                {
                    (
                        version_key.clone(),
                        Some(ApprovalChoice {
                            id: format!("approve-v{n}"),
                            label: format!("Approve v{n}"),
                            version: version_key,
                            enabled: true,
                        }),
                        Some(ApprovalTarget::PlanFirst { version: n }),
                    )
                } else {
                    (version_key, None, None)
                }
            } else {
                let version_key = format!(
                    "plan:{}",
                    digest((
                        run_id.0.as_ref(),
                        &plugin_fields,
                        &plan_fields,
                        &steps,
                    ))
                );
                let already_approved = approved_plans
                    .contains(&(run_id.clone(), version_key.clone()));
                if already_approved {
                    (version_key, None, None)
                } else {
                    (
                        version_key.clone(),
                        Some(ApprovalChoice {
                            id: "approve-plan".to_owned(),
                            label: "Approve plan".to_owned(),
                            version: version_key,
                            enabled: true,
                        }),
                        Some(ApprovalTarget::Normal),
                    )
                }
            };

        let revision = digest((
            run_id.0.as_ref(),
            &plan_version,
            &status,
            &plugin_fields,
            &plan_fields,
            &steps,
            &approval,
            has_plugin_steps,
        ));

        let view = View {
            run: run_id.0.to_string(),
            revision,
            plan_version,
            found: true,
            title,
            status,
            model,
            turn,
            plugin_fields,
            plan_fields,
            steps,
            has_plugin_steps,
            approval,
        };

        Some(Self {
            run_id,
            view,
            target,
        })
    }

    pub(super) fn draw_steps(
        &self,
        state: &RuneShellState,
        layout: ShellLayout,
    ) -> Option<rune::El> {
        if !self.view.has_plugin_steps {
            return None;
        }
        let run = state.with_workspace(|ws| {
            ws.synced.runs.iter().find(|r| r.id == self.run_id).cloned()
        })?;
        let at_run = AtRun { run: run.info() };
        let plan_w = if layout.is_phone() {
            (state.screen_width() - sp(8.0)).max(240.0)
        } else {
            (state.screen_width() - size::SIDEBAR - sp(12.0))
                .clamp(320.0, size::THREAD)
        };
        let step_els = crate::plugins::drawn_point(
            state,
            points::PLAN_STEPS,
            &at_run,
            plan_w,
        );
        if step_els.is_empty() {
            return None;
        }
        let mut stack = rune::col()
            .key("plan-plugin-steps")
            .w_full()
            .min_w(0.0)
            .gap(sp(2.0));
        for step_el in step_els {
            stack = stack.child(step_el);
        }
        Some(stack)
    }

    pub(super) fn admits(&self, binding: &Binding) -> bool {
        self.view.admits(binding)
    }

    pub(super) fn apply(
        self,
        state: &mut RuneShellState,
        binding: &Binding,
        approved_plans: &mut BTreeSet<(RunId, String)>,
    ) {
        match &binding.action {
            Action::Approve { .. } => {
                let Some(target) = self.target else {
                    return;
                };
                if !approved_plans
                    .insert((self.run_id.clone(), self.view.plan_version))
                {
                    return;
                }
                match target {
                    ApprovalTarget::Normal => {
                        let model = state.active_model_choice();
                        state.pending_workspace_events.push(
                            WorkspaceEvent::Say {
                                run: self.run_id,
                                text: APPROVAL_MESSAGE.to_owned(),
                                model,
                                images: Vec::new(),
                                request: None,
                                class_a: None,
                            },
                        );
                    }
                    ApprovalTarget::PlanFirst { version } => {
                        if heiko_ui_state::plugins::registry()
                            .get(LUAU_PLUGINS)
                            .is_some()
                        {
                            let origin = Origin {
                                run: Some(self.run_id),
                                params: Default::default(),
                            };
                            crate::plugins::dispatch_plugin_action(
                                state,
                                LUAU_PLUGINS,
                                PLAN_APPROVE_ACTION,
                                &serde_json::json!({ "version": version }),
                                &origin,
                            );
                        } else {
                            state.pending_workspace_events.push(
                                WorkspaceEvent::PluginAct {
                                    plugin: LUAU_PLUGINS.to_owned(),
                                    action: serde_json::json!({
                                        "act": "action",
                                        "plugin": PLAN_PLUGIN,
                                        "action": "approve",
                                        "args": { "version": version },
                                        "run": self.run_id.0.as_ref(),
                                    }),
                                    asker: None,
                                    setup_scope: None,
                                    request: None,
                                },
                            );
                        }
                    }
                }
            }
            Action::BackToRun { .. } => {
                state.navigate_workspace(Route::Run(self.run_id));
            }
        }
    }
}

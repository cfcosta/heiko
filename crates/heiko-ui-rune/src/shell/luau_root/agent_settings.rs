//! Bounded host projection and validated persistence for the Agents settings pane (#365).

use std::collections::BTreeSet;

use heiko_ui_client::agent_settings::{
    Action,
    Binding,
    Choice,
    Field,
    Row,
    View,
};
use heiko_ui_plugin::wire_dto::agents::StoredSettings;
use heiko_ui_state::{
    route::{PROJECT_PARAM, Route},
    workspace::{WorkspaceEvent, headless::HeadlessWorkspace},
};
use serde_json::Value;

use super::{
    canonical_digest as digest,
    display_capped as display,
    plugin_helpers::{catalog_plugin_data_raw, catalog_settings_in},
};
use crate::state::RuneShellState;

pub(super) const PLUGIN: &str = heiko_ui_plugin::wire_dto::agents::PLUGIN;
const PAGE: &str = "settings";

const DEFAULT_EFFORT: &str = "low";

const EFFORTS: [&str; 3] = ["low", "medium", "high"];
const CAPS: [u64; 5] = [250_000, 500_000, 1_000_000, 2_000_000, 5_000_000];
const WINDOWS: [(u64, &str); 4] =
    [(10, "10 s"), (30, "30 s"), (60, "1 min"), (300, "5 min")];

#[derive(PartialEq)]
pub(super) struct AgentSettings {
    pub(super) view: View,
    stored: StoredSettings,
    raw_settings: Option<Value>,
}

fn fallback_default_model() -> String {
    let plan = heiko_ai::model::plan_models();
    plan.iter()
        .find(|model| {
            heiko_ai::model::family_version(&model.id)
                .is_some_and(|(family, _)| family == "luna")
        })
        .or(plan.first())
        .map_or_else(|| "gpt-6-luna".to_owned(), |model| model.id.clone())
}

fn cap_label(tokens: u64) -> String {
    if tokens >= 1_000_000 && tokens.is_multiple_of(1_000_000) {
        format!("{}M", tokens / 1_000_000)
    } else {
        heiko_ui_data::format::tokens(tokens)
    }
}

fn overview_models(overview: Option<&Value>) -> (Vec<String>, String) {
    let mut seen = BTreeSet::new();
    let live: Vec<String> = overview
        .and_then(|data| data.get("models"))
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(Value::as_str)
        .filter(|id| !id.is_empty())
        .filter(|id| seen.insert((*id).to_owned()))
        .map(str::to_owned)
        .collect();
    let models = if !live.is_empty() {
        live
    } else {
        heiko_ai::model::plan_models()
            .into_iter()
            .map(|plan| plan.id.clone())
            .collect()
    };
    let default_model = overview
        .and_then(|data| data.get("default_model"))
        .and_then(Value::as_str)
        .filter(|id| !id.is_empty())
        .map(str::to_owned)
        .unwrap_or_else(fallback_default_model);
    (models, default_model)
}

impl AgentSettings {
    pub(super) fn capture(
        _state: &RuneShellState,
        workspace: &HeadlessWorkspace,
    ) -> Option<Self> {
        let Route::Plugin {
            plugin,
            page,
            params,
        } = workspace.route()
        else {
            return None;
        };
        if plugin != PLUGIN || page != PAGE {
            return None;
        }

        let scope_project = params
            .get(PROJECT_PARAM)
            .filter(|project| !project.is_empty())
            .cloned();

        let (stored, raw_settings, error) = catalog_settings_in::<StoredSettings>(
            workspace,
            PLUGIN,
            scope_project.as_deref(),
            "Stored agent settings could not be read; showing defaults.",
        );

        let overview = catalog_plugin_data_raw(workspace, PLUGIN);
        let (models, default_model) = overview_models(overview);
        let picked_model = stored.model.clone().unwrap_or(default_model);
        let picked_effort = stored.effort.as_deref().unwrap_or(DEFAULT_EFFORT);

        let rows = vec![
            Row {
                field: Field::Model,
                label: "Model".to_owned(),
                caption: "What its turns run on.".to_owned(),
                choices: models
                    .into_iter()
                    .map(|id| {
                        let active = id == picked_model;
                        Choice {
                            label: display(&id, 200),
                            value: id.clone(),
                            id,
                            active,
                        }
                    })
                    .collect(),
            },
            Row {
                field: Field::Effort,
                label: "Effort".to_owned(),
                caption: "How hard each turn thinks.".to_owned(),
                choices: EFFORTS
                    .into_iter()
                    .map(|effort| Choice {
                        id: effort.to_owned(),
                        label: effort.to_owned(),
                        value: effort.to_owned(),
                        active: effort == picked_effort,
                    })
                    .collect(),
            },
            Row {
                field: Field::DailyCap,
                label: "Most it may use a day".to_owned(),
                caption: "At the cap it stops until tomorrow, or until you allow more."
                    .to_owned(),
                choices: CAPS
                    .into_iter()
                    .map(|cap| {
                        let value = cap.to_string();
                        Choice {
                            id: value.clone(),
                            label: cap_label(cap),
                            value,
                            active: cap == stored.daily_cap,
                        }
                    })
                    .collect(),
            },
            Row {
                field: Field::WindowSecs,
                label: "Gather events for".to_owned(),
                caption: "An event waits this long for others, so a burst is one turn."
                    .to_owned(),
                choices: WINDOWS
                    .into_iter()
                    .map(|(seconds, label)| {
                        let value = seconds.to_string();
                        Choice {
                            id: value.clone(),
                            label: label.to_owned(),
                            value,
                            active: seconds == stored.window_secs,
                        }
                    })
                    .collect(),
            },
        ];

        let revision = digest(&(&scope_project, &rows, &error));
        Some(Self {
            view: View {
                revision,
                scope_project,
                rows,
                error,
            },
            stored,
            raw_settings,
        })
    }

    pub(super) fn admits(&self, binding: &Binding) -> bool {
        self.view.admits(binding)
    }

    fn merged_settings(&self, field: Field, value: &str) -> Option<Value> {
        let mut merged = serde_json::to_value(&self.stored).ok()?;
        let object = merged.as_object_mut()?;
        if let Some(Value::Object(existing)) = &self.raw_settings
            && self.view.error.is_none()
        {
            for (key, existing_value) in existing {
                object
                    .entry(key.clone())
                    .or_insert_with(|| existing_value.clone());
            }
        }
        let encoded = match field {
            Field::Model | Field::Effort => Value::String(value.to_owned()),
            Field::DailyCap | Field::WindowSecs => {
                Value::from(value.parse::<u64>().ok()?)
            }
        };
        object.insert(field.as_str().to_owned(), encoded);
        serde_json::from_value::<StoredSettings>(merged.clone()).ok()?;
        Some(merged)
    }

    pub(super) fn apply(&self, state: &mut RuneShellState, binding: &Binding) {
        if !self.admits(binding) {
            return;
        }
        let Action::Select { field, choice_id } = &binding.action;
        let Some(choice) = self.view.choice(*field, choice_id) else {
            return;
        };
        let Some(settings) = self.merged_settings(*field, &choice.value) else {
            return;
        };
        state
            .pending_workspace_events
            .push(WorkspaceEvent::PluginSettings {
                plugin: PLUGIN.to_owned(),
                project: self.view.scope_project.clone(),
                settings: Some(settings),
            });
    }
}

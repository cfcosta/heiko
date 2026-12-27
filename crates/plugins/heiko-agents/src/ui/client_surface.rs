//! Agent preferences and defaults for future registrations.

use std::collections::BTreeSet;

use heiko_ui_plugin::client_surface::{
    ClientActionHost,
    ClientSurface,
    ClientSurfaceHost,
    ClientSurfaceOutput,
    SurfaceRoute,
    canonical_digest as digest,
    display_capped as display,
    str_field,
};
use serde::Serialize;
use serde_json::{Value, json};

use crate::{Act, AgentId, NAME, Overview, ReasoningEffort, Setting, Settings};

const CAPS: [u64; 5] = [250_000, 500_000, 1_000_000, 2_000_000, 5_000_000];
const WINDOWS: [(u64, &str); 4] =
    [(10, "10 s"), (30, "30 s"), (60, "1 min"), (300, "5 min")];

#[derive(Serialize)]
struct Choice {
    id: String,
    label: String,
    active: bool,
    #[serde(skip)]
    change: Setting,
}

#[derive(Serialize)]
struct Row {
    field: &'static str,
    label: &'static str,
    caption: &'static str,
    choices: Vec<Choice>,
}

enum Target {
    Agent(AgentId),
    Defaults(Settings),
}

struct Page {
    target: Target,
    title: String,
    rows: Vec<Row>,
}

impl Page {
    fn read(host: &dyn ClientSurfaceHost) -> Option<Self> {
        let SurfaceRoute::Plugin {
            plugin,
            page,
            params,
        } = host.route()
        else {
            return None;
        };
        if plugin != NAME || page != "settings" {
            return None;
        }
        let data = host.plugin_data::<Overview>(NAME).unwrap_or_default();
        let (target, title, stored) = match params.get("agent") {
            Some(id) => {
                let id = AgentId::try_from(id.clone()).ok()?;
                let agent = data.agents.iter().find(|a| a.id == id)?;
                (
                    Target::Agent(id),
                    agent.name.clone(),
                    agent.settings.clone(),
                )
            }
            None if params.is_empty() => {
                let defaults = match host.catalog_plugin_settings(NAME, None) {
                    Some(value) if !value.is_null() => {
                        value.try_decode::<Settings>().ok()?
                    }
                    _ => Settings::default(),
                };
                (
                    Target::Defaults(defaults.clone()),
                    "New agent defaults".into(),
                    defaults,
                )
            }
            None => return None,
        };
        // Bind the choice to its owner. Global writes replace the entire
        // record, so they must also refer to the same settings revision.
        let scope = match &target {
            Target::Agent(id) => id.to_string(),
            Target::Defaults(defaults) => digest(defaults),
        };
        let choice = |change: Setting, label: String, active: bool| Choice {
            id: digest((&scope, &change)),
            change,
            label,
            active,
        };
        let model = stored.model.unwrap_or_else(|| data.default_model());
        let mut seen = BTreeSet::new();
        let rows = vec![
            Row {
                field: "model",
                label: "Model",
                caption: "What its turns run on.",
                choices: data
                    .available_models()
                    .into_iter()
                    .filter(|id| !id.is_empty() && seen.insert(id.clone()))
                    .map(|id| {
                        let active = id == model;
                        let label = display(&id, 200);
                        choice(Setting::Model(id), label, active)
                    })
                    .collect(),
            },
            Row {
                field: "effort",
                label: "Effort",
                caption: "How hard each turn thinks.",
                choices: [
                    ReasoningEffort::Low,
                    ReasoningEffort::Medium,
                    ReasoningEffort::High,
                ]
                .into_iter()
                .map(|effort| {
                    choice(
                        Setting::Effort(effort),
                        effort.as_str().to_owned(),
                        effort == stored.effort,
                    )
                })
                .collect(),
            },
            Row {
                field: "daily_cap",
                label: "Most it may use a day",
                caption: "At the cap it stops until tomorrow, or until you allow more.",
                choices: CAPS
                    .into_iter()
                    .map(|cap| {
                        choice(
                            Setting::DailyCap(cap),
                            super::cap_label(cap),
                            cap == stored.daily_cap,
                        )
                    })
                    .collect(),
            },
            Row {
                field: "window_secs",
                label: "Gather events for",
                caption: "An event waits this long for others, so a burst is one turn.",
                choices: WINDOWS
                    .into_iter()
                    .map(|(s, label)| {
                        choice(
                            Setting::WindowSecs(s),
                            label.to_owned(),
                            s == stored.window_secs,
                        )
                    })
                    .collect(),
            },
        ];
        Some(Self {
            target,
            title,
            rows,
        })
    }

    fn apply(self, id: &str, host: &mut dyn ClientActionHost) {
        let Some(selected) = self
            .rows
            .into_iter()
            .flat_map(|row| row.choices)
            .find(|choice| choice.id == id)
        else {
            return;
        };
        match self.target {
            Target::Agent(agent) => host.emit_plugin_act(
                NAME,
                json!(Act::Configure {
                    agent,
                    change: selected.change
                }),
            ),
            Target::Defaults(mut settings) => {
                selected.change.apply(&mut settings);
                host.emit_plugin_settings(NAME, None, Some(json!(settings)));
            }
        }
    }
}

#[derive(Debug, Default)]
pub struct AgentSettingsSurface;

impl ClientSurface for AgentSettingsSurface {
    fn key(&self) -> &'static str {
        "agent_settings"
    }
    fn dedicated_plugin_route(&self) -> bool {
        true
    }

    fn capture(
        &self,
        host: &dyn ClientSurfaceHost,
    ) -> Option<ClientSurfaceOutput> {
        let page = Page::read(host)?;
        Some(ClientSurfaceOutput::view_only(json!({
            "revision":digest((&page.title,&page.rows)),
            "title":page.title,
            "rows":page.rows,
        })))
    }

    fn dispatch(
        &self,
        kind: &str,
        payload: &Value,
        host: &mut dyn ClientActionHost,
    ) -> bool {
        if kind != "agent_settings_select" {
            return false;
        }
        if let Some(id) = str_field(payload, "choice_id")
            && let Some(page) = Page::read(host)
        {
            page.apply(id, host);
        }
        true
    }
}

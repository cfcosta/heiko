//! Agent preferences and defaults for future registrations.

use std::collections::BTreeSet;

use heiko_ui_plugin::{
    agents::management::AgentSection,
    client_surface::{
        ActionResult,
        AgentRepositories,
        ClientActionHost,
        ClientSurface,
        ClientSurfaceExt,
        ClientSurfaceHost,
        ClientSurfaceOutput,
        InputKind,
        InputSlot,
        OperationId,
        SurfaceRoute,
        canonical_digest as digest,
        display_capped as display,
        plugin_input_key,
        str_field,
        submission::{Reply, Submission},
    },
};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use super::{Form, NAME_INPUT, NEW, OVERVIEW, PURPOSE_INPUT};
use crate::{
    Act,
    Agent,
    AgentAction,
    AgentId,
    NAME,
    Overview,
    ReasoningEffort,
    Setting,
    Settings,
};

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

const CREATE: &str = "registration";
const FOLDER_ERROR: &str = "workspace_folder_error";

/// Registration lives in this window. Only the submitted action crosses
/// the bridge. A reply belongs to its own request even after navigation.
#[derive(Default, Serialize, Deserialize)]
struct Registration {
    settings: Settings,
    options_open: bool,
    phase: Submission<AgentId>,
}

const GITHUB_INPUT: &str = "agent-github-remote";

fn github_input(agent: AgentId) -> String {
    input(&format!("{GITHUB_INPUT}/{agent}"))
}

fn input(field: &str) -> String {
    plugin_input_key(NAME, field, false)
}

fn text(host: &dyn ClientSurfaceHost) -> (String, String) {
    (
        host.plugin_input_text(&input(NAME_INPUT)),
        host.plugin_input_text(&input(PURPOSE_INPUT)),
    )
}

fn creating(host: &dyn ClientSurfaceHost) -> bool {
    matches!(host.route(), SurfaceRoute::Plugin { plugin, page, params }
        if plugin == NAME && page == NEW && params.is_empty())
}

impl Registration {
    fn update(self, host: &mut dyn ClientActionHost) {
        host.save_local_ui(NAME, CREATE, &self);
    }

    fn submit(mut self, host: &mut dyn ClientActionHost) {
        let (name, purpose) = text(host);
        let form = Form {
            name,
            purpose,
            settings: self.settings.clone(),
        };
        let request = self.phase.begin(
            NAME,
            form.act(),
            ((&form.name, &form.purpose), &form.settings),
        );
        self.update(host);
        if let Some((id, act)) = request {
            host.emit_plugin_act_with_request(NAME, json!(act), Some(id));
        }
    }
}

enum Target {
    New(Registration),
    Agent {
        id: AgentId,
        repositories: AgentRepositories,
    },
    Defaults,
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
        if plugin != NAME
            || host.plugin_scope_denied(NAME)
            || (page != "settings" && !creating(host))
        {
            return None;
        }
        let data = host.plugin_data::<Overview>(NAME).unwrap_or_default();
        let (target, title, stored) = match params.get("owner") {
            Some(owner) => {
                let agent = data.owner(owner.parse().ok()?)?;
                (
                    Target::Agent {
                        id: agent.id,
                        repositories: host.agent_repositories(
                            agent.id,
                            &host.plugin_input_text(&github_input(agent.id)),
                        ),
                    },
                    agent.name.clone(),
                    agent.settings.clone(),
                )
            }
            None if params.is_empty() => {
                let defaults = host.plugin_defaults::<Settings>(NAME)?;
                if page == NEW {
                    let registration = host
                        .local_ui::<Option<Registration>>(NAME, CREATE)
                        .unwrap_or(Registration {
                            settings: defaults,
                            ..Registration::default()
                        });
                    let settings = registration.settings.clone();
                    (Target::New(registration), "New agent".into(), settings)
                } else {
                    (Target::Defaults, "New agent defaults".into(), defaults)
                }
            }
            None => return None,
        };
        // Bind each offered field to the page or agent it changes.
        let scope = match &target {
            Target::New(_) => NEW.into(),
            Target::Agent { id, .. } => id.to_string(),
            Target::Defaults => "defaults".into(),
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
                caption: "The model this agent uses for new requests.",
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
                caption: "Higher effort gives the model more time to reason.",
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
                label: "Daily token limit",
                caption: "At the limit, the agent pauses until tomorrow or until you allow more.",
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
                label: "Group incoming events",
                caption: "Wait this long to handle related updates together.",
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
            if let Target::Agent { repositories, .. } = self.target
                && let Some(grant) = repositories.select(id)
            {
                host.set_agent_repository(grant);
            }
            return;
        };
        let change = selected.change;
        match self.target {
            Target::New(mut form) => {
                change.apply(&mut form.settings);
                form.update(host);
            }
            Target::Agent { id: agent, .. } => host.emit_plugin_act(
                NAME,
                json!(AgentAction::Configure(change).for_agent(agent)),
            ),
            Target::Defaults => {
                host.emit_plugin_act(NAME, json!(Act::Defaults { change }))
            }
        }
    }
}

/// The first of what wakes the agent. The rest is on a page of its own.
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
        let mut view = json!({
            "title":page.title,
            "rows":page.rows,
        });
        let mut slots = Vec::new();
        if let Target::Agent { id, repositories } = &page.target {
            slots.push(
                InputSlot {
                    field_key: github_input(*id),
                    dom_key: GITHUB_INPUT.into(),
                    label: "GitHub repository".into(),
                    placeholder: "owner/repository".into(),
                    kind: InputKind::Line(String::new()),
                    on_change: None,
                    on_submit: None,
                }
                .mount(),
            );
            view["repositories"] = json!(repositories);
            let catalog = host.catalog_plugin_data(NAME);
            let agent = catalog
                .as_ref()
                .and_then(|data| data.get::<Overview>().owner(id.scope()));
            if let Some(agent) = agent {
                view["routines"] = json!({
                    "token": digest(id), "rows": routines(agent),
                });
            }
        }
        if let Target::Agent { id, .. } = &page.target
            && host.agent_folder_available()
        {
            view["folder"] = json!(digest(id));
            if host.local_ui::<Option<AgentId>>(NAME, FOLDER_ERROR) == Some(*id)
            {
                view["folder_error"] =
                    json!("The workspace folder is unavailable.");
            }
        }
        if let Target::New(form) = page.target {
            let mut creation = json!({});
            if form.phase.pending() {
                creation["pending"] = json!(true);
            } else {
                if let Some(error) = form.phase.error() {
                    creation["error"] = json!(error);
                }
                creation["options_open"] = json!(form.options_open);
                slots.push(
                    InputSlot {
                        field_key: input(NAME_INPUT),
                        dom_key: NAME_INPUT.into(),
                        label: "Name".into(),
                        placeholder: "e.g. milo".into(),
                        kind: InputKind::Line(String::new()),
                        on_change: None,
                        on_submit: None,
                    }
                    .mount(),
                );
                slots.push(
                    InputSlot {
                        field_key: input(PURPOSE_INPUT),
                        dom_key: PURPOSE_INPUT.into(),
                        label: "Role".into(),
                        placeholder: "Help me plan my week and follow up on tasks".into(),
                        kind: InputKind::Paragraph(String::new()),
                        on_change: None,
                        on_submit: None,
                    }
                    .mount(),
                );
            }
            view["creation"] = creation;
        }
        view["revision"] = json!(digest(&view));
        Some(ClientSurfaceOutput::with_slots(view, slots))
    }

    fn dispatch(
        &self,
        kind: &str,
        payload: &Value,
        host: &mut dyn ClientActionHost,
    ) -> bool {
        if !matches!(
            kind,
            "agent_settings_select"
                | "agent_open_folder"
                | "agent_settings_wakes"
                | "agent_create"
                | "agent_creation_options"
        ) {
            return false;
        }
        let Some(page) = Page::read(host) else {
            return true;
        };
        if let Target::New(form) = &page.target
            && form.phase.pending()
        {
            return true;
        }
        if kind == "agent_open_folder" {
            if let Target::Agent { id, .. } = page.target
                && host.agent_folder_available()
                && payload["token"] == digest(id)
            {
                if host.open_agent_folder(id) {
                    host.local_ui_remove(NAME, FOLDER_ERROR);
                } else {
                    host.save_local_ui(NAME, FOLDER_ERROR, &id);
                }
            }
        } else if kind == "agent_settings_wakes" {
            if let Target::Agent { id, .. } = page.target
                && payload["token"] == digest(id)
            {
                let link = AgentSection::Wakes.link(id);
                host.navigate_plugin(NAME, &link.page, link.params);
            }
        } else if kind == "agent_settings_select" {
            if let Some(id) = str_field(payload, "choice_id") {
                page.apply(id, host);
            }
        } else if let Target::New(mut form) = page.target {
            if kind == "agent_create" {
                form.submit(host);
            } else if kind == "agent_creation_options" {
                form.options_open = !form.options_open;
                form.update(host);
            }
        }
        true
    }

    fn on_plugin_reply(
        &self,
        plugin: &str,
        request: OperationId,
        reply: &Value,
        host: &mut dyn ClientActionHost,
    ) -> bool {
        if plugin != NAME {
            return false;
        }
        let mut form: Registration = host.local_ui(NAME, CREATE);
        // Only the creation receipt identifies the new agent.
        let Ok(id) = serde_json::from_value(reply["id"].clone()) else {
            return false;
        };
        if !form.phase.receive(plugin, request, id) {
            return false;
        }
        form.update(host);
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
        let mut form: Registration = host.local_ui(NAME, CREATE);
        match form.phase.finish(event, || (text(host), &form.settings)) {
            Reply::Unrelated => (),
            Reply::Keep => form.update(host),
            Reply::Clear(created) => {
                host.local_ui_remove(NAME, CREATE);
                for field in [NAME_INPUT, PURPOSE_INPUT] {
                    host.remove_plugin_input(&input(field));
                }
                if creating(host) {
                    host.navigate_plugin(NAME, OVERVIEW, Default::default());
                    if let Some(agent) = created {
                        host.navigate_owner(agent.scope());
                    }
                }
            }
        }
    }
}

//! Agent preferences and defaults for future registrations.

use std::collections::BTreeSet;

use heiko_ui_plugin::{
    agents::work::{RepositoryChoice, RepositoryGrant, RepositoryPermission},
    client_surface::{
        ClientActionHost,
        ClientSurface,
        ClientSurfaceExt,
        ClientSurfaceHost,
        ClientSurfaceOutput,
        InputKind,
        InputSlot,
        OperationId,
        PluginActionFinished,
        SurfaceRoute,
        canonical_digest as digest,
        display_capped as display,
        plugin_input_key,
        str_field,
    },
};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use super::{
    Form,
    NAME_INPUT,
    NEW,
    OVERVIEW,
    PURPOSE_INPUT,
    submission::{Phase, Reply},
};
use crate::{Act, AgentId, NAME, Overview, ReasoningEffort, Setting, Settings};

const CAPS: [u64; 5] = [250_000, 500_000, 1_000_000, 2_000_000, 5_000_000];
const WINDOWS: [(u64, &str); 4] =
    [(10, "10 s"), (30, "30 s"), (60, "1 min"), (300, "5 min")];

enum Change {
    Preference(Setting),
    Repository(RepositoryGrant),
}

#[derive(Serialize)]
struct Choice {
    id: String,
    label: String,
    active: bool,
    #[serde(skip)]
    change: Change,
}

#[derive(Serialize)]
struct Row {
    field: &'static str,
    label: &'static str,
    caption: &'static str,
    choices: Vec<Choice>,
}

fn repositories(
    agent: AgentId,
    options: Vec<RepositoryChoice>,
) -> impl Iterator<Item = Row> {
    let mut checkouts = Row {
        field: "repositories",
        label: "Repositories",
        caption: "Choose where this agent can start new local changes. Existing changes keep their checkout.",
        choices: Vec::new(),
    };
    let mut github = Row {
        field: "github",
        label: "GitHub",
        caption: "Allow read-only access to issues and pull requests on GitHub.",
        choices: Vec::new(),
    };
    let mut publish = Row {
        field: "github",
        label: "Open pull requests",
        caption: "This agent can push its own changes to GitHub and open pull requests without asking you. Requires local access under Repositories.",
        choices: Vec::new(),
    };
    let mut merge = Row {
        field: "github",
        label: "Merge pull requests",
        caption: "Once its own pull requests are reviewed and ready, this agent can merge them without asking you. Requires local access under Repositories.",
        choices: Vec::new(),
    };
    for repo in options {
        let id = digest(("repository", agent, &repo));
        let (row, label) = match repo.permission {
            RepositoryPermission::Checkout => (&mut checkouts, repo.name),
            RepositoryPermission::GithubRead => (&mut github, repo.name),
            RepositoryPermission::GithubPublish => {
                (&mut publish, format!("Open PRs · {}", repo.name))
            }
            RepositoryPermission::GithubMerge => {
                (&mut merge, format!("Merge PRs · {}", repo.name))
            }
        };
        row.choices.push(Choice {
            id,
            label,
            active: repo.granted,
            change: Change::Repository(RepositoryGrant {
                agent,
                repo: repo.id,
                version: repo.version,
                permission: repo.permission,
                allow: !repo.granted,
            }),
        });
    }
    if github.choices.is_empty() {
        github.caption = "Choose Add a repository and clone from GitHub. Return here to grant read access to issues and pull requests.";
    }
    let populated = |row: Row| (!row.choices.is_empty()).then_some(row);
    [
        populated(checkouts),
        Some(github),
        populated(publish),
        populated(merge),
    ]
    .into_iter()
    .flatten()
}

const CREATE: &str = "registration";
const FOLDER_ERROR: &str = "workspace_folder_error";

/// Registration lives in this window. Only the submitted action crosses
/// the bridge. A reply belongs to its own request even after navigation.
#[derive(Default, Serialize, Deserialize)]
struct Registration {
    settings: Settings,
    servers: BTreeSet<String>,
    options_open: bool,
    phase: Phase<Option<AgentId>>,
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

fn servers(host: &dyn ClientSurfaceHost) -> BTreeSet<String> {
    let mcp = host.catalog_plugin_data("heiko-mcp");
    super::mcp_servers(mcp.as_ref().map(|data| data.json()))
        .into_iter()
        .collect()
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
            servers: self.servers.clone(),
        };
        let request = self.phase.begin(form.act(), (&form.name, &form.purpose));
        self.update(host);
        if let Some((id, act)) = request {
            host.emit_plugin_act_with_request(NAME, json!(act), Some(id));
        }
    }
}

enum Target {
    New(Registration),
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
                    Target::Agent(agent.id),
                    agent.name.clone(),
                    agent.settings.clone(),
                )
            }
            None if params.is_empty() => {
                let defaults = host.plugin_defaults::<Settings>(NAME)?;
                if page == NEW {
                    let mut registration = host
                        .local_ui::<Option<Registration>>(NAME, CREATE)
                        .unwrap_or(Registration {
                            settings: defaults,
                            ..Registration::default()
                        });
                    let available = servers(host);
                    registration
                        .servers
                        .retain(|name| available.contains(name));
                    let settings = registration.settings.clone();
                    (Target::New(registration), "New agent".into(), settings)
                } else {
                    (
                        Target::Defaults(defaults.clone()),
                        "New agent defaults".into(),
                        defaults,
                    )
                }
            }
            None => return None,
        };
        // Bind the choice to its owner. Global writes replace the entire
        // record, so they must also refer to the same settings revision.
        let scope = match &target {
            Target::New(_) => NEW.into(),
            Target::Agent(id) => id.to_string(),
            Target::Defaults(defaults) => digest(defaults),
        };
        let choice = |change: Setting, label: String, active: bool| Choice {
            id: digest((&scope, &change)),
            change: Change::Preference(change),
            label,
            active,
        };
        let model = stored.model.unwrap_or_else(|| data.default_model());
        let mut seen = BTreeSet::new();
        let mut rows = vec![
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
        if let Target::Agent(agent) = &target {
            rows.extend(repositories(*agent, host.agent_repositories(*agent)));
        }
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
        match (self.target, selected.change) {
            (_, Change::Repository(grant)) => host.set_agent_repository(grant),
            (Target::New(mut form), Change::Preference(change)) => {
                change.apply(&mut form.settings);
                form.update(host);
            }
            (Target::Agent(agent), Change::Preference(change)) => host
                .emit_plugin_act(NAME, json!(Act::Configure { agent, change })),
            (Target::Defaults(mut settings), Change::Preference(change)) => {
                change.apply(&mut settings);
                host.emit_plugin_settings(NAME, json!(settings));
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
        let mut view = json!({
            "title":page.title,
            "rows":page.rows,
        });
        let mut slots = Vec::new();
        if let Target::Agent(id) = &page.target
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
            if matches!(form.phase, Phase::Submitting { .. }) {
                creation["pending"] = json!(true);
            } else {
                if let Phase::Rejected(error) = form.phase {
                    creation["error"] = json!(error);
                }
                creation["options_open"] = json!(form.options_open);
                creation["servers"] = json!(servers(host).into_iter().map(|name|
                    json!({"name": name, "granted":form.servers.contains(&name)})
                ).collect::<Vec<_>>());
                slots.push(
                    InputSlot {
                        field_key: input(NAME_INPUT),
                        dom_key: NAME_INPUT.into(),
                        label: "Name".into(),
                        placeholder: "e.g. milo".into(),
                        kind: InputKind::Line(String::new()),
                        on_change: None,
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
                | "agent_create"
                | "agent_server_toggle"
                | "agent_creation_options"
        ) {
            return false;
        }
        let Some(page) = Page::read(host) else {
            return true;
        };
        if let Target::New(form) = &page.target
            && matches!(form.phase, Phase::Submitting { .. })
        {
            return true;
        }
        if kind == "agent_open_folder" {
            if let Target::Agent(id) = page.target
                && host.agent_folder_available()
                && payload["token"] == digest(id)
            {
                if host.open_agent_folder(id) {
                    host.local_ui_remove(NAME, FOLDER_ERROR);
                } else {
                    host.save_local_ui(NAME, FOLDER_ERROR, &id);
                }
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
            } else if let Some(server) = str_field(payload, "name")
                && servers(host).contains(server)
            {
                if !form.servers.remove(server) {
                    form.servers.insert(server.into());
                }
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
        let Phase::Submitting {
            request: pending,
            receipt,
            ..
        } = &mut form.phase
        else {
            return false;
        };
        if *pending != request {
            return false;
        }
        // Names can change or be reused. Only the creation receipt
        // identifies the workspace to open after success.
        if receipt.is_none() {
            *receipt = serde_json::from_value(reply["id"].clone()).ok();
            form.update(host);
        }
        true
    }

    fn on_plugin_action_finished(
        &self,
        event: &PluginActionFinished,
        host: &mut dyn ClientActionHost,
    ) {
        if event.plugin != NAME {
            return;
        }
        let mut form: Registration = host.local_ui(NAME, CREATE);
        match form.phase.finish(event, || text(host)) {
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

#[cfg(test)]
mod tests {
    use heiko_ui_plugin::{RepoId, host::RequestId};

    use super::*;

    #[test]
    fn repository_choices_bind_the_owner_listing_and_current_permission() {
        let agent = AgentId::allocate();
        let hint = repositories(agent, vec![]).next().unwrap();
        assert_eq!(hint.field, "github");
        assert!(hint.choices.is_empty());
        let original = RepositoryChoice {
            permission: RepositoryPermission::Checkout,
            id: RepoId("first".into()),
            name: "tracker".into(),
            granted: false,
            version: RequestId::fresh(),
        };
        let choice = |owner, repo| {
            repositories(owner, vec![repo])
                .next()
                .unwrap()
                .choices
                .pop()
                .unwrap()
        };
        let first = choice(agent, original.clone());
        assert_eq!(
            json!(first),
            json!({"id":first.id,"label":"tracker","active":false})
        );
        let Change::Repository(grant) = first.change else {
            panic!("expected a repository grant");
        };
        assert_eq!(grant.agent, agent);
        assert_eq!(grant.repo, original.id);
        assert_eq!(grant.version, original.version);
        assert!(grant.allow);
        assert_eq!(grant.permission, RepositoryPermission::Checkout);
        let github = choice(
            agent,
            RepositoryChoice {
                permission: RepositoryPermission::GithubRead,
                ..original.clone()
            },
        );
        assert_ne!(first.id, github.id);
        assert!(
            matches!(github.change, Change::Repository(g) if g.permission == RepositoryPermission::GithubRead)
        );

        assert_ne!(first.id, choice(AgentId::allocate(), original.clone()).id);
        let mut other = original.clone();
        other.id = RepoId("replacement".into());
        assert_ne!(first.id, choice(agent, other).id);
        let mut newer = original.clone();
        newer.version = RequestId::fresh();
        assert_ne!(first.id, choice(agent, newer).id);
        let revoke = choice(
            agent,
            RepositoryChoice {
                granted: true,
                ..original
            },
        );
        assert_ne!(first.id, revoke.id);
        assert!(revoke.active);
        assert!(matches!(revoke.change, Change::Repository(g) if !g.allow));
    }
}

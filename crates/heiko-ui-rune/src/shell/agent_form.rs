use std::{
    collections::{BTreeMap, BTreeSet},
    sync::{Arc, Mutex},
};

use heiko_ui_client::{
    agent_form::{Action, Binding, Phase, View},
    binding::{MountId, Owner},
    operation::{
        OperationId,
        SubmittedFields,
        create::{self, Frozen},
    },
    resolve::PublicPin,
};
use heiko_ui_client_luau::root::Root;
use heiko_ui_plugin::client_services::Origin;
use serde_json::{Value, json};

#[derive(Clone)]
pub struct Connection {
    pub origin: Origin,
    pub pin: PublicPin,
}

#[derive(Clone)]
pub struct Submission {
    pub origin: Origin,
    pub owner: Owner,
    pub mount: MountId,
    pub request: Frozen,
}

#[derive(Clone)]
pub(crate) struct Mounted {
    pub owner: Owner,
    pub mount: MountId,
    pub root: Root,
    pub draft: Arc<Mutex<Draft>>,
    pub request: Option<Submission>,
    repository: Option<create::RepositoryRef>,
    interrupted_chat: bool,
    pub models: Vec<String>,
    default_model: String,
    pub servers: Vec<String>,
    pub names: BTreeSet<String>,
}

const DEFAULT_CAP: &str = "1000000";
const DEFAULT_WINDOW: &str = "30";

pub(crate) struct Draft {
    pub(crate) model: Value,
    pub(crate) name: String,
    pub(crate) purpose: String,
    pub(crate) selected_model: String,
    pub(crate) selected_servers: BTreeSet<String>,
    pub(crate) daily_cap: String,
    pub(crate) window_secs: String,
    pub(crate) revision: u64,
    pub(crate) instance: String,
}

impl Draft {
    pub(crate) fn new(
        root: &Root,
        instance: String,
        name: String,
        purpose: String,
        selected_model: String,
    ) -> Option<Self> {
        let model = root
            .start_agent_form(
                &instance,
                &json!({
                    "revision": "1", "name": name, "purpose": purpose,
                }),
            )
            .ok()?;
        Some(Self {
            model,
            name,
            purpose,
            selected_model,
            instance,
            daily_cap: DEFAULT_CAP.into(),
            window_secs: DEFAULT_WINDOW.into(),
            selected_servers: BTreeSet::new(),
            revision: 1,
        })
    }

    pub(crate) fn phase(&self) -> Option<Phase> {
        serde_json::from_value(self.model.get("phase")?.clone()).ok()
    }

    pub(crate) fn edit(&mut self, root: &Root) {
        self.revision =
            self.revision.checked_add(1).expect("Agent form revision");
        let _ = self.event(
            root,
            json!({
                "kind": "edit", "draft": {
                    "revision": self.revision.to_string(),
                    "name": self.name, "purpose": self.purpose,
                },
            }),
        );
    }

    fn event(&mut self, root: &Root, event: Value) -> Option<Value> {
        let (next, effect) =
            root.reduce_agent_form(&self.model, &event).ok()?;
        if next["instance"] != self.instance {
            return None;
        }
        self.model = next;
        effect
    }
}

impl Mounted {
    pub(crate) fn view(&self, connected: bool) -> Option<View> {
        let draft = self.draft.lock().ok()?;
        Some(View {
            instance: draft.instance.clone(),
            revision: draft.revision.to_string(),
            phase: if self.interrupted_chat {
                Phase::NeedsReview
            } else {
                draft.phase()?
            },
            connected,
            name: draft.name.clone(),
            purpose: draft.purpose.clone(),
            models: self.models.clone(),
            model: draft.selected_model.clone(),
            servers: self.servers.clone(),
            selected_servers: draft.selected_servers.clone(),
            names: self.names.clone(),
            daily_cap: draft.daily_cap.clone(),
            window_secs: draft.window_secs.clone(),
        })
    }

    pub(crate) fn choose(&self, action: Action) {
        let Ok(mut draft) = self.draft.lock() else {
            return;
        };
        match action {
            Action::Model { id } => draft.selected_model = id,
            Action::Cap { value } => draft.daily_cap = value,
            Action::Window { value } => draft.window_secs = value,
            Action::Server { name } => {
                if !draft.selected_servers.remove(&name) {
                    draft.selected_servers.insert(name);
                }
            }
            Action::Start {} | Action::Cancel {} => return,
        }
        draft.edit(&self.root);
    }

    pub(crate) fn start(
        &mut self,
        binding: &Binding,
        connection: &Connection,
        name: String,
    ) -> Option<Submission> {
        if self.request.is_some()
            || self.owner.package != connection.origin.package
            || !self.view(true)?.admits(binding)
            || self.names.contains(&name)
        {
            return None;
        }
        let Ok(mut draft) = self.draft.lock() else {
            return None;
        };
        let id = OperationId::new();
        let mut values = BTreeMap::from([
            ("name".into(), json!(name)),
            ("purpose".into(), json!(draft.purpose.trim())),
            ("daily_cap".into(), json!(draft.daily_cap)),
            ("window_secs".into(), json!(draft.window_secs)),
            (
                "servers".into(),
                json!(
                    draft
                        .selected_servers
                        .iter()
                        .filter(|name| self.servers.contains(name))
                        .collect::<Vec<_>>()
                ),
            ),
        ]);
        if self.models.contains(&draft.selected_model) {
            values.insert("model".into(), json!(draft.selected_model));
        }
        let request = Frozen::submit(
            id,
            &connection.pin,
            "create",
            &values,
            &SubmittedFields::new(),
        )
        .ok()?;
        // The reducer handles the lifecycle of the existing local draft. Its
        // candidate effect never supplies the native authorization payload.
        let previous = draft.model.clone();
        if draft.name.trim().is_empty() {
            draft.model["draft"]["name"] = json!(name);
        }
        let effect = draft.event(
            &self.root,
            json!({ "kind": "submit", "id": id.to_string() }),
        );
        let pending = effect.is_some_and(|effect| {
            effect["kind"] == "create"
                && effect["attempt"]["id"] == id.to_string()
                && effect["attempt"]["instance"] == draft.instance
                && effect["attempt"]["submitted_revision"]
                    == draft.revision.to_string()
        });
        if !pending {
            draft.model = previous;
            return None;
        }
        let request = Submission {
            origin: connection.origin.clone(),
            owner: self.owner.clone(),
            mount: self.mount,
            request,
        };
        self.request = Some(request.clone());
        Some(request)
    }

    pub(crate) fn report(&mut self, receipt: &create::Receipt) -> bool {
        let Some(request) = &self.request else {
            return false;
        };
        if receipt.id != request.request.request().id {
            return false;
        }
        let Ok(mut draft) = self.draft.lock() else {
            return false;
        };
        let (status, repository) = match &receipt.outcome {
            create::Outcome::Created { repository } => {
                ("applied", Some(repository.as_str()))
            }
            create::Outcome::Rejected => ("rejected", None),
            create::Outcome::NeedsReview => ("needs_review", None),
        };
        let instance = draft.instance.clone();
        let id = receipt.id.to_string();
        let mut event = json!({ "kind": "reply", "id": id, "instance": instance, "status": status });
        if let Some(repository) = repository {
            event["repository"] = json!(repository);
        }
        // A pre-existing catalog entry may have been observed on an earlier
        // tick. Navigation is validated against the current native catalog.
        let _ = draft.event(&self.root, event);
        match &receipt.outcome {
            create::Outcome::Created { repository }
                if draft.phase() == Some(Phase::WaitingForChat) =>
            {
                self.repository = Some(repository.clone());
            }
            create::Outcome::Rejected
                if draft.phase() == Some(Phase::Rejected) =>
            {
                self.request = None;
            }
            _ => {}
        }
        true
    }

    fn attach_chat(
        &mut self,
        repository: &create::RepositoryRef,
        run: &str,
    ) -> bool {
        if self.repository.as_ref() != Some(repository) {
            return false;
        }
        let Ok(mut draft) = self.draft.lock() else {
            return false;
        };
        let previous = draft.model.clone();
        let effect = draft.event(
            &self.root,
            json!({
                "kind": "chat", "repository": repository.as_str(), "run": run,
            }),
        );
        let ready = effect.is_some_and(|effect| {
            effect["kind"] == "navigate"
                && effect["repository"] == repository.as_str()
                && effect["run"] == run
        });
        if !ready {
            draft.model = previous;
            return false;
        }
        if let Some(attempt) =
            previous["attempt"]["submitted_revision"].as_str()
            && attempt == draft.revision.to_string()
        {
            draft.name.clear();
            draft.purpose.clear();
            draft.selected_model.clone_from(&self.default_model);
            draft.selected_servers.clear();
            draft.daily_cap = DEFAULT_CAP.into();
            draft.window_secs = DEFAULT_WINDOW.into();
        }
        self.request = None;
        self.repository = None;
        true
    }
}

#[derive(Clone)]
struct SavedDraft {
    name: String,
    purpose: String,
    model: String,
    servers: BTreeSet<String>,
    cap: String,
    window: String,
}

impl From<&Draft> for SavedDraft {
    fn from(draft: &Draft) -> Self {
        Self {
            name: draft.name.clone(),
            purpose: draft.purpose.clone(),
            model: draft.selected_model.clone(),
            servers: draft.selected_servers.clone(),
            cap: draft.daily_cap.clone(),
            window: draft.window_secs.clone(),
        }
    }
}

#[derive(Default)]
pub(crate) struct Form {
    connection: Option<Connection>,
    mounted: Option<Mounted>,
    submitted: Vec<Submission>,
    last_peer: Option<Origin>,
    saved: BTreeMap<Owner, SavedDraft>,
}

impl Clone for Form {
    fn clone(&self) -> Self {
        Self {
            connection: self.connection.clone(),
            mounted: self.mounted.clone(),
            submitted: Vec::new(),
            last_peer: self.last_peer.clone(),
            saved: self.saved.clone(),
        }
    }
}

impl crate::RuneShellState {
    pub fn uses_bundled_agent_form(&self) -> bool {
        matches!(&self.window_root, crate::shell::root::ActiveRoot::Installed {
            id, digest: Some(_), release: None, client: Some(_), ..
        } if id.package.as_str() == heiko_ui_client::agent_form::BUNDLED_PACKAGE)
    }

    pub fn connect_agent_form(&mut self, connection: Option<Connection>) {
        if self
            .agent_form
            .connection
            .as_ref()
            .zip(connection.as_ref())
            .is_some_and(|(before, after)| {
                before.origin == after.origin && before.pin == after.pin
            })
            || (self.agent_form.connection.is_none() && connection.is_none())
        {
            if self.agent_form.mounted.is_none() {
                self.sync_agent_form();
            }
            return;
        }
        if let Some(connection) = &connection {
            if self
                .agent_form
                .last_peer
                .as_ref()
                .is_some_and(|old| old != &connection.origin)
            {
                if self.agent_form.mounted.take().is_some() {
                    self.clear_client_text_fields();
                }
                self.agent_form.submitted.clear();
                self.agent_form.saved.clear();
            }
            self.agent_form.last_peer = Some(connection.origin.clone());
        } else {
            for submission in self.take_agent_form_submissions() {
                self.report_agent_form(
                    submission.mount,
                    &create::Receipt {
                        id: submission.request.request().id,
                        outcome: create::Outcome::Rejected,
                    },
                );
            }
            if let Some(form) = self.agent_form.mounted.as_mut()
                && form.repository.take().is_some()
            {
                form.interrupted_chat = true;
            }
        }
        self.agent_form.connection = connection;
        self.sync_agent_form();
    }

    pub(crate) fn sync_agent_form(&mut self) {
        use heiko_ui_state::{
            client_fields::{Grant, Placement, Scope},
            route::Route,
        };

        let on_form = self.with_workspace(|workspace| {
            matches!(workspace.route(), Route::Plugin { plugin, page, .. }
                if plugin == "heiko-agents" && page == "new-agent")
        });
        let owner = (on_form && self.uses_bundled_agent_form())
            .then(|| self.client_text_field_owner())
            .flatten();
        if self
            .agent_form
            .mounted
            .as_ref()
            .is_some_and(|form| Some(&form.owner) != owner.as_ref())
        {
            if let Some(form) = self.agent_form.mounted.take()
                && let Ok(draft) = form.draft.lock()
            {
                self.agent_form
                    .saved
                    .insert(form.owner, SavedDraft::from(&*draft));
            }
            self.agent_form.submitted.clear();
            self.clear_client_text_fields();
        }
        let Some(owner) = owner else { return };
        let Some(project) = owner.project.clone() else {
            return;
        };
        let (models, default_model, servers, names, seed_purpose) = self
            .with_workspace(|workspace| {
                let catalog = &workspace.synced.catalog;
                let models: Vec<_> = catalog
                    .models
                    .options
                    .iter()
                    .map(|model| model.id.clone())
                    .filter(|id| id.len() <= 100)
                    .take(48)
                    .collect();
                let default_model = catalog
                    .plugin_data
                    .get("heiko-agents")
                    .and_then(|overview| {
                        overview.json()["default_model"].as_str()
                    })
                    .map(str::to_owned)
                    .unwrap_or_else(|| {
                        catalog.models.default_for(&catalog.agent).model
                    });
                let default_model = if models.contains(&default_model) {
                    default_model
                } else {
                    models.first().cloned().unwrap_or_default()
                };
                let servers = catalog
                    .plugin_data
                    .get("heiko-mcp")
                    .and_then(|value| value.json().get("servers")?.as_array())
                    .into_iter()
                    .flatten()
                    .filter(|server| server["enabled"].as_bool() != Some(false))
                    .filter_map(|server| {
                        server["name"].as_str().filter(|name| name.len() <= 100)
                    })
                    .take(32)
                    .map(str::to_owned)
                    .collect();
                let names = catalog
                    .of_kind("agent")
                    .map(|repo| repo.name.clone())
                    .take(256)
                    .collect();
                let key = heiko_ui_plugin::tree::draft_key("new-agent-purpose");
                let seed_purpose = workspace
                    .synced
                    .ui_state
                    .get("heiko-agents", &key)
                    .and_then(Value::as_str)
                    .unwrap_or_default()
                    .to_owned();
                (models, default_model, servers, names, seed_purpose)
            });
        if let Some(form) = self.agent_form.mounted.as_mut() {
            form.models = models;
            form.default_model = default_model;
            form.servers = servers;
            form.names = names;
            return;
        }
        let crate::shell::root::ActiveRoot::Installed {
            client: Some(client),
            ..
        } = &self.window_root
        else {
            return;
        };
        let Ok(client) = client.try_lock() else {
            return;
        };
        let root = client.agent_form_root();
        drop(client);
        let instance = OperationId::new().to_string();
        let host = self
            .agent_form
            .connection
            .as_ref()
            .map(|connection| connection.origin.host.clone())
            .unwrap_or_else(|| "this-device".to_owned());
        let Ok(grant) = Grant::new(
            owner.clone(),
            Scope {
                host,
                project: project.clone(),
                workflow: "new-agent".into(),
                entity: heiko_ui_client::RecordId::new(instance.clone()),
                schema: "agent-form-v1".into(),
                edit_session: None,
            },
            std::num::NonZeroU64::MIN,
            [
                ("name".into(), Placement::Window),
                ("purpose".into(), Placement::Window),
            ]
            .into(),
        ) else {
            return;
        };
        let name = grant.field_identity("name").expect("name granted");
        let purpose = grant.field_identity("purpose").expect("purpose granted");
        let saved = self.agent_form.saved.get(&owner).cloned();
        let name_text = saved
            .as_ref()
            .map(|saved| saved.name.clone())
            .unwrap_or_default();
        let purpose_text = saved
            .as_ref()
            .map(|saved| saved.purpose.clone())
            .unwrap_or(seed_purpose);
        let Some(mut draft) = Draft::new(
            &root,
            instance,
            name_text.clone(),
            purpose_text.clone(),
            default_model.clone(),
        ) else {
            return;
        };
        if let Some(saved) = saved {
            draft.selected_model = saved.model;
            draft.selected_servers = saved.servers;
            draft.daily_cap = saved.cap;
            draft.window_secs = saved.window;
        }
        let draft = Arc::new(Mutex::new(draft));
        let editable = draft.clone();
        let reducer = root.clone();
        let Ok(mount) = MountId::allocate() else {
            return;
        };
        if self
            .bind_client_text_fields_with_multiline(
                grant,
                [("name".into(), name_text), ("purpose".into(), purpose_text)]
                    .into(),
                Some("purpose".into()),
                move |change| {
                    let Ok(mut draft) = editable.lock() else {
                        return;
                    };
                    if change.field == name {
                        draft.name = change.text;
                    } else if change.field == purpose {
                        draft.purpose = change.text;
                    } else {
                        return;
                    }
                    draft.edit(&reducer);
                },
            )
            .is_err()
        {
            return;
        }
        self.agent_form.mounted = Some(Mounted {
            owner,
            mount,
            root,
            draft,
            request: None,
            repository: None,
            interrupted_chat: false,
            models,
            default_model,
            servers,
            names,
        });
    }

    pub(super) fn agent_form_view(
        &self,
        package: &heiko_ui_client::PackageId,
    ) -> Option<View> {
        let form = self.agent_form.mounted.as_ref()?;
        if &form.owner.package != package {
            return None;
        }
        form.view(self.agent_form.connection.as_ref().is_some_and(
            |connection| connection.origin.package == form.owner.package,
        ))
    }

    pub(super) fn apply_agent_form(&mut self, binding: Binding) {
        let Some(form) = self.agent_form.mounted.as_mut() else {
            return;
        };
        let connected =
            self.agent_form
                .connection
                .as_ref()
                .is_some_and(|connection| {
                    connection.origin.package == form.owner.package
                });
        let Some(view) = form.view(connected) else {
            return;
        };
        if !view.admits(&binding) {
            return;
        }
        match &binding.action {
            Action::Cancel {} => {
                self.agent_form.saved.remove(&form.owner);
                self.agent_form.mounted = None;
                self.clear_client_text_fields();
                self.navigate_workspace(heiko_ui_state::route::Route::Plugin {
                    plugin: "heiko-agents".into(),
                    page: "agents".into(),
                    params: Default::default(),
                })
            }
            Action::Start {} => {
                let Some(connection) = self.agent_form.connection.as_ref()
                else {
                    return;
                };
                let Ok(name) =
                    form.root.agent_form_name(&view.name, &view.purpose)
                else {
                    return;
                };
                if let Some(request) = form.start(&binding, connection, name) {
                    self.agent_form.submitted.push(request);
                }
            }
            _ => form.choose(binding.action),
        }
    }

    pub fn take_agent_form_submissions(&mut self) -> Vec<Submission> {
        std::mem::take(&mut self.agent_form.submitted)
    }

    pub fn agent_form_is_mounted(&self, mount: MountId) -> bool {
        self.agent_form
            .mounted
            .as_ref()
            .is_some_and(|form| form.mount == mount)
    }

    pub fn agent_form_has_connection(&self, submission: &Submission) -> bool {
        self.agent_form_is_mounted(submission.mount)
            && self
                .agent_form
                .connection
                .as_ref()
                .is_some_and(|connection| {
                    connection.origin == submission.origin
                        && connection.pin == submission.request.request().pin
                })
    }

    pub fn report_agent_form(
        &mut self,
        mount: MountId,
        receipt: &create::Receipt,
    ) -> bool {
        self.agent_form
            .mounted
            .as_mut()
            .filter(|form| form.mount == mount)
            .is_some_and(|form| form.report(receipt))
    }

    /// Consumes the matching conversation while the initiating form is live.
    pub fn open_created_agent_chat(&mut self) -> bool {
        if self.agent_form.connection.is_none() {
            return false;
        }
        let Some(repository) = self
            .agent_form
            .mounted
            .as_ref()
            .and_then(|form| form.repository.clone())
        else {
            return false;
        };
        let run = self.with_workspace(|workspace| {
            let catalog = &workspace.synced.catalog;
            let repo = catalog
                .of_kind("agent")
                .find(|repo| repo.id.0 == repository.as_str())?;
            let agents =
                catalog.plugin_data.get("heiko-agents")?.json()["agents"]
                    .as_array()?;
            workspace
                .synced
                .runs
                .iter()
                .find(|run| {
                    run.project == repo.project
                        && run.repos.contains(&repo.id)
                        && agents.iter().any(|agent| {
                            agent["name"] == repo.name
                                && agent["chat"].as_str()
                                    == Some(run.id.0.as_ref())
                        })
                })
                .map(|run| run.id.clone())
        });
        let Some(run) = run else { return false };
        let Some(form) = self.agent_form.mounted.as_mut() else {
            return false;
        };
        if !form.attach_chat(&repository, &run.0) {
            return false;
        }
        self.navigate_workspace(heiko_ui_state::route::Route::Run(run));
        true
    }
}

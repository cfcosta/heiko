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
use heiko_ui_state::{catalog::Catalog, models::Models};
use serde_json::{Value, json};

mod server_picker;
use server_picker::ServerPicker;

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
    picker: ModelPicker,
    server_picker: ServerPicker,
}

const DEFAULT_CAP: &str = "1000000";
const DEFAULT_WINDOW: &str = "30";

const MODEL_CHOICES: usize = 48;
const MODEL_LABEL_BYTES: usize = 512;

#[derive(Clone)]
struct ModelPicker {
    choices: Vec<String>,
    effective: String,
    explicit: String,
}

impl ModelPicker {
    fn new(
        models: &Models,
        agent: &str,
        overview: Option<&str>,
        explicit: &str,
    ) -> Self {
        let advertised = |id: &str| !id.is_empty() && models.find(id).is_some();
        let explicit = if advertised(explicit) { explicit } else { "" };
        let default = models.default_for(agent);
        let effective = if !explicit.is_empty() {
            explicit
        } else if let Some(overview) = overview.filter(|id| advertised(id)) {
            overview
        } else if advertised(&default.model) {
            &default.model
        } else {
            ""
        };
        let mut seen = BTreeSet::new();
        let mut choices = models
            .options
            .iter()
            .map(|choice| choice.id.as_str())
            .filter(|id| {
                !id.is_empty()
                    && id.len() <= MODEL_LABEL_BYTES
                    && seen.insert(*id)
            })
            .take(MODEL_CHOICES)
            .map(str::to_owned)
            .collect::<Vec<_>>();
        if !effective.is_empty()
            && effective.len() <= MODEL_LABEL_BYTES
            && !seen.contains(effective)
        {
            if choices.len() == MODEL_CHOICES {
                choices.pop();
            }
            choices.push(effective.to_owned());
        }
        Self {
            choices,
            effective: effective.to_owned(),
            explicit: explicit.to_owned(),
        }
    }

    fn unavailable(&self) -> bool {
        self.effective.len() > MODEL_LABEL_BYTES
    }
}

pub(crate) struct Draft {
    pub(crate) model: Value,
    pub(crate) name: String,
    pub(crate) purpose: String,
    candidate_name: String,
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
    ) -> Option<Self> {
        let model = root
            .start_agent_form(
                &instance,
                &json!({
                    "revision": "1", "name": name, "purpose": purpose,
                }),
            )
            .ok()?;
        let candidate_name = root.agent_form_name(&name, &purpose).ok()?;
        Some(Self {
            model,
            name,
            purpose,
            candidate_name,
            selected_model: String::new(),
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
        self.candidate_name = root
            .agent_form_name(&self.name, &self.purpose)
            .unwrap_or_default();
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
    fn refresh_choices(
        &mut self,
        picker: ModelPicker,
        server_picker: ServerPicker,
    ) {
        if let Ok(mut draft) = self.draft.lock() {
            draft.selected_model.clone_from(&picker.explicit);
            if self.picker.effective != picker.effective
                || self.server_picker.effective != server_picker.effective
            {
                draft.edit(&self.root);
            }
        }
        self.picker = picker;
        self.server_picker = server_picker;
    }

    fn view(&self, connected: bool, catalog: &Catalog) -> Option<View> {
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
            models: self.picker.choices.clone(),
            model: if self.picker.unavailable() {
                String::new()
            } else {
                self.picker.effective.clone()
            },
            model_unavailable: self.picker.unavailable(),
            servers: self.server_picker.choices.clone(),
            selected_servers: self.server_picker.effective.clone(),
            candidate_name: draft.candidate_name.clone(),
            name_taken: agent_name_taken(catalog, &draft.candidate_name),
            daily_cap: draft.daily_cap.clone(),
            window_secs: draft.window_secs.clone(),
        })
    }

    pub(crate) fn choose(&mut self, action: Action) {
        let Ok(mut draft) = self.draft.lock() else {
            return;
        };
        match action {
            Action::Model { id } => {
                self.picker.effective.clone_from(&id);
                draft.selected_model = id;
            }
            Action::Cap { value } => draft.daily_cap = value,
            Action::Window { value } => draft.window_secs = value,
            Action::Start {} | Action::Cancel {} | Action::Server { .. } => {
                return;
            }
        }
        draft.edit(&self.root);
    }

    pub(crate) fn start(
        &mut self,
        binding: &Binding,
        connection: &Connection,
        view: &View,
    ) -> Option<Submission> {
        if self.request.is_some()
            || self.owner.package != connection.origin.package
            || !view.admits(binding)
        {
            return None;
        }
        let Ok(mut draft) = self.draft.lock() else {
            return None;
        };
        let id = OperationId::new();
        let name = &view.candidate_name;
        let mut values = BTreeMap::from([
            ("name".into(), json!(name)),
            ("purpose".into(), json!(draft.purpose.trim())),
            ("daily_cap".into(), json!(draft.daily_cap)),
            ("window_secs".into(), json!(draft.window_secs)),
            ("servers".into(), json!(self.server_picker.effective)),
        ]);
        if !self.picker.effective.is_empty() {
            values.insert("model".into(), json!(self.picker.effective));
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
                    .as_str()
                    .is_some_and(|rev| rev == draft.revision.to_string())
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
            draft.candidate_name.clear();
            draft.selected_model.clear();
            draft.selected_servers.clear();
            draft.daily_cap = DEFAULT_CAP.into();
            draft.window_secs = DEFAULT_WINDOW.into();
        }
        self.request = None;
        self.repository = None;
        true
    }
}

fn agent_name_taken(catalog: &Catalog, name: &str) -> bool {
    !name.is_empty()
        && catalog.repos.iter().any(|repo| {
            repo.kind.as_deref() == Some("agent") && repo.name == name
        })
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

    fn can_mount_agent_form(&self) -> bool {
        matches!(&self.window_root, crate::shell::root::ActiveRoot::Installed {
            id, client: Some(_), ..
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
        let owner = (on_form && self.can_mount_agent_form())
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
        let saved = self.agent_form.saved.get(&owner).cloned();
        let (explicit, selected_servers) = self
            .agent_form
            .mounted
            .as_ref()
            .and_then(|form| {
                form.draft.lock().ok().map(|draft| {
                    (
                        draft.selected_model.clone(),
                        draft.selected_servers.clone(),
                    )
                })
            })
            .or_else(|| {
                saved
                    .as_ref()
                    .map(|draft| (draft.model.clone(), draft.servers.clone()))
            })
            .unwrap_or_default();
        let (picker, server_picker, seed_purpose) =
            self.with_workspace(|workspace| {
                let catalog = &workspace.synced.catalog;
                let default_model =
                    catalog.plugin_data.get("heiko-agents").and_then(
                        |overview| overview.json()["default_model"].as_str(),
                    );
                let picker = ModelPicker::new(
                    &catalog.models,
                    &catalog.agent,
                    default_model,
                    &explicit,
                );
                let server_picker =
                    ServerPicker::new(catalog, &selected_servers);
                let key = heiko_ui_plugin::tree::draft_key("new-agent-purpose");
                let seed_purpose = workspace
                    .synced
                    .ui_state
                    .get("heiko-agents", &key)
                    .and_then(Value::as_str)
                    .unwrap_or_default()
                    .to_owned();
                (picker, server_picker, seed_purpose)
            });
        if let Some(form) = self.agent_form.mounted.as_mut() {
            form.refresh_choices(picker, server_picker);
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
        ) else {
            return;
        };
        if let Some(saved) = saved {
            draft.selected_servers = saved.servers;
            draft.daily_cap = saved.cap;
            draft.window_secs = saved.window;
        }
        draft.selected_model.clone_from(&picker.explicit);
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
            picker,
            server_picker,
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
        let connected =
            self.agent_form
                .connection
                .as_ref()
                .is_some_and(|connection| {
                    connection.origin.package == form.owner.package
                });
        self.with_workspace(|workspace| {
            form.view(connected, &workspace.synced.catalog)
        })
    }

    pub(super) fn apply_agent_form(&mut self, binding: Binding) {
        let Some(package) = self
            .agent_form
            .mounted
            .as_ref()
            .map(|form| &form.owner.package)
        else {
            return;
        };
        let Some(view) = self.agent_form_view(package) else {
            return;
        };
        if !view.admits(&binding) {
            return;
        }
        let form = self.agent_form.mounted.as_mut().expect("live agent form");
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
                if let Some(request) = form.start(&binding, connection, &view) {
                    self.agent_form.submitted.push(request);
                }
            }
            Action::Server { name } => {
                if form.draft.lock().is_ok_and(|mut draft| {
                    form.server_picker
                        .toggle(&mut draft.selected_servers, name.clone())
                }) {
                    self.sync_agent_form();
                }
            }
            _ => form.choose(binding.action),
        }
    }

    pub fn take_agent_form_submissions(&mut self) -> Vec<Submission> {
        std::mem::take(&mut self.agent_form.submitted)
    }

    fn agent_form_is_mounted(&self, mount: MountId) -> bool {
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

#[cfg(test)]
mod tests {
    use heiko_ui_client::{ContributionId, PackageId};
    use heiko_ui_client_luau::Program;
    use heiko_ui_plugin::PluginValue;
    use heiko_ui_state::{
        catalog::Repo,
        models::{Effort, ModelChoice, ModelOption},
    };

    use super::*;

    #[test]
    fn client_agent_form_server_selection_expires_a_start_when_the_effective_set_changes()
     {
        let package =
            PackageId::new(heiko_ui_client::agent_form::BUNDLED_PACKAGE);
        let root = Root::load(Program::v1(package.clone(), [
            ("client".into(), r#"local ui = require("heiko").ui; return ui.root { id = "window", render = function() return ui.text("New agent") end }"#.into()),
            ("ui-kit".into(), include_str!("../../../../client/default/src/ui-kit.luau").into()),
            ("new-agent-state".into(), include_str!("../../../../client/default/src/new-agent-state.luau").into()),
            ("new-agent-form".into(), include_str!("../../../../client/default/src/new-agent-form.luau").into()),
        ].into()), "client".into()).unwrap();
        let catalog = |names: &[(&str, bool)]| {
            Catalog {
            plugin_data: [("heiko-mcp".into(), PluginValue::from_json(json!({
                "servers": names.iter().map(|(name, enabled)| json!({ "name": name, "enabled": enabled })).collect::<Vec<_>>()
            })))].into(),
            ..Catalog::default()
        }
        };
        let enabled = catalog(&[("files", true), ("calendar", true)]);
        let reordered = catalog(&[("calendar", true), ("files", true)]);
        let disabled = catalog(&[("files", false), ("calendar", true)]);
        let mut draft = Draft::new(
            &root,
            "window-one".into(),
            String::new(),
            "Check service status".into(),
        )
        .unwrap();
        draft.selected_servers.insert("files".into());
        let selected = draft.selected_servers.clone();
        let picker = ModelPicker::new(&Models::default(), "coder", None, "");
        let mut mounted = Mounted {
            owner: Owner {
                window: 1,
                surface: "new-agent".into(),
                package,
                contribution: ContributionId::new("window"),
                project: Some("work".into()),
            },
            mount: MountId::allocate().unwrap(),
            root,
            draft: Arc::new(Mutex::new(draft)),
            request: None,
            repository: None,
            interrupted_chat: false,
            picker: picker.clone(),
            server_picker: ServerPicker::new(&enabled, &selected),
        };
        let before = mounted.view(true, &enabled).unwrap();
        let start = before.bind(Action::Start {}).unwrap();
        let toggle = before
            .bind(Action::Server {
                name: "files".into(),
            })
            .unwrap();

        mounted.refresh_choices(
            picker.clone(),
            ServerPicker::new(&reordered, &selected),
        );
        let after_reorder = mounted.view(true, &reordered).unwrap();
        assert!(after_reorder.admits(&start) && after_reorder.admits(&toggle));

        mounted.refresh_choices(
            picker.clone(),
            ServerPicker::new(&disabled, &selected),
        );
        let after_disable = mounted.view(true, &disabled).unwrap();
        assert!(
            !after_disable.admits(&start) && !after_disable.admits(&toggle)
        );
        let next = after_disable.bind(Action::Start {}).unwrap();
        assert!(after_disable.selected_servers.is_empty());

        mounted.refresh_choices(picker, ServerPicker::new(&enabled, &selected));
        let after_restore = mounted.view(true, &enabled).unwrap();
        assert!(!after_restore.admits(&start) && !after_restore.admits(&next));
        assert_eq!(after_restore.selected_servers, selected);
        assert_eq!(mounted.draft.lock().unwrap().selected_servers, selected);
    }

    fn option(id: String) -> ModelOption {
        ModelOption {
            id,
            name: None,
            context: 200_000,
            reasoning: false,
            speeds: Vec::new(),
            efforts: Vec::new(),
            provider: "fixture".into(),
            provider_label: "Fixture".into(),
            tier: None,
        }
    }

    #[test]
    fn client_agent_form_rechecks_a_retained_start_binding_against_all_names() {
        let mut view = View {
            instance: "instance".into(),
            revision: "1".into(),
            phase: Phase::Editing,
            connected: true,
            name: String::new(),
            purpose: "zzz owner".into(),
            candidate_name: "zzz-owner".into(),
            name_taken: false,
            models: Vec::new(),
            model: String::new(),
            model_unavailable: false,
            servers: Vec::new(),
            selected_servers: BTreeSet::new(),
            daily_cap: DEFAULT_CAP.into(),
            window_secs: DEFAULT_WINDOW.into(),
        };
        let binding = view.bind(Action::Start {}).unwrap();
        let candidate = view.candidate_name.clone();
        let agent = |name| {
            let mut repo = Repo::new(name, "");
            repo.kind = Some("agent".into());
            repo
        };
        for count in [255, 256, 257, 258, 512] {
            for at in [0, count / 2, count - 1] {
                let mut catalog = Catalog {
                    repos: (0..count)
                        .map(|i| agent(format!("review-{i}")))
                        .collect(),
                    ..Catalog::default()
                };
                // A normal repository with this name does not take an agent name.
                catalog.repos.push(Repo::new(candidate.clone(), ""));
                let mut names = (0..count)
                    .map(|i| format!("review-{i}"))
                    .collect::<BTreeSet<_>>();
                for step in 0..6 {
                    match step {
                        1 => {
                            catalog.repos.insert(at, agent(candidate.clone()));
                            names.insert(candidate.clone());
                        }
                        2 => {
                            catalog.repos.insert(0, agent("aaa-extra".into()));
                            names.insert("aaa-extra".into());
                            catalog.repos.reverse();
                        }
                        3 => {
                            catalog
                                .repos
                                .iter_mut()
                                .find(|repo| {
                                    repo.kind.as_deref() == Some("agent")
                                        && repo.name == candidate
                                })
                                .unwrap()
                                .name = "renamed".into();
                            names.remove(&candidate);
                            names.insert("renamed".into());
                        }
                        4 => {
                            catalog.repos.push(agent(candidate.clone()));
                            names.insert(candidate.clone());
                        }
                        5 => {
                            catalog.repos.retain(|repo| {
                                repo.kind.as_deref() != Some("agent")
                                    || repo.name != candidate
                            });
                            names.remove(&candidate);
                        }
                        _ => {}
                    }
                    view.name_taken = agent_name_taken(&catalog, &candidate);
                    assert_eq!(
                        view.name_taken,
                        names.contains(&candidate),
                        "count={count} at={at} step={step}"
                    );
                    assert_eq!(
                        view.admits(&binding),
                        !names.contains(&candidate)
                    );
                }
            }
        }
    }

    #[test]
    fn client_agent_form_projects_selection_from_the_full_inventory() {
        let mut empty = Models::default();
        empty
            .settings
            .set_default("coder", ModelChoice::new("removed", Effort::Medium));
        let picker =
            ModelPicker::new(&empty, "coder", Some("removed"), "removed");
        assert!(picker.choices.is_empty() && picker.effective.is_empty());
        assert!(!picker.unavailable());

        for count in [1, 47, 48, 49, 50, 64] {
            for target in [
                "q".repeat(99),
                "é".repeat(50),
                "é".repeat(50) + "q",
                "é".repeat(60),
            ] {
                for slot in [0, count / 2, count - 1] {
                    let mut models = Models {
                        options: (0..count)
                            .map(|index| {
                                option(if index == slot {
                                    target.clone()
                                } else {
                                    format!("sample-{index}")
                                })
                            })
                            .collect(),
                        ..Models::default()
                    };
                    models.settings.set_default(
                        "coder",
                        ModelChoice::new(&target, Effort::Medium),
                    );
                    let saved = ModelPicker::new(&models, "coder", None, "");
                    let explicit =
                        ModelPicker::new(&models, "coder", None, &target);
                    models.settings.set_default(
                        "coder",
                        ModelChoice::new("removed", Effort::Medium),
                    );
                    let overview =
                        ModelPicker::new(&models, "coder", Some(&target), "");
                    for picker in [saved, explicit, overview] {
                        assert_eq!(picker.effective, target);
                        assert_eq!(
                            picker.choices.len(),
                            count.min(MODEL_CHOICES)
                        );
                        assert_eq!(
                            picker
                                .choices
                                .iter()
                                .filter(|id| **id == target)
                                .count(),
                            1
                        );
                    }
                    models.options.push(option(target.clone()));
                    let duplicate =
                        ModelPicker::new(&models, "coder", None, &target);
                    assert_eq!(
                        duplicate
                            .choices
                            .iter()
                            .filter(|id| **id == target)
                            .count(),
                        1
                    );
                    models.options.retain(|entry| entry.id != target);
                    let removed = ModelPicker::new(
                        &models,
                        "coder",
                        Some(&target),
                        &target,
                    );
                    assert!(removed.explicit.is_empty());
                    assert_eq!(
                        removed.effective,
                        models.options.first().map_or("", |first| &first.id)
                    );
                }
            }
        }
        let too_long = "é".repeat(MODEL_LABEL_BYTES / 2 + 1);
        let models = Models {
            options: vec![
                option(too_long.clone()),
                option("alternative".into()),
            ],
            ..Default::default()
        };
        let picker = ModelPicker::new(&models, "coder", None, "");
        assert_eq!(picker.effective, too_long);
        assert!(picker.unavailable());
        assert_eq!(picker.choices, ["alternative"]);
    }
}

//! Drives the bundled issue editor and holds real provider replies for scheduling.

use std::{collections::BTreeMap, sync::Arc};

use heiko_crdt::dot::ReplicaId;
use heiko_luau_plugins_host::{
    built_in,
    registry::{Registry, client_authority::Policy},
    store::Stores,
};
use heiko_ui_client::{
    ContributionId,
    PackageId,
    RecordId,
    operation::{OperationId, Outcome},
    read::{FieldValue, Page, ReadState},
};
use heiko_ui_plugin::{
    PluginValue,
    ProjectCtx,
    client_services::{
        Error as ClientError,
        INSTALLED_PRINCIPAL,
        Origin,
        Port,
        Read,
        Submission as Admission,
    },
};
use heiko_ui_rune::{
    RuneScreenRunner,
    RuneShellState,
    shell::{
        IssueFormConnection,
        client_page::{CommandReport, Submission},
    },
};
use heiko_ui_state::{
    catalog::{Catalog, Project},
    client_edit_sessions::Open,
    client_fields::Scope,
    route::Route,
    update::HostUpdate,
    workspace::headless::HeadlessWorkspace,
};
use serde_json::{Value, json};

use super::{RuneSession, ScreenProfile, ScreenRoot, client_graph};

mod sheet;

const PROVIDER: &str = "heiko-issues";
const PROJECTS: [&str; 2] = ["edit-work", "edit-home"];

pub(super) struct Fixture {
    runtime: tokio::runtime::Runtime,
    registry: Registry,
    operations: BTreeMap<OperationId, (Submission, Option<Outcome>)>,
    isolated: Option<Isolated>,
    _dir: tempfile::TempDir,
}

struct Isolated {
    active: String,
    windows: BTreeMap<String, RuneScreenRunner>,
    cached: Page,
}

impl Fixture {
    fn new() -> Result<Self, String> {
        let dir = tempfile::tempdir().map_err(error)?;
        let runtime = tokio::runtime::Builder::new_multi_thread()
            .worker_threads(1)
            .enable_all()
            .build()
            .map_err(error)?;
        let issues = runtime
            .block_on(built_in::loaded())?
            .into_iter()
            .find(|package| package.declaration.name == PROVIDER)
            .ok_or("bundled Issues provider is unavailable")?;
        let registry = Registry::at(
            dir.path().join("plugins"),
            dir.path().join("allowed.json"),
            || {},
        )
        .with_built_in(vec![issues])
        .with_stores(Arc::new(Stores::at(dir.path().join("store"))));
        registry.lists_projects(&PROJECTS.map(|name| ProjectCtx {
            id: name.into(),
            name: name.into(),
            repos: Vec::new(),
        }));
        runtime.block_on(async {
            registry.load_built_in().await;
            for project in PROJECTS {
                let store = registry.stores().of(PROVIDER, project).await?;
                let mut session = store.session().await;
                session.put("rev", json!(7));
                for id in ["42", "A", "B"] {
                    session.put(&format!("issue/{id}"), json!({
                        "id": id, "type": "task", "column": "ready", "priority": 2,
                        "title": format!("{project} title {id}"), "description": format!("{project} description {id}"),
                        "created": 10, "updated": 11, "labels": [], "links": [],
                    }));
                }
                session.commit().await?;
            }
            Ok::<_, String>(())
        })?;
        Ok(Self {
            runtime,
            registry,
            operations: BTreeMap::new(),
            isolated: None,
            _dir: dir,
        })
    }

    fn port(&self) -> Port {
        self.registry.client_service_port()
    }

    fn connection(&self) -> Result<IssueFormConnection, String> {
        Ok(IssueFormConnection {
            origin: Origin {
                host: "issue-form-fixture".into(),
                principal: INSTALLED_PRINCIPAL.into(),
                package: PackageId::new(
                    heiko_ui_client::agent_form::BUNDLED_PACKAGE,
                ),
            },
            pin: self
                .port()
                .bundled_issue_edit_pin()
                .ok_or("issue edit pin unavailable")?,
        })
    }

    fn catalog(
        &self,
        current: &heiko_ui_state::catalog::Catalog,
        reversed: bool,
    ) -> heiko_ui_state::catalog::Catalog {
        let mut catalog = current.clone();
        catalog
            .projects
            .retain(|project| !PROJECTS.contains(&project.id.as_str()));
        for project in PROJECTS {
            let mut entry = Project::new(project, project, []);
            let mut data =
                self.runtime.block_on(self.registry.project_data(project));
            if reversed
                && let Some(rows) = data
                    .0
                    .get_mut(PROVIDER)
                    .and_then(|data| data.get_mut("issues"))
                    .and_then(|book| book.get_mut("issues"))
                    .and_then(Value::as_array_mut)
            {
                rows.reverse();
            }
            entry.plugins.insert(
                heiko_luau_plugins::NAME.into(),
                PluginValue::typed(data),
            );
            catalog.projects.push(entry);
        }
        catalog
    }

    fn apply(&mut self, id: OperationId) -> Result<Outcome, String> {
        let (request, outcome) =
            self.operations.get(&id).ok_or("unknown issue save")?;
        if let Some(outcome) = outcome {
            return Ok(outcome.clone());
        }
        let port = self.port();
        let outcome = self.runtime.block_on(async {
            match port
                .submit_installed(
                    request.origin.clone(),
                    request.operation.clone(),
                )
                .await
                .map_err(error)?
            {
                Admission::Accepted(execute) => execute.await.map_err(error),
                Admission::Refused(outcome) => Ok(outcome),
            }
        })?;
        self.operations
            .get_mut(&id)
            .expect("saved fixture operation")
            .1 = Some(outcome.clone());
        Ok(outcome)
    }

    fn cached_issue(&self, project: &str, issue: &str) -> Result<Page, String> {
        let connection = self.connection()?;
        let read = Read {
            pin: connection.pin,
            project: project.into(),
            method: "read".into(),
            arguments: [("id".into(), FieldValue::String(issue.into()))].into(),
            cursor: None,
        };
        self.runtime
            .block_on(self.port().read_installed(connection.origin, read))
            .map_err(error)
    }

    fn independent_drafts(
        &self,
        project: &str,
        issue: &str,
    ) -> Result<Vec<HostUpdate>, String> {
        let connection = self.connection()?;
        let page = self.cached_issue(project, issue)?;
        let row = page
            .rows()
            .first()
            .ok_or("missing issue for independent drafts")?;
        let mut updates = Vec::new();
        for replica in [31, 32] {
            let mut workspace =
                HeadlessWorkspace::new(ReplicaId::from_bytes([replica; 16]));
            workspace.apply(
                &HostUpdate::catalog(Catalog {
                    projects: vec![Project::new(project, project, [])],
                    ..Default::default()
                }),
                1,
            );
            workspace.select_project(&project.into());
            let (opened, _) = workspace
                .open_client_edit_session(
                    Scope {
                        host: connection.origin.host.clone(),
                        schema: connection.pin.fingerprint.clone(),
                        workflow: "heiko-issues.issue_edit/edit".into(),
                        project: project.into(),
                        entity: RecordId::new(issue),
                        edit_session: None,
                    },
                    row.reference.revision.clone(),
                    &BTreeMap::from([
                        ("title".into(), format!("Independent {replica}")),
                        (
                            "description".into(),
                            format!("Description {replica}"),
                        ),
                    ]),
                    2,
                )
                .map_err(error)?;
            let Open::Created { delta, .. } = opened else {
                return Err(
                    "fixture did not open an independent edit session".into()
                );
            };
            updates.push(HostUpdate::ClassADelta(delta));
        }
        Ok(updates)
    }

    fn overwrite(&self, project: &str, issue: &str) -> Result<(), String> {
        self.runtime.block_on(async {
            let store = self.registry.stores().of(PROVIDER, project).await?;
            let mut session = store.session().await;
            let key = format!("issue/{issue}");
            let mut row = session.get(&key).await?.ok_or("missing issue")?;
            row["title"] = json!("Another editor's title");
            session.put(&key, row);
            let revision = session
                .get("rev")
                .await?
                .and_then(|value| value.as_u64())
                .ok_or("missing revision")?;
            session.put("rev", json!(revision + 1));
            session.commit().await.map_err(error)
        })
    }
}

impl RuneSession {
    pub(super) fn handle_issue_form(
        &mut self,
        args: &Value,
    ) -> Result<Value, String> {
        let action = required(args, "action")?;
        let mut response = Value::Null;
        match action {
            "init" => {
                let fixture = Fixture::new()?;
                ScreenProfile {
                    platform: self.profile.platform,
                    root: ScreenRoot::Packaged(client_graph::packaged()?),
                }
                .activate(self.runner.state_mut())?;
                self.runner
                    .state_mut()
                    .connect_issue_form(Some(fixture.connection()?));
                self.issue_form = Some(fixture);
            }
            _ => {
                let fixture = self
                    .issue_form
                    .as_mut()
                    .ok_or("issue editor fixture is inactive")?;
                match action {
                    "isolate" => {
                        let name = required(args, "window")?;
                        let replica = match name {
                            "first" => 51,
                            "second" => 52,
                            "main" => 0,
                            _ => {
                                return Err(
                                    "unknown isolated issue window".into()
                                );
                            }
                        };
                        let connection = fixture.connection()?;
                        if fixture.isolated.is_none() {
                            fixture.isolated = Some(Isolated {
                                active: "main".into(),
                                windows: BTreeMap::new(),
                                cached: fixture
                                    .cached_issue("edit-work", "42")?,
                            });
                        }
                        let isolated = fixture
                            .isolated
                            .as_mut()
                            .expect("issue windows initialized");
                        if isolated.active != name {
                            let next = if let Some(window) =
                                isolated.windows.remove(name)
                            {
                                window
                            } else {
                                let mut workspace = HeadlessWorkspace::new(
                                    ReplicaId::from_bytes([replica; 16]),
                                );
                                let catalog =
                                    self.runner.state().with_workspace(
                                        |source| source.synced.catalog.clone(),
                                    );
                                workspace
                                    .apply(&HostUpdate::catalog(catalog), 1);
                                let mut state = RuneShellState::from_workspace(
                                    workspace, self.width,
                                );
                                state.window_size = (self.width, self.height);
                                ScreenProfile {
                                    platform: self.profile.platform,
                                    root: ScreenRoot::Packaged(
                                        client_graph::packaged()?,
                                    ),
                                }
                                .activate(&mut state)?;
                                state.connect_issue_form(Some(connection));
                                RuneScreenRunner::new(
                                    state,
                                    (self.width, self.height),
                                )
                            };
                            let previous =
                                std::mem::replace(&mut self.runner, next);
                            let old = std::mem::replace(
                                &mut isolated.active,
                                name.to_owned(),
                            );
                            isolated.windows.insert(old, previous);
                            self.pairing_events_seen = 0;
                            self.typed_pairing = None;
                        }
                    }
                    "merge" => {
                        let isolated = fixture
                            .isolated
                            .as_ref()
                            .filter(|windows| windows.active == "main")
                            .ok_or("select the receiving issue window first")?;
                        for source in isolated.windows.values() {
                            let delta =
                                source.state().with_workspace(|workspace| {
                                    workspace.synced.crdt.clone()
                                });
                            self.runner.state_mut().apply_host_update(
                                &HostUpdate::ClassADelta(Box::new(delta)),
                                3,
                            );
                        }
                    }
                    "layout" => {
                        let mut connection = fixture.connection()?;
                        let root = match required(args, "name")? {
                            "inline" => {
                                ScreenRoot::Packaged(client_graph::packaged()?)
                            }
                            variant @ ("sheet" | "private") => {
                                let installed =
                                    fixture.sheet(variant == "private")?;
                                if installed.pins.get("issues")
                                    != Some(&connection.pin)
                                {
                                    return Err("the independent package resolved a different Issues contract".into());
                                }
                                connection.origin.package = installed
                                    .archive
                                    .metadata()
                                    .package
                                    .clone();
                                ScreenRoot::Archive {
                                    verified: installed.archive,
                                    contribution: ContributionId::new("window"),
                                }
                            }
                            _ => {
                                return Err(
                                    "unknown fixture issue layout".into()
                                );
                            }
                        };
                        ScreenProfile {
                            platform: self.profile.platform,
                            root,
                        }
                        .activate(self.runner.state_mut())?;
                        self.runner
                            .state_mut()
                            .connect_issue_form(Some(connection));
                    }
                    "go" | "reorder" => {
                        let state = self.runner.state_mut();
                        let catalog = state.with_workspace(|workspace| {
                            fixture.catalog(
                                &workspace.synced.catalog,
                                action == "reorder",
                            )
                        });
                        state.apply_host_update(
                            &HostUpdate::catalog(catalog),
                            0,
                        );
                        if action == "go" {
                            let project = required(args, "project")?;
                            if !PROJECTS.contains(&project) {
                                return Err(
                                    "unknown issue fixture project".into()
                                );
                            }
                            let issue = required(args, "issue")?.to_owned();
                            state.update_workspace(|workspace| {
                                ((), workspace.select_project(&project.into()))
                            });
                            state.navigate_workspace(Route::Issue { issue });
                        }
                    }
                    "refresh" => {
                        let state = self.runner.state_mut();
                        let (_, (mount, origin, read)) = state
                            .active_desktop_client_read()
                            .ok_or("no active issue read")?;
                        let loaded = if let Some(isolated) = fixture
                            .isolated
                            .as_ref()
                            .filter(|windows| windows.active != "main")
                        {
                            ReadState::Ready(isolated.cached.clone())
                        } else {
                            match fixture.runtime.block_on(
                                fixture.port().read_installed(origin, read),
                            ) {
                                Ok(page) => ReadState::Ready(page),
                                Err(ClientError::Denied) => ReadState::Denied,
                                Err(problem) => return Err(error(problem)),
                            }
                        };
                        response =
                            json!(state.apply_issue_form_read(mount, &loaded));
                    }
                    "independent" => {
                        for update in fixture.independent_drafts(
                            required(args, "project")?,
                            required(args, "issue")?,
                        )? {
                            self.runner
                                .state_mut()
                                .apply_host_update(&update, 3);
                        }
                    }
                    "overwrite" => fixture.overwrite(
                        required(args, "project")?,
                        required(args, "issue")?,
                    )?,
                    "deny" => {
                        fixture.registry.set_client_service_policy(Policy {
                            projects: [(
                                INSTALLED_PRINCIPAL.into(),
                                ["edit-home".into()].into(),
                            )]
                            .into(),
                            ..Default::default()
                        })
                    }
                    "field" => {
                        let found = required(args, "label")?;
                        let key = self
                            .runner
                            .elements()
                            .into_iter()
                            .find(|element| {
                                !element.exiting
                                    && element.role == "textbox"
                                    && element.label.as_deref() == Some(found)
                            })
                            .and_then(|element| element.key)
                            .ok_or("issue text field is missing")?;
                        return Ok(json!(key));
                    }
                    "take" => {
                        let requests = self
                            .runner
                            .state_mut()
                            .take_client_submissions()
                            .into_iter()
                            .map(|request| {
                                let frozen = request.operation.request();
                                let id = frozen.id;
                                let value = json!(frozen);
                                fixture.operations.insert(id, (request, None));
                                value
                            })
                            .collect::<Vec<_>>();
                        response = json!(requests);
                    }
                    "ack" | "apply" | "refused" | "reject" | "reply"
                    | "unknown" => {
                        let id: OperationId =
                            serde_json::from_value(args["id"].clone())
                                .map_err(error)?;
                        if action == "apply" {
                            response = json!(fixture.apply(id)?);
                        } else {
                            let (request, outcome) = fixture
                                .operations
                                .get(&id)
                                .ok_or("unknown issue save")?;
                            let report = match action {
                                "ack" => CommandReport::Admitted,
                                "refused" => CommandReport::Refused,
                                "reject" => {
                                    CommandReport::Outcome(Outcome::Invalid)
                                }
                                "unknown" => CommandReport::Unknown,
                                _ => CommandReport::Outcome(
                                    outcome.clone().ok_or(
                                        "issue save has no provider result",
                                    )?,
                                ),
                            };
                            response = json!(
                                self.runner
                                    .state_mut()
                                    .report_issue_form_command(
                                        &request.key(),
                                        &report
                                    )
                            );
                        }
                    }
                    "stored" => {
                        let project = required(args, "project")?;
                        let issue = required(args, "issue")?;
                        response = fixture
                            .runtime
                            .block_on(async {
                                let store = fixture
                                    .registry
                                    .stores()
                                    .of(PROVIDER, project)
                                    .await?;
                                let session = store.session().await;
                                session.get(&format!("issue/{issue}")).await
                            })?
                            .unwrap_or(Value::Null);
                    }
                    _ => {
                        return Err(format!(
                            "unknown issue editor action {action}"
                        ));
                    }
                }
            }
        }
        self.settle();
        Ok(response)
    }
}

fn required<'a>(args: &'a Value, key: &str) -> Result<&'a str, String> {
    args[key]
        .as_str()
        .ok_or_else(|| format!("the issue editor fixture requires {key}"))
}

fn error(error: impl std::fmt::Debug) -> String {
    format!("{error:?}")
}

//! Scoped reads of native workspace data for client presentation.

use std::{collections::BTreeMap, sync::LazyLock};

use heiko_crdt::canonical::{hash_value, hex_encode};
use heiko_ui_client::{
    PackageId,
    RecordId,
    Revision,
    binding::MountId,
    contract::{FieldType, Query, QueryResult},
    read::{FieldValue, Page, QueryKey, QueryScope, RawPage, RawRecord},
    run_header::{Header, QUERY, Read, SERVICE, VERSION},
};

use crate::{
    client_navigation::public_status,
    client_reads::{Changes, Notice, Reply, Ticket},
    workspace::headless::HeadlessWorkspace,
};

const PROVIDER: &str = "heiko-native";
const MAX_TITLE_BYTES: usize = 8192;

static HEADER_FIELDS: LazyLock<BTreeMap<String, FieldType>> =
    LazyLock::new(|| {
        ["project", "title", "status"]
            .into_iter()
            .map(|name| (name.to_owned(), FieldType::String))
            .collect()
    });

/// Authenticated identity held by the native consumer. It is never sent to Luau.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Authority {
    pub host: String,
    pub principal: String,
}

impl Authority {
    fn valid(&self) -> bool {
        [&self.host, &self.principal].into_iter().all(|value| {
            !value.is_empty()
                && value.len() <= 1024
                && value.trim() == value
                && !value.chars().any(char::is_control)
        })
    }
}

impl HeadlessWorkspace {
    fn run_header_target(&self) -> Option<(String, &heiko_agent::tool::RunId)> {
        let run = self.route().run()?;
        let project = self.active_project_id()?.0;
        (!project.is_empty()).then_some((project, run))
    }

    fn run_header_query(&self, authority: &Authority) -> Option<QueryKey> {
        let (project, id) = self.run_header_target()?;
        if !authority.valid() {
            return None;
        }
        Some(QueryKey {
            scope: QueryScope {
                host: authority.host.clone(),
                principal: authority.principal.clone(),
                provider: PackageId::new(PROVIDER),
                service: SERVICE.to_owned(),
                project,
                version: VERSION,
                query: QUERY.to_owned(),
                arguments: [(
                    "id".to_owned(),
                    FieldValue::String(id.0.to_string()),
                )]
                .into(),
            },
            cursor: None,
        })
    }

    fn project_run_header(&self) -> Option<Header> {
        let (project, id) = self.run_header_target()?;
        let run = self.synced.runs.iter().find(|run| &run.id == id)?;
        if self.project_of(run).as_str() != project
            || run.title.len() > MAX_TITLE_BYTES
        {
            return None;
        }
        let status = public_status(run);
        let id = id.0.as_ref();
        let revision =
            hash_value(&(VERSION.get(), &project, id, &run.title, status))
                .expect("run header is serializable");
        Some(Header {
            project,
            id: id.to_owned(),
            title: run.title.clone(),
            status,
            revision: Revision::new(hex_encode(&revision)),
        })
    }

    /// Captures only selected header fields under the workspace lock.
    /// The result can be passed to a view after releasing the lock.
    pub fn client_run_header(&self, fresh: bool) -> Option<Read> {
        self.run_header_target()?;
        Some(match self.project_run_header() {
            Some(header) if fresh => Read::Ready { header },
            Some(header) => Read::Stale { header },
            None => Read::Unavailable,
        })
    }
}

impl HeadlessWorkspace {
    /// Captures the same filter targets used by the combined diff screen.
    pub fn client_repository_filter(
        &self,
    ) -> Option<heiko_ui_client::workspace_filter::View> {
        use crate::{project_workspace::ProjectWorkspaceSurface, route::Route};

        if !matches!(self.route(), Route::Workspace) {
            return None;
        }
        let project = self.active_project_id()?;
        let snapshot = self.project_workspace(&project)?;
        if snapshot.surface() != ProjectWorkspaceSurface::CombinedDiff
            || !(2..=128).contains(&snapshot.repo_names.len())
            || snapshot.repo_names.iter().any(|name| {
                name.trim().is_empty()
                    || name.len() > 1024
                    || name.chars().any(char::is_control)
            })
        {
            return None;
        }
        let selected = self
            .project_workspace_view(&project)
            .and_then(|view| view.repo_filter.as_ref())
            .filter(|filter| snapshot.repo_names.contains(filter))
            .cloned();
        Some(heiko_ui_client::workspace_filter::View {
            project: project.0,
            revision: snapshot.revision.to_string(),
            repositories: snapshot.repo_names.clone(),
            selected,
        })
    }

    pub fn accepts_client_repository_filter(
        &self,
        action: &heiko_ui_client::workspace_filter::SelectRepository,
    ) -> bool {
        self.client_repository_filter()
            .and_then(|view| view.select(action.repository.clone()))
            .as_ref()
            == Some(action)
    }

    /// Applies the local filter through the legacy control's native reducer.
    pub fn set_client_repository_filter(
        &mut self,
        action: &heiko_ui_client::workspace_filter::SelectRepository,
    ) -> Option<Vec<crate::WorkspaceEvent>> {
        if !self.accepts_client_repository_filter(action) {
            return None;
        }
        Some(self.project_workspace_intent(
            action.project.as_str().into(),
            crate::project_workspace::ProjectWorkspaceIntent::SetRepoFilter(
                action.repository.clone(),
            ),
        ))
    }
}

impl HeadlessWorkspace {
    pub fn client_workspace_terminal(
        &self,
    ) -> Option<heiko_ui_client::workspace_terminal::View> {
        use crate::{project_workspace::ProjectWorkspaceSurface, route::Route};

        if !matches!(self.route(), Route::Workspace) {
            return None;
        }
        let project = self.active_project_id()?;
        let snapshot = self.project_workspace(&project)?;
        if !matches!(
            snapshot.surface(),
            ProjectWorkspaceSurface::CombinedDiff
                | ProjectWorkspaceSurface::YourChanges
        ) || snapshot.repo_names.is_empty()
            || snapshot.repo_names.len() > 128
            || snapshot.repo_names.iter().any(|name| {
                name.trim().is_empty()
                    || name.len() > 1024
                    || name.chars().any(char::is_control)
            })
        {
            return None;
        }
        let picker_open = snapshot.repo_names.len() > 1
            && self
                .project_workspace_view(&project)
                .is_some_and(|view| view.terminal_picker_open);
        Some(heiko_ui_client::workspace_terminal::View {
            project: project.0,
            revision: snapshot.revision.to_string(),
            repositories: snapshot.repo_names.clone(),
            picker_open,
        })
    }

    fn terminal_intent(
        &self,
        terminal: &heiko_ui_client::workspace_terminal::Terminal,
    ) -> Option<crate::project_workspace::ProjectWorkspaceIntent> {
        use heiko_ui_client::workspace_terminal::Action;

        use crate::project_workspace::ProjectWorkspaceIntent;

        let view = self.client_workspace_terminal()?;
        if view.bind(terminal.action.clone()).as_ref() != Some(terminal) {
            return None;
        }
        Some(match &terminal.action {
            Action::Open {} if view.repositories.len() > 1 => {
                ProjectWorkspaceIntent::ToggleTerminalPicker
            }
            Action::Open {} => {
                ProjectWorkspaceIntent::ClickOpenTerminal { repo: None }
            }
            Action::Cancel {} => ProjectWorkspaceIntent::CloseTerminalPicker,
            Action::Launch { repository } => {
                ProjectWorkspaceIntent::ClickOpenTerminal {
                    repo: repository.clone(),
                }
            }
        })
    }

    pub fn accepts_client_workspace_terminal(
        &self,
        terminal: &heiko_ui_client::workspace_terminal::Terminal,
    ) -> bool {
        self.terminal_intent(terminal).is_some()
    }

    pub fn dispatch_client_workspace_terminal(
        &mut self,
        terminal: &heiko_ui_client::workspace_terminal::Terminal,
    ) -> Option<Vec<crate::WorkspaceEvent>> {
        let intent = self.terminal_intent(terminal)?;
        Some(
            self.project_workspace_intent(
                terminal.project.as_str().into(),
                intent,
            ),
        )
    }
}

#[derive(PartialEq, Eq)]
struct Selection {
    key: QueryKey,
    revision: Option<Revision>,
    fresh: bool,
}

/// Keeps one mount's selected singleton on the usual subscription lifecycle.
pub struct HeaderMount {
    mount: MountId,
    selection: Option<Selection>,
}

pub struct Captured {
    ticket: Ticket,
    revision: Option<Revision>,
    fresh: bool,
    reply: Reply,
}

impl HeaderMount {
    pub fn new(mount: MountId) -> Self {
        Self {
            mount,
            selection: None,
        }
    }

    /// Call after committing navigation or replica changes. Notifications and
    /// fetch tickets are owned and can outlive the workspace lock.
    pub fn select(
        &mut self,
        workspace: &mut HeadlessWorkspace,
        authority: &Authority,
        fresh: bool,
    ) -> Changes {
        let next = workspace.run_header_query(authority).map(|key| Selection {
            key,
            revision: workspace
                .project_run_header()
                .map(|header| header.revision),
            fresh,
        });
        let previous = std::mem::replace(&mut self.selection, next);
        match (&self.selection, previous) {
            (Some(next), Some(previous)) if *next == previous => {
                Changes::default()
            }
            (Some(next), Some(previous)) if next.key == previous.key => {
                workspace.client_reads.refresh(&next.key)
            }
            (next, _) => workspace.client_reads.select(
                self.mount,
                next.as_ref().map(|selection| selection.key.clone()),
            ),
        }
    }

    /// Validates the exact native identity and produces one immutable page.
    pub fn capture(
        &self,
        workspace: &HeadlessWorkspace,
        authority: &Authority,
        ticket: &Ticket,
    ) -> Option<Captured> {
        let selection = self.selection.as_ref()?;
        if selection.key != ticket.key
            || workspace.run_header_query(authority).as_ref()
                != Some(&ticket.key)
        {
            return None;
        }
        let header = workspace.project_run_header();
        let revision = header.as_ref().map(|header| header.revision.clone());
        if revision != selection.revision {
            return None;
        }
        let reply = match header {
            Some(header) => {
                let page = Page::validate(
                    ticket.key.clone(),
                    RawPage {
                        snapshot: header.revision.clone(),
                        next: None,
                        rows: vec![RawRecord {
                            id: RecordId::new(header.id),
                            revision: header.revision,
                            fields: [
                                ("project".to_owned(), header.project.into()),
                                ("title".to_owned(), header.title.into()),
                                (
                                    "status".to_owned(),
                                    header.status.as_str().into(),
                                ),
                            ]
                            .into(),
                        }],
                    },
                    &Query {
                        returns: QueryResult::Rows,
                        limit: 1.try_into().expect("singleton"),
                    },
                    &HEADER_FIELDS,
                )
                .expect("validated native header schema");
                if selection.fresh {
                    Reply::Ready(page)
                } else {
                    Reply::Stale(page)
                }
            }
            None => Reply::Unavailable,
        };
        Some(Captured {
            ticket: ticket.clone(),
            revision,
            fresh: selection.fresh,
            reply,
        })
    }

    /// A scope switch or a newer header makes a captured response obsolete.
    pub fn deliver(
        &self,
        workspace: &mut HeadlessWorkspace,
        authority: &Authority,
        captured: Captured,
    ) -> Vec<Notice> {
        if self.selection.as_ref().is_none_or(|selection| {
            selection.key != captured.ticket.key
                || selection.revision != captured.revision
                || selection.fresh != captured.fresh
        }) || workspace.run_header_query(authority).as_ref()
            != Some(&captured.ticket.key)
            || workspace.project_run_header().map(|header| header.revision)
                != captured.revision
        {
            return Vec::new();
        }
        workspace
            .client_reads
            .deliver(&captured.ticket, captured.reply)
    }

    pub fn detach(self, workspace: &mut HeadlessWorkspace) -> Changes {
        workspace.client_reads.select(self.mount, [])
    }
}

#[cfg(test)]
mod tests {
    use heiko_agent::tool::RunId;
    use heiko_crdt::dot::ReplicaId;
    use heiko_ui_client::{
        ContributionId,
        binding::{Owner, Registry},
        read::ReadState,
        run_header::Status,
    };

    use super::*;
    use crate::{
        catalog::{Catalog, Project},
        client_reads::Request,
        route::Route,
        update::HostUpdate,
        view::{Item, RunView},
    };

    fn authority() -> Authority {
        Authority {
            host: "desk".to_owned(),
            principal: "paired-device".to_owned(),
        }
    }

    fn mount() -> HeaderMount {
        HeaderMount::new(
            Registry::<()>::default()
                .mount(Owner {
                    package: PackageId::new("layout"),
                    contribution: ContributionId::new("header"),
                    window: 1,
                    surface: "header".to_owned(),
                    project: Some("work".to_owned()),
                })
                .unwrap(),
        )
    }

    fn seeded(count: usize, messages: usize) -> HeadlessWorkspace {
        let mut workspace =
            HeadlessWorkspace::new(ReplicaId::from_bytes([7; 16]));
        workspace.apply(
            &HostUpdate::Catalog(Box::new(Catalog {
                projects: vec![
                    Project::new("work", "Work", []),
                    Project::new("other", "Other", []),
                ],
                ..Catalog::default()
            })),
            0,
        );
        workspace.select_project(&"work".into());
        for number in 0..count {
            let mut run = RunView::new(
                RunId(format!("run-{number:03}").into()),
                format!("Run {number:03}"),
                "agent",
                "provider/model",
            )
            .in_project("work", "Work");
            run.items = (0..messages)
                .map(|i| Item::Text(format!("PRIVATE_TRANSCRIPT_{number}_{i}")))
                .collect();
            workspace.apply(&HostUpdate::Run(Box::new(run)), 0);
        }
        workspace.navigate(Route::Run(RunId("run-000".into())));
        workspace
    }

    fn fetch(changes: &Changes) -> Ticket {
        let [Request::Fetch(ticket)] = changes.requests.as_slice() else {
            panic!("one selected header fetch: {:?}", changes.requests)
        };
        ticket.clone()
    }

    #[test]
    fn client_workspace_snapshot_bounds_the_header_in_host_and_persisted_replica()
     {
        let mut desktop = seeded(100, 100);
        let auth = authority();
        let mut watch = mount();
        let initial = watch.select(&mut desktop, &auth, true);
        assert_eq!(initial.notices.len(), 1);
        assert!(matches!(&*initial.notices[0].state, ReadState::Loading));
        let ticket = fetch(&initial);
        let captured = watch.capture(&desktop, &auth, &ticket).unwrap();
        let ready = watch.deliver(&mut desktop, &auth, captured);
        assert_eq!(ready.len(), 1);
        let ReadState::Ready(page) = &*ready[0].state else {
            panic!("one public page")
        };
        assert_eq!(page.rows().len(), 1);
        assert!(page.next().is_none());
        assert_eq!(page.rows()[0].reference.id.as_str(), "run-000");
        assert_eq!(page.rows()[0].fields.len(), 3);
        assert_eq!(
            page.rows()[0].fields["title"],
            FieldValue::String("Run 000".into())
        );

        let first = desktop.client_run_header(true).unwrap();
        let Read::Ready { header } = &first else {
            panic!("selected header")
        };
        let bytes = serde_json::to_vec(&first).unwrap();
        let expected = serde_json::json!({
            "state":"ready", "header": {
                "project":"work", "id":"run-000", "title":"Run 000", "status":"planning",
                "revision": page.snapshot(),
            },
        });
        assert_eq!(
            serde_json::from_slice::<serde_json::Value>(&bytes).unwrap(),
            expected
        );
        assert_eq!(header.status, Status::Planning);
        assert_eq!(bytes.len(), 176);

        desktop
            .synced
            .runs
            .iter_mut()
            .find(|run| run.id.0.as_ref() == "run-000")
            .unwrap()
            .items
            .extend((0..100).map(|_| {
                Item::Text(format!("PRIVATE_TRANSCRIPT_{}", "z".repeat(4096)))
            }));
        assert_eq!(
            serde_json::to_vec(&desktop.client_run_header(true).unwrap())
                .unwrap(),
            bytes
        );
        let unchanged = watch.select(&mut desktop, &auth, true);
        assert!(unchanged.requests.is_empty() && unchanged.notices.is_empty());

        let mut phone = HeadlessWorkspace::new(ReplicaId::from_bytes([8; 16]));
        let disk = tempfile::tempdir().unwrap();
        desktop.persisted_replica().store(disk.path()).unwrap();
        let snapshot =
            crate::class_b::PersistedReplica::load(disk.path()).unwrap();
        phone.restore_replica(snapshot, 0);
        phone.select_project(&"work".into());
        phone.navigate(Route::Run(RunId("run-000".into())));
        assert_eq!(phone.client_run_header(true), Some(first.clone()));
        assert_eq!(
            phone.client_run_header(false),
            Some(Read::Stale {
                header: header.clone()
            })
        );
        let mut cached = mount();
        let offline = fetch(&cached.select(&mut phone, &auth, false));
        let captured = cached.capture(&phone, &auth, &offline).unwrap();
        let noticed = cached.deliver(&mut phone, &auth, captured);
        assert_eq!(noticed.len(), 1);
        assert!(
            matches!(&*noticed[0].state, ReadState::Stale(mirror) if mirror == page)
        );
        assert_eq!(watch.detach(&mut desktop).notices.len(), 0);
    }

    #[test]
    fn client_workspace_snapshot_rejects_obsolete_selection_and_unrelated_updates()
     {
        let mut workspace = seeded(3, 1);
        let auth = authority();
        let mut watch = mount();
        let first = fetch(&watch.select(&mut workspace, &auth, true));
        let pending = watch.capture(&workspace, &auth, &first).unwrap();
        let foreign = Authority {
            principal: "other-device".to_owned(),
            ..auth.clone()
        };
        assert!(watch.capture(&workspace, &foreign, &first).is_none());

        workspace.apply(
            &HostUpdate::Titled {
                run: RunId("run-001".into()),
                title: "Changed other".into(),
            },
            0,
        );
        assert!(watch.select(&mut workspace, &auth, true).notices.is_empty());
        assert_eq!(watch.deliver(&mut workspace, &auth, pending).len(), 1);

        workspace.apply(
            &HostUpdate::Titled {
                run: RunId("run-000".into()),
                title: "Changed selected".into(),
            },
            0,
        );
        let next = watch.select(&mut workspace, &auth, true);
        assert!(matches!(&*next.notices[0].state, ReadState::Stale(_)));
        let next = fetch(&next);
        let pendant = watch.capture(&workspace, &auth, &next).unwrap();
        workspace.select_project(&"other".into());
        assert!(watch.deliver(&mut workspace, &auth, pendant).is_empty());
        assert!(watch.capture(&workspace, &auth, &next).is_none());

        workspace.select_project(&"work".into());
        workspace.navigate(Route::Run(RunId("run-000".into())));
        let late = watch.capture(&workspace, &auth, &next).unwrap();
        workspace
            .synced
            .runs
            .retain(|run| run.id.0.as_ref() != "run-000");
        assert!(watch.deliver(&mut workspace, &auth, late).is_empty());
        assert_eq!(workspace.client_run_header(true), Some(Read::Unavailable));
        let deleted = watch.select(&mut workspace, &auth, true);
        let [Request::Cancel(_), Request::Fetch(ticket)] =
            deleted.requests.as_slice()
        else {
            panic!(
                "deletion cancels the original ticket: {:?}",
                deleted.requests
            );
        };
        let removed = watch.capture(&workspace, &auth, ticket).unwrap();
        let final_notice = watch.deliver(&mut workspace, &auth, removed);
        assert!(matches!(&*final_notice[0].state, ReadState::Unavailable));
    }
}

#[cfg(test)]
mod repository_filter_tests {
    use hegel::{TestCase, generators as gs};
    use heiko_crdt::dot::ReplicaId;
    use heiko_ui_data::diff::ChangeKind;
    use heiko_ui_plugin::ProjectId;

    use super::*;
    use crate::{
        catalog::{Catalog, Project},
        project_workspace::{
            ProjectWorkspaceCombinedFile,
            ProjectWorkspaceIntent,
            ProjectWorkspaceSnapshot,
        },
        route::Route,
        update::HostUpdate,
    };

    fn fixture() -> HeadlessWorkspace {
        let mut workspace =
            HeadlessWorkspace::new(ReplicaId::from_bytes([5; 16]));
        workspace.apply(
            &HostUpdate::catalog(Catalog {
                projects: vec![
                    Project::new("work", "Work", []),
                    Project::new("elsewhere", "Elsewhere", []),
                ],
                ..Default::default()
            }),
            0,
        );
        workspace.select_project(&"work".into());
        workspace.navigate(Route::Workspace);
        refresh(&mut workspace, 10, &["ui", "api", "tests"]);
        workspace
    }

    fn refresh(
        workspace: &mut HeadlessWorkspace,
        revision: u64,
        repos: &[&str],
    ) {
        workspace.apply(
            &HostUpdate::ProjectWorkspace(Box::new(ProjectWorkspaceSnapshot {
                project: "work".into(),
                revision,
                repo_names: repos
                    .iter()
                    .map(|repo| (*repo).to_owned())
                    .collect(),
                combined_files: repos
                    .iter()
                    .map(|repo| ProjectWorkspaceCombinedFile {
                        repo: (*repo).to_owned(),
                        path: "source.rs".to_owned(),
                        kind: ChangeKind::Modified,
                        added: 1,
                        removed: 2,
                        touched_by: Vec::new(),
                    })
                    .collect(),
                ..Default::default()
            })),
            0,
        );
    }

    #[hegel::test(test_cases = 32)]
    fn client_workspace_intent_rejects_changed_targets_and_matches_native_selection(
        tc: TestCase,
    ) {
        let project = ProjectId("work".into());
        let mut native = fixture();
        let mut client = fixture();
        let repos = [None, Some("ui"), Some("api"), Some("tests")];
        let indexes =
            tc.draw(gs::vecs(gs::integers::<u8>().max_value(3)).max_size(40));
        let mut prior = None;
        for index in [1, 0, 2, 3].into_iter().chain(indexes) {
            let repo = repos[usize::from(index)].map(str::to_owned);
            let binding = client
                .client_repository_filter()
                .unwrap()
                .select(repo.clone())
                .unwrap();
            let expected = native.project_workspace_intent(
                project.clone(),
                ProjectWorkspaceIntent::SetRepoFilter(repo.clone()),
            );
            assert!(expected.is_empty());
            assert_eq!(
                client.set_client_repository_filter(&binding),
                Some(expected)
            );
            assert_eq!(
                client.project_workspace_view(&project),
                native.project_workspace_view(&project)
            );
            let actual = client.project_workspace_view_model(&project);
            assert_eq!(actual, native.project_workspace_view_model(&project));
            assert_eq!(actual.repo_filter, repo);
            if binding.selected != binding.repository {
                assert_eq!(client.set_client_repository_filter(&binding), None);
            }
            prior = Some(binding);
        }
        let old = prior.unwrap();
        client.select_project(&"elsewhere".into());
        assert_eq!(client.set_client_repository_filter(&old), None);

        client.select_project(&project);
        client.navigate(Route::Workspace);
        let stable = client
            .client_repository_filter()
            .unwrap()
            .select(Some("ui".to_owned()))
            .unwrap();
        let removed = client
            .client_repository_filter()
            .unwrap()
            .select(Some("api".to_owned()))
            .unwrap();
        refresh(&mut client, 11, &["ui", "api", "tests"]);
        assert_eq!(client.set_client_repository_filter(&stable), None);
        refresh(&mut client, 12, &["ui", "tests"]);
        assert_eq!(client.set_client_repository_filter(&removed), None);
        assert!(
            client
                .client_repository_filter()
                .unwrap()
                .select(Some("api".to_owned()))
                .is_none()
        );
    }
    #[hegel::test(test_cases = 32)]
    fn client_terminal_launch_matches_the_native_picker_across_workspace_changes(
        tc: TestCase,
    ) {
        use heiko_ui_client::workspace_terminal::Action;

        let project = ProjectId("work".to_owned());
        let mut native = fixture();
        let mut client = fixture();
        let mut version = 10;
        let mut retained = None;
        let schedule =
            tc.draw(gs::vecs(gs::integers::<u8>().max_value(8)).max_size(40));
        for step in [0, 1, 0, 2, 0, 3, 0, 4, 5, 6, 7, 8]
            .into_iter()
            .chain(schedule)
        {
            let command = match step {
                0 => Action::Open {},
                1 => Action::Cancel {},
                2 => Action::Launch { repository: None },
                3 => Action::Launch {
                    repository: Some("api".to_owned()),
                },
                4 => Action::Launch {
                    repository: Some("../elsewhere".to_owned()),
                },
                5 => {
                    version += 1;
                    for workspace in [&mut native, &mut client] {
                        refresh(workspace, version, &["ui"]);
                    }
                    if let Some(former) = &retained {
                        assert_eq!(
                            client.dispatch_client_workspace_terminal(former),
                            None
                        );
                    }
                    continue;
                }
                6 => {
                    version += 1;
                    for workspace in [&mut native, &mut client] {
                        refresh(workspace, version, &["ui", "api"]);
                    }
                    if let Some(former) = &retained {
                        assert_eq!(
                            client.dispatch_client_workspace_terminal(former),
                            None
                        );
                    }
                    continue;
                }
                7 => {
                    for workspace in [&mut native, &mut client] {
                        workspace.select_project(&"elsewhere".into());
                    }
                    if let Some(former) = &retained {
                        assert_eq!(
                            client.dispatch_client_workspace_terminal(former),
                            None
                        );
                    }
                    continue;
                }
                8 => {
                    for workspace in [&mut native, &mut client] {
                        workspace.select_project(&project);
                        workspace.navigate(Route::Workspace);
                    }
                    continue;
                }
                _ => unreachable!(),
            };
            let snapshot = native.project_workspace(&project).unwrap();
            let valid_surface = matches!(native.route(), Route::Workspace)
                && native.active_project_id().as_ref() == Some(&project);
            let picker_open = native
                .project_workspace_view_model(&project)
                .terminal_picker_open;
            let expected = valid_surface
                .then(|| match &command {
                    Action::Open {} if snapshot.repo_names.len() > 1 => {
                        Some(ProjectWorkspaceIntent::ToggleTerminalPicker)
                    }
                    Action::Open {} => {
                        Some(ProjectWorkspaceIntent::ClickOpenTerminal {
                            repo: None,
                        })
                    }
                    Action::Cancel {} if picker_open => {
                        Some(ProjectWorkspaceIntent::CloseTerminalPicker)
                    }
                    Action::Launch { repository }
                        if picker_open
                            && repository.as_ref().is_none_or(|repo| {
                                snapshot.repo_names.contains(repo)
                            }) =>
                    {
                        Some(ProjectWorkspaceIntent::ClickOpenTerminal {
                            repo: repository.clone(),
                        })
                    }
                    _ => None,
                })
                .flatten();
            let binding = client
                .client_workspace_terminal()
                .and_then(|view| view.bind(command));
            assert_eq!(binding.is_some(), expected.is_some());
            if let (Some(binding), Some(expected)) = (binding, expected) {
                let native_events =
                    native.project_workspace_intent(project.clone(), expected);
                assert_eq!(
                    client.dispatch_client_workspace_terminal(&binding),
                    Some(native_events)
                );
                retained = Some(binding);
            }
            assert_eq!(
                client.project_workspace_view(&project),
                native.project_workspace_view(&project)
            );
        }
    }
}

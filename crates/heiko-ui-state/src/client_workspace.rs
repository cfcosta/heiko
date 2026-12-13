//! Scoped reads of native workspace data for client presentation.

use heiko_crdt::canonical::{hash_value, hex_encode};
use heiko_ui_client::{
    Revision,
    run_header::{Header, Read, VERSION},
};

use crate::{
    client_navigation::public_status,
    view::RunView,
    workspace::headless::HeadlessWorkspace,
};

const MAX_TITLE_BYTES: usize = 8192;

/// An exact selected run borrowed from the canonical replica under the shell lock.
pub struct SelectedRun<'a> {
    project: Option<heiko_ui_plugin::ProjectId>,
    selected: bool,
    run: Option<&'a RunView>,
}

impl<'a> SelectedRun<'a> {
    pub fn run(&self) -> Option<&'a RunView> {
        self.run
    }

    pub fn header(&self, fresh: bool) -> Option<Read> {
        let project = self.project.as_ref()?.as_str();
        if !self.selected || project.is_empty() {
            return None;
        }
        let Some(run) =
            self.run.filter(|run| run.title.len() <= MAX_TITLE_BYTES)
        else {
            return Some(Read::Unavailable);
        };
        let id = run.id.0.as_ref();
        let status = public_status(run);
        let revision =
            hash_value(&(VERSION.get(), project, id, &run.title, status))
                .expect("run header is serializable");
        let header = Header {
            project: project.to_owned(),
            id: id.to_owned(),
            title: run.title.clone(),
            status,
            revision: Revision::new(hex_encode(&revision)),
        };
        Some(if fresh {
            Read::Ready { header }
        } else {
            Read::Stale { header }
        })
    }
}

impl HeadlessWorkspace {
    pub fn selected_client_run(&self) -> SelectedRun<'_> {
        let id = self.route().run();
        let project = self.active_project_id();
        let run =
            id.and_then(|id| self.indexed_selected_run(id))
                .filter(|run| {
                    project
                        .as_ref()
                        .is_none_or(|project| self.project_of(run) == *project)
                });
        SelectedRun {
            project,
            selected: id.is_some(),
            run,
        }
    }

    /// Captures selected header fields for use after releasing the lock.
    pub fn client_run_header(&self, fresh: bool) -> Option<Read> {
        self.selected_client_run().header(fresh)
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

#[cfg(test)]
mod tests {
    use heiko_agent::tool::RunId;
    use heiko_crdt::dot::ReplicaId;
    use heiko_ui_client::run_header::Status;

    use super::*;
    use crate::{
        catalog::{Catalog, Project},
        route::Route,
        update::HostUpdate,
        view::{Item, RunView},
    };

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

    #[test]
    fn client_workspace_snapshot_bounds_the_header_in_host_and_persisted_replica()
     {
        let mut desktop = seeded(100, 100);
        let first = desktop.client_run_header(true).unwrap();
        let Read::Ready { header } = &first else {
            panic!("selected header")
        };
        let bytes = serde_json::to_vec(&first).unwrap();
        let expected = serde_json::json!({
            "state":"ready", "header": {
                "project":"work", "id":"run-000", "title":"Run 000", "status":"planning",
                "revision": header.revision,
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
    }

    #[hegel::test(test_cases = 36)]
    fn client_workspace_snapshot_reads_the_current_authorized_run(
        tc: hegel::TestCase,
    ) {
        use hegel::generators as gs;

        let mut workspace = seeded(3, 1);
        let original = workspace.client_run_header(true);
        workspace.apply(
            &HostUpdate::Titled {
                run: RunId("run-001".into()),
                title: "Changed other".into(),
            },
            0,
        );
        assert_eq!(original, workspace.client_run_header(true));

        workspace.toggle_project_open(&"other".into());
        assert_eq!(workspace.client_run_header(true), Some(Read::Unavailable));
        workspace.toggle_project_open(&"work".into());

        let run = RunId("run-000".into());
        let mut title = Some("Run 000".to_owned());
        let mut selected = true;
        let mut work = true;
        let mut fresh = true;
        let steps =
            tc.draw(gs::vecs(gs::integers::<u8>().max_value(6)).max_size(16));
        for (step, operation) in steps.into_iter().enumerate() {
            match operation {
                0 => {
                    if !selected && title.is_some() {
                        work = true;
                    }
                    selected = true;
                    workspace.navigate(Route::Run(run.clone()));
                }
                1 => {
                    selected = false;
                    workspace.navigate(Route::inbox());
                }
                2 => {
                    work = !work;
                    workspace.toggle_project_open(
                        &if work { "work" } else { "other" }.into(),
                    );
                }
                3 => {
                    title = None;
                    workspace.synced.runs.retain(|view| view.id != run);
                }
                4 => {
                    let next_title = format!("Restarted {step}");
                    title = Some(next_title.clone());
                    workspace.apply(
                        &HostUpdate::Run(Box::new(
                            RunView::new(
                                run.clone(),
                                next_title,
                                "agent",
                                "provider/model",
                            )
                            .in_project("work", "Work"),
                        )),
                        0,
                    );
                }
                5 => {
                    fresh = !fresh;
                }
                _ => {
                    if let Some(title) = &mut title {
                        *title = format!("Retitled {step}");
                        workspace.apply(
                            &HostUpdate::Titled {
                                run: run.clone(),
                                title: title.clone(),
                            },
                            0,
                        );
                    }
                }
            }
            let projected = workspace.client_run_header(fresh);
            match (selected, work, &title, projected) {
                (false, _, _, None) => {}
                (true, false, _, Some(Read::Unavailable))
                | (true, _, None, Some(Read::Unavailable)) => {}
                (true, true, Some(expected), Some(Read::Ready { header }))
                    if fresh =>
                {
                    assert_eq!(&header.title, expected);
                    assert_eq!(header.id, run.0.as_ref());
                    assert_eq!(header.project, "work");
                }
                (true, true, Some(expected), Some(Read::Stale { header }))
                    if !fresh =>
                {
                    assert_eq!(&header.title, expected);
                    assert_eq!(header.id, run.0.as_ref());
                    assert_eq!(header.project, "work");
                }
                (_, _, _, observed) => {
                    panic!("operation {operation} returned {observed:?}")
                }
            }
        }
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

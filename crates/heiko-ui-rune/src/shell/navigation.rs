//! Runs a window root's navigation through the native workspace reducer.

use std::{collections::BTreeSet, num::NonZeroUsize};

use heiko_ui_client::{
    ContributionId,
    PackageId,
    activation::{self, Dispatcher, Effect, Event, LocalEvent, Target},
    binding::{Owner, Registry},
    route::Tab as ClientTab,
};
use heiko_ui_state::{
    client_navigation::{MAX_RUN_PAGE, NavigationSnapshot},
    route::{PROJECT_PARAM, Route, Tab},
    setup::SetupStep,
    workspace::headless::HeadlessWorkspace,
};

use super::root::Choice;
use crate::{RuneShellState, ShellAction, plugins::plugin_setup_meta};

pub type KnownPages = BTreeSet<(PackageId, ContributionId)>;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Error {
    InactiveRoot,
    Activation(activation::Refusal),
    ChangedScope,
}

impl RuneShellState {
    pub(super) fn supports_client_workspace_terminal(&self) -> bool {
        !cfg!(any(target_os = "android", target_os = "ios"))
            && !self.phone_preview
            && !self.layout.is_phone()
            && self.remote_legacy_pages.is_none()
    }

    /// Pointer, keyboard and accessibility capture the same native handle.
    /// The resulting route and history stay available when the host is offline.
    pub(super) fn activate_navigation(
        &mut self,
        dispatcher: &mut Dispatcher,
        registry: &Registry<Target>,
        owner: &Owner,
        input: &Event,
        pages: &KnownPages,
        update: impl FnOnce(
            &LocalEvent,
        ) -> Result<Option<Effect>, activation::Refusal>,
    ) -> Result<NavigationSnapshot, Error> {
        if !matches!(self.root(), Choice::Installed(ref id)
                if id.package == owner.package && id.contribution == owner.contribution)
        {
            return Err(Error::InactiveRoot);
        }
        let setup: Vec<_> = plugin_setup_meta(self)
            .into_iter()
            .filter(|entry| !entry.disabled)
            .map(|entry| entry.step)
            .collect();
        let desktop_terminal = self.supports_client_workspace_terminal();
        let manage_mcp = self.with_workspace(|workspace| {
            super::mcp_summary::capture(self, workspace)
                .is_some_and(|view| view.can_manage)
        });
        let accepted = dispatcher
            .activate(
                registry,
                owner,
                input,
                |effect| {
                    self.with_workspace(|workspace| {
                        destination(
                            workspace,
                            owner,
                            pages,
                            &setup,
                            desktop_terminal,
                            manage_mcp,
                            effect,
                        )
                        .is_some()
                    })
                },
                update,
            )
            .map_err(Error::Activation)?;
        let navigation = self
            .with_workspace(|workspace| {
                destination(
                    workspace,
                    owner,
                    pages,
                    &setup,
                    desktop_terminal,
                    manage_mcp,
                    &accepted.effect,
                )
            })
            .ok_or(Error::ChangedScope)?;
        match navigation {
            Navigation::Route(route) => self.navigate_workspace(route),
            Navigation::Back => self.workspace_back(),
            Navigation::Project(project) => {
                self.apply(ShellAction::SelectProject(project))
            }
            Navigation::Tab(tab) => self.switch_workspace_tab(tab),
            Navigation::WorkspaceTerminal(binding) => {
                if !self.update_workspace(|workspace| {
                    match workspace.dispatch_client_workspace_terminal(&binding)
                    {
                        Some(events) => (true, events),
                        None => (false, Vec::new()),
                    }
                }) {
                    return Err(Error::ChangedScope);
                }
            }
            Navigation::WorkspaceFilter(binding) => {
                if !self.dispatch_client_workspace_filter(&binding) {
                    return Err(Error::ChangedScope);
                }
            }
        }
        Ok(self.with_workspace(|workspace| {
            workspace
                .client_navigation(
                    NonZeroUsize::new(MAX_RUN_PAGE).unwrap(),
                    None,
                )
                .expect("initial navigation snapshot")
        }))
    }
}

enum Navigation {
    Route(Route),
    Back,
    Project(String),
    Tab(Tab),
    WorkspaceFilter(heiko_ui_client::workspace_filter::SelectRepository),
    WorkspaceTerminal(heiko_ui_client::workspace_terminal::Terminal),
}

fn destination(
    workspace: &HeadlessWorkspace,
    owner: &Owner,
    pages: &KnownPages,
    setup: &[SetupStep],
    desktop_terminal: bool,
    manage_mcp: bool,
    effect: &Effect,
) -> Option<Navigation> {
    let active = workspace.active_project_id();
    let project = active.as_ref().map(|id| id.as_str());
    if owner.project.as_deref() != project {
        return None;
    }
    let accessible_run =
        |id: &heiko_agent::tool::RunId| {
            workspace.synced.runs.iter().any(|run| {
                &run.id == id && workspace.run_in_active_project(run)
            })
        };
    let route = match effect {
        Effect::Navigate(route) => {
            let mut destination =
                Route::from_client(route.clone(), setup).ok()?;
            if let heiko_ui_client::route::Route::Plugin { address } = route {
                let declared = pages
                    .contains(&(address.package.clone(), address.page.clone()));
                if !declared
                    && destination.issues_graph().is_none()
                    && !(manage_mcp
                        && super::mcp_summary::management_destination(
                            workspace,
                            &destination,
                        ))
                {
                    return None;
                }
                if declared
                    && let Route::Plugin { params, .. } = &mut destination
                {
                    params
                        .entry(PROJECT_PARAM.to_owned())
                        .or_insert(project?.to_owned());
                }
            }
            match &destination {
                Route::Run(id) | Route::Plan(id) | Route::PullRequest(id)
                    if !accessible_run(id) =>
                {
                    return None;
                }
                Route::Compare { main, fork }
                    if !accessible_run(main) || !accessible_run(fork) =>
                {
                    return None;
                }
                _ => {}
            }
            if destination
                .project()
                .is_some_and(|target| Some(target) != project)
            {
                return None;
            }
            Navigation::Route(destination)
        }
        Effect::Back => Navigation::Back,
        Effect::SelectProject(project) => {
            if !workspace
                .synced
                .catalog
                .listed_projects()
                .any(|item| item.id.as_str() == project)
            {
                return None;
            }
            Navigation::Project(project.clone())
        }
        Effect::SwitchTab(tab) => Navigation::Tab(match tab {
            ClientTab::Inbox => Tab::Inbox,
            ClientTab::Issues => Tab::Issues,
            ClientTab::Runs => Tab::Runs,
            ClientTab::More => Tab::More,
        }),
        Effect::LocalWorkspace(binding)
            if workspace.accepts_client_repository_filter(binding) =>
        {
            Navigation::WorkspaceFilter(binding.clone())
        }
        Effect::DesktopWorkspaceTerminal(binding)
            if desktop_terminal
                && workspace.accepts_client_workspace_terminal(binding) =>
        {
            Navigation::WorkspaceTerminal(binding.clone())
        }
        Effect::LocalWorkspace(_)
        | Effect::DesktopWorkspaceTerminal(_)
        | Effect::ModelsPage(_)
        | Effect::InboxList(_)
        | Effect::InboxPreview(_)
        | Effect::RepositoryRows(_)
        | Effect::RepositoryAdd(_)
        | Effect::PairFlow(_)
        | Effect::Setup(_)
        | Effect::SetupRepos(_)
        | Effect::SetupReady(_)
        | Effect::AgentForm(_)
        | Effect::IssueForm(_)
        | Effect::SecretEntry(_)
        | Effect::Sidebar(_)
        | Effect::ProjectPicker(_)
        | Effect::PhoneNavigation(_)
        | Effect::PhoneList(_)
        | Effect::Search(_)
        | Effect::PluginDirectory(_)
        | Effect::RunHeader(_)
        | Effect::TranscriptPage(_)
        | Effect::IssuesBoard(_)
        | Effect::Inspector(_)
        | Effect::WorkspaceRail(_)
        | Effect::WorkspaceDiff(_)
        | Effect::WorkspaceConflicts(_)
        | Effect::WorkspaceMove(_)
        | Effect::ReviewStatus(_)
        | Effect::ActiveWork(_)
        | Effect::History(_)
        | Effect::IssueDetail(_)
        | Effect::PlanScreen(_)
        | Effect::ReviewDraft(_)
        | Effect::ReviewMerge(_)
        | Effect::ReviewOpen(_)
        | Effect::WorkspaceExtract(_)
        | Effect::WorkspaceDiscard(_)
        | Effect::IssueTriage(_)
        | Effect::BeadsPage(_)
        | Effect::CompareForks(_)
        | Effect::PhonesManagement(_)
        | Effect::OpenRouterAccount(_)
        | Effect::GoogleAccount(_)
        | Effect::ChatGptAccount(_)
        | Effect::DecideSettings(_)
        | Effect::ComposerMedia(_)
        | Effect::ComposerModel(_)
        | Effect::ComposerSlash(_)
        | Effect::ComposerContext(_)
        | Effect::ComposerSubmit(_)
        | Effect::NewRun(_)
        | Effect::RunSteer(_)
        | Effect::TranscriptText(_)
        | Effect::TranscriptTools(_)
        | Effect::RunFork(_)
        | Effect::OutputsRead(_)
        | Effect::OutputsDestination(_)
        | Effect::DirenvContributions(_)
        | Effect::DirenvSettings(_)
        | Effect::McpEditor(_)
        | Effect::McpActions(_)
        | Effect::AgentsOverview(_)
        | Effect::AgentsNotices(_)
        | Effect::AgentPanel(_)
        | Effect::AgentWakes(_)
        | Effect::AgentKeys(_)
        | Effect::AgentSettings(_)
        | Effect::PluginDetails(_)
        | Effect::PluginChats(_)
        | Effect::McpContributions(_)
        | Effect::ToolOutput(_)
        | Effect::ToolArtifacts(_)
        | Effect::VcsCards(_)
        | Effect::VcsLanded(_)
        | Effect::CodemodeCard(_)
        | Effect::CodemodeDecisions(_)
        | Effect::Service(_)
        | Effect::OpenOverlay(_)
        | Effect::DismissOverlay(_) => {
            return None;
        }
    };
    Some(route)
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeMap;

    use heiko_agent::tool::RunId;
    use heiko_crdt::dot::ReplicaId;
    use heiko_ui_client::{
        ApiVersion,
        ClientContribution,
        activation::Source,
        binding::{LocalControl, MountId},
        plan::NodeKey,
    };
    use heiko_ui_state::{
        catalog::{Catalog, Project},
        route::IssuesView,
        update::HostUpdate,
        view::RunView,
    };

    use super::*;
    use crate::shell::root;

    fn setup() -> (RuneShellState, Owner, Registry<Target>, MountId) {
        let mut workspace =
            HeadlessWorkspace::new(ReplicaId::from_bytes([2; 16]));
        workspace.apply(
            &HostUpdate::Catalog(Box::new(Catalog {
                projects: ["work", "home"]
                    .map(|id| Project::new(id, id, []))
                    .to_vec(),
                ..Default::default()
            })),
            0,
        );
        for (id, project) in [("run-a", "work"), ("foreign", "home")] {
            workspace.apply(
                &HostUpdate::Run(Box::new(
                    RunView::new(
                        RunId(id.into()),
                        "Same label",
                        "coder",
                        "model",
                    )
                    .in_project(project, project),
                )),
                0,
            );
        }
        workspace.select_project(&"work".into());
        workspace.navigate(filtered());
        let mut state = RuneShellState::from_workspace(workspace, 1440.0);
        let id = ClientContribution {
            api: ApiVersion::V1,
            package: PackageId::new("layout"),
            contribution: ContributionId::new("root"),
        };
        let mut roots = root::Catalog::default();
        roots
            .register_luau(
                id.clone(),
                1,
                [(
                    "client".into(),
                    r#"local ui = require("heiko").ui
return ui.root { id = "root", render = function(_, _, body) return body end }"#
                        .into(),
                )]
                .into(),
                "client".into(),
            )
            .unwrap();
        state
            .choose_root(&roots, &Choice::Installed(id.clone()))
            .unwrap();
        let owner = Owner {
            window: 1,
            surface: "window".to_owned(),
            package: id.package,
            contribution: id.contribution,
            project: Some("work".to_owned()),
        };
        let mut registry = Registry::default();
        let mount = registry.mount(owner.clone()).unwrap();
        (state, owner, registry, mount)
    }

    fn filtered() -> Route {
        Route::Issues {
            view: IssuesView::Page(2),
            column: Some("ready".to_owned()),
            filters: BTreeSet::from(["mine".to_owned(), "open".to_owned()]),
        }
    }

    fn capture(
        registry: &mut Registry<Target>,
        mount: MountId,
        effect: Effect,
    ) -> Event {
        let control = LocalControl {
            key: NodeKey("link".to_owned()),
            entity: None,
        };
        let handle = registry
            .paint(mount, [(control.clone(), Target::Direct(effect))])
            .unwrap()[&control];
        Event::capture(handle, Source::Keyboard)
    }

    #[test]
    fn client_local_navigation_preserves_full_routes_and_history() {
        let (mut state, owner, mut bindings, mount) = setup();
        let (mut legacy, _, _, _) = setup();
        let mut dispatcher = Dispatcher::default();
        let pages = BTreeSet::from([(
            PackageId::new("checklist"),
            ContributionId::new("tasks"),
        )]);
        let page = Route::Plugin {
            plugin: "checklist".to_owned(),
            page: "tasks".to_owned(),
            params: BTreeMap::from([
                ("project".to_owned(), "work".to_owned()),
                ("filter".to_owned(), "open".to_owned()),
            ]),
        };
        let run = Route::Run(RunId("run-a".into()));
        for (effect, expected) in [
            (Effect::Navigate((&page).into()), page.clone()),
            (Effect::Navigate((&run).into()), run.clone()),
            (Effect::Back, page.clone()),
            (Effect::Back, filtered()),
            (Effect::SwitchTab(ClientTab::Runs), Route::Runs),
            (Effect::SelectProject("home".to_owned()), Route::inbox()),
        ] {
            let event = capture(&mut bindings, mount, effect.clone());
            let snapshot = state
                .activate_navigation(
                    &mut dispatcher,
                    &bindings,
                    &owner,
                    &event,
                    &pages,
                    |_| unreachable!(),
                )
                .unwrap();
            match effect {
                Effect::Back => legacy.apply(ShellAction::GoBack),
                Effect::SwitchTab(_) => legacy.switch_workspace_tab(Tab::Runs),
                Effect::SelectProject(project) => {
                    legacy.apply(ShellAction::SelectProject(project))
                }
                _ => legacy.navigate_workspace(expected.clone()),
            }
            assert_eq!(snapshot.route, (&expected).into());
            assert_eq!(state.with_workspace(|ws| ws.route().clone()), expected);
            assert_eq!(
                legacy.with_workspace(|ws| ws.route().clone()),
                expected
            );
            assert_eq!(
                state.with_workspace(HeadlessWorkspace::active_project_id),
                legacy.with_workspace(HeadlessWorkspace::active_project_id)
            );
            assert_eq!(
                state.take_workspace_events(),
                legacy.take_workspace_events()
            );
        }
    }

    #[test]
    fn client_local_navigation_refuses_stale_rows_scopes_labels_and_pages() {
        let (mut state, owner, mut registry, mount) = setup();
        let mut dispatcher = Dispatcher::default();
        let pages = KnownPages::new();
        for route in [
            Route::Run(RunId("Same label".into())),
            Route::Run(RunId("foreign".into())),
            Route::Plugin {
                plugin: "unknown".to_owned(),
                page: "tasks".to_owned(),
                params: BTreeMap::new(),
            },
        ] {
            let event = capture(
                &mut registry,
                mount,
                Effect::Navigate((&route).into()),
            );
            assert_eq!(
                state.activate_navigation(
                    &mut dispatcher,
                    &registry,
                    &owner,
                    &event,
                    &pages,
                    |_| unreachable!()
                ),
                Err(Error::Activation(activation::Refusal::Revoked))
            );
            assert_eq!(
                state.with_workspace(|ws| ws.route().clone()),
                filtered()
            );
        }
        let open =
            Effect::Navigate((&Route::Run(RunId("run-a".into()))).into());
        let stale = capture(&mut registry, mount, open.clone());
        state.update_workspace(|workspace| {
            workspace
                .synced
                .runs
                .retain(|run| run.id.0.as_ref() != "run-a");
            ((), Vec::new())
        });
        assert!(
            state
                .activate_navigation(
                    &mut dispatcher,
                    &registry,
                    &owner,
                    &stale,
                    &pages,
                    |_| unreachable!()
                )
                .is_err()
        );
        let stale_scope = capture(&mut registry, mount, Effect::Back);
        state.apply(ShellAction::SelectProject("home".to_owned()));
        let route = state.with_workspace(|ws| ws.route().clone());
        state.take_workspace_events();
        assert!(
            state
                .activate_navigation(
                    &mut dispatcher,
                    &registry,
                    &owner,
                    &stale_scope,
                    &pages,
                    |_| unreachable!()
                )
                .is_err()
        );
        assert_eq!(state.with_workspace(|ws| ws.route().clone()), route);
        assert!(state.take_workspace_events().is_empty());
    }
}

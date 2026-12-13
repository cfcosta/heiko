use heiko_ui_plugin::ProjectId;
use heiko_ui_rune::RuneShellState;
use heiko_ui_state::{
    catalog::Project,
    route::Route,
    update::HostUpdate,
    workspace::WorkspaceEvent,
};

pub(super) enum Scenario {
    Ready,
    Offline,
    Online,
    Reject,
    Accept,
    OldReply,
    Reverse,
    RemoveActive,
}

impl Scenario {
    pub(super) fn parse(name: &str) -> Option<Self> {
        Some(match name {
            "client-project-picker-ready" => Self::Ready,
            "client-project-picker-offline" => Self::Offline,
            "client-project-picker-online" => Self::Online,
            "client-project-picker-reject" => Self::Reject,
            "client-project-picker-accept" => Self::Accept,
            "client-project-picker-old-reply" => Self::OldReply,
            "client-project-picker-reverse" => Self::Reverse,
            "client-project-picker-remove-active" => Self::RemoveActive,
            _ => return None,
        })
    }

    pub(super) fn open(
        self,
        state: &mut RuneShellState,
        phone: bool,
    ) -> Result<(), String> {
        match self {
            Self::Ready => {
                if phone {
                    state.use_remote_legacy_pages();
                    state.set_legacy_page_connection(true);
                }
                let mut catalog =
                    state.with_workspace(|ws| ws.synced.catalog.clone());
                catalog.projects = vec![
                    Project::new("picker-one", "Shared project", []),
                    Project::new("picker-two", "Shared project", []),
                ];
                state.apply_host_update(
                    &HostUpdate::Catalog(Box::new(catalog)),
                    0,
                );
                state.select_workspace_project(&"picker-one".into());
                state.navigate_workspace(Route::inbox());
            }
            Self::Reverse => {
                let mut catalog =
                    state.with_workspace(|ws| ws.synced.catalog.clone());
                catalog.projects.reverse();
                catalog
                    .projects
                    .iter_mut()
                    .find(|p| p.id.as_str() == "picker-two")
                    .ok_or("missing exact fixture project")?
                    .name = "Renamed project".into();
                state.apply_host_update(
                    &HostUpdate::Catalog(Box::new(catalog)),
                    0,
                );
            }
            Self::RemoveActive => {
                let (mut catalog, selected) = state.with_workspace(|ws| {
                    (ws.synced.catalog.clone(), ws.active_project_id())
                });
                catalog
                    .projects
                    .retain(|project| Some(&project.id) != selected.as_ref());
                state.apply_host_update(
                    &HostUpdate::Catalog(Box::new(catalog)),
                    0,
                );
            }
            Self::Offline | Self::Online => {
                state.use_remote_legacy_pages();
                state.set_legacy_page_connection(matches!(self, Self::Online));
            }
            Self::Reject | Self::Accept | Self::OldReply => {
                let mut requests = state
                    .peek_workspace_events()
                    .into_iter()
                    .filter_map(|event| match event {
                        WorkspaceEvent::CreateProject {
                            name,
                            request: Some(request),
                        } => Some((name, request)),
                        _ => None,
                    });
                let (name, request) = if matches!(self, Self::OldReply) {
                    requests.next()
                } else {
                    requests.last()
                }
                .ok_or("no pending fixture create request")?;
                let project = if matches!(self, Self::Accept) {
                    let id = ProjectId::from("picker-created");
                    let mut catalog =
                        state.with_workspace(|ws| ws.synced.catalog.clone());
                    catalog.projects.push(Project::new(id.as_str(), name, []));
                    state.apply_host_update(
                        &HostUpdate::Catalog(Box::new(catalog)),
                        0,
                    );
                    Some(id)
                } else {
                    None
                };
                state.apply_host_update(
                    &HostUpdate::ProjectCreationFinished { request, project },
                    0,
                );
            }
        }
        Ok(())
    }
}

//! Workspace view-model lookup shared by Luau workspace slices.

use heiko_ui_state::project_workspace::{
    ProjectWorkspaceViewModel,
    ProjectWorkspaceViewState,
};

use crate::state::{RuneShellState, resolve_workspace_project_id};

pub(crate) fn view_model_for(s: &RuneShellState) -> ProjectWorkspaceViewModel {
    s.with_workspace(|ws| {
        let Some(proj_id) = resolve_workspace_project_id(ws) else {
            return ProjectWorkspaceViewState::default().view_model(None);
        };
        if let Some(snap) = ws.project_workspace(&proj_id) {
            match ws.project_workspace_view(&proj_id) {
                Some(view) => view.view_model(Some(snap)),
                None => {
                    ProjectWorkspaceViewState::default().view_model(Some(snap))
                }
            }
        } else {
            // Before the first backend snapshot arrives, derive repo names
            // from the project catalog so the screen never flashes empty
            // when repositories are already listed.
            let repo_names: Vec<String> = ws
                .synced
                .catalog
                .repos_of(&proj_id)
                .into_iter()
                .map(|r| r.name.clone())
                .collect();
            if repo_names.is_empty() {
                ProjectWorkspaceViewState::default().view_model(None)
            } else {
                ProjectWorkspaceViewState::loading_view_model(
                    proj_id, repo_names,
                )
            }
        }
    })
}

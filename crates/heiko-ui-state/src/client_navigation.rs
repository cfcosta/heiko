//! Owned navigation data for the replaceable window root.

use std::num::NonZeroUsize;

use heiko_crdt::canonical::{hash_value, hex_encode};
use heiko_ui_client::{Revision, route::Route};
use serde::{Deserialize, Serialize};

use crate::{
    view::{RunStatus, RunView},
    workspace::headless::HeadlessWorkspace,
};

pub const MAX_RUN_PAGE: usize = 50;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Cursor {
    project: Option<String>,
    revision: Revision,
    after: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct NavigationSnapshot {
    pub revision: Revision,
    pub route: Route,
    pub project: Option<String>,
    pub projects: Vec<ProjectRow>,
    pub runs: Vec<RunRow>,
    pub next: Option<Cursor>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct ProjectRow {
    pub id: String,
    pub name: String,
    pub repositories: usize,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct RunRow {
    pub id: String,
    pub title: String,
    pub status: Status,
    pub started: String,
    pub selected: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Status {
    Planning,
    Running,
    Finished,
    Interrupted,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Error {
    StaleCursor,
}

/// Borrowed inputs have no access to the run's transcript or plugin state.
#[derive(Serialize)]
struct RunHeader<'a> {
    id: &'a str,
    title: &'a str,
    status: Status,
    started: &'a str,
    selected: bool,
}

impl<'a> RunHeader<'a> {
    fn read(run: &'a RunView, selected: bool) -> Self {
        Self {
            id: &run.id.0,
            title: &run.title,
            status: match run.status {
                RunStatus::Planning => Status::Planning,
                RunStatus::Running => Status::Running,
                RunStatus::Finished(_) => Status::Finished,
                RunStatus::Interrupted => Status::Interrupted,
            },
            started: &run.started,
            selected,
        }
    }

    fn to_row(&self) -> RunRow {
        RunRow {
            id: self.id.to_owned(),
            title: self.title.to_owned(),
            status: self.status,
            started: self.started.to_owned(),
            selected: self.selected,
        }
    }
}

impl HeadlessWorkspace {
    /// Reads one coherent revision under the workspace lock. The caller can
    /// release that lock before passing the snapshot to a root.
    pub fn client_navigation(
        &self,
        limit: NonZeroUsize,
        cursor: Option<&Cursor>,
    ) -> Result<NavigationSnapshot, Error> {
        let route = Route::from(self.route());
        let project = self.active_project_id();
        let projects: Vec<_> = self
            .synced
            .catalog
            .listed_projects()
            .map(|project| ProjectRow {
                id: project.id.0.clone(),
                name: project.name.clone(),
                repositories: project.repos.len(),
            })
            .collect();
        let selected = self.route().run();
        let mut headers: Vec<_> = self
            .synced
            .runs
            .iter()
            .filter(|run| {
                project.as_ref() == Some(&run.project)
                    && !self.synced.closed.contains(&run.id)
            })
            .map(|run| RunHeader::read(run, selected == Some(&run.id)))
            .collect();
        headers.sort_unstable_by(|a, b| {
            b.started.cmp(a.started).then_with(|| a.id.cmp(b.id))
        });
        let project = project.map(|project| project.0);
        let digest = hash_value(&(&route, &project, &projects, &headers))
            .expect("navigation contains only serializable data");
        let revision = Revision::new(hex_encode(&digest));
        let start = if let Some(cursor) = cursor {
            if cursor.revision != revision || cursor.project != project {
                return Err(Error::StaleCursor);
            }
            headers
                .iter()
                .position(|header| header.id == cursor.after)
                .ok_or(Error::StaleCursor)?
                + 1
        } else {
            0
        };
        let end = (start + limit.get().min(MAX_RUN_PAGE)).min(headers.len());
        let runs = headers[start..end].iter().map(RunHeader::to_row).collect();
        let next = (end < headers.len()).then(|| Cursor {
            project: project.clone(),
            revision: revision.clone(),
            after: headers[end - 1].id.to_owned(),
        });
        Ok(NavigationSnapshot {
            revision,
            route,
            project,
            projects,
            runs,
            next,
        })
    }
}

#[cfg(test)]
mod tests {
    use heiko_agent::tool::RunId;
    use heiko_crdt::dot::ReplicaId;

    use super::*;
    use crate::{
        catalog::{Catalog, Project},
        route::Route as WorkspaceRoute,
        update::HostUpdate,
        view::Item,
    };

    #[test]
    fn client_navigation_snapshot_pages_visible_headers_without_transcripts() {
        let mut workspace =
            HeadlessWorkspace::new(ReplicaId::from_bytes([1; 16]));
        let mut hidden = Project::new("hidden", "Hidden", []);
        hidden.hidden = true;
        workspace.apply(
            &HostUpdate::Catalog(Box::new(Catalog {
                projects: vec![
                    Project::new("work", "Work", []),
                    hidden,
                    Project::new("home", "Home", []),
                ],
                ..Catalog::default()
            })),
            0,
        );
        let _ = workspace.select_project(&"work".into());
        let mut expected = Vec::new();
        for i in (0..115).rev() {
            let id = format!("run-{i:03}");
            let started = format!("2026-12-{:02}", i % 8 + 1);
            let run = RunView::new(
                RunId(id.as_str().into()),
                format!("Work {i}"),
                "coder",
                "model",
            )
            .started(started.clone())
            .in_project("work", "work");
            if i != 50 {
                expected.push((std::cmp::Reverse(started), id));
            }
            workspace.apply(&HostUpdate::Run(Box::new(run)), 0);
        }
        workspace.synced.closed.insert(RunId("run-050".into()));
        for project in ["hidden", "home"] {
            let run = RunView::new(
                RunId(project.into()),
                "Foreign",
                "coder",
                "model",
            )
            .in_project(project, project);
            workspace.apply(&HostUpdate::Run(Box::new(run)), 0);
        }
        workspace.navigate(WorkspaceRoute::Run(RunId("run-065".into())));
        expected.sort();
        let all_ids: Vec<_> = expected.into_iter().map(|(_, id)| id).collect();

        let limit = NonZeroUsize::new(1000).unwrap();
        let first = workspace.client_navigation(limit, None).unwrap();
        assert_eq!(first.runs.len(), MAX_RUN_PAGE);
        assert_eq!(first.project.as_deref(), Some("work"));
        assert_eq!(
            first
                .projects
                .iter()
                .map(|project| project.id.as_str())
                .collect::<Vec<_>>(),
            ["work", "home"]
        );
        let mut ordered = first
            .runs
            .iter()
            .map(|run| run.id.clone())
            .collect::<Vec<_>>();
        let mut selected = first.runs.iter().filter(|run| run.selected).count();
        let mut cursor = first.next.clone();
        while let Some(after) = cursor {
            let page =
                workspace.client_navigation(limit, Some(&after)).unwrap();
            assert_eq!(page.revision, first.revision);
            selected += page.runs.iter().filter(|row| row.selected).count();
            ordered.extend(page.runs.into_iter().map(|row| row.id));
            cursor = page.next;
        }
        assert_eq!(ordered, all_ids);
        assert_eq!(selected, 1);

        for run in workspace.synced.runs.iter_mut() {
            run.items
                .push(Item::Text("PRIVATE TRANSCRIPT SENTINEL ".repeat(2048)));
        }
        let unchanged = workspace.client_navigation(limit, None).unwrap();
        assert_eq!(first, unchanged);
        let encoded = serde_json::to_string(&unchanged).unwrap();
        assert!(encoded.len() < 10 * 1024);
        assert!(!encoded.contains("PRIVATE"));
        workspace
            .synced
            .runs
            .iter_mut()
            .find(|run| run.id.0.as_ref() == "run-065")
            .unwrap()
            .title
            .push_str(" changed");
        assert_eq!(
            workspace.client_navigation(limit, first.next.as_ref()),
            Err(Error::StaleCursor)
        );
        workspace.select_project(&"home".into());
        assert_eq!(
            workspace.client_navigation(limit, first.next.as_ref()),
            Err(Error::StaleCursor)
        );
    }
}

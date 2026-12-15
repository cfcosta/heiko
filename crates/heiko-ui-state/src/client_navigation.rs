//! Owned navigation data for the replaceable window root.

use std::{
    collections::BTreeMap,
    num::NonZeroUsize,
    ops::{Deref, DerefMut},
    sync::atomic::{AtomicU64, Ordering},
};

use heiko_agent::tool::RunId;
use heiko_crdt::canonical::{hash_value_with_size, hex_encode};
use heiko_ui_client::{Revision, route::Route};
use serde::{Deserialize, Serialize};

use crate::{
    update::HostUpdate,
    view::{RunStatus, RunView},
    workspace::{Synced, headless::HeadlessWorkspace, is_streaming_delta},
};

pub const MAX_RUN_PAGE: usize = 50;

#[derive(
    Debug,
    Clone,
    PartialEq,
    Eq,
    Serialize,
    Deserialize,
    minicbor::Encode,
    minicbor::Decode,
)]
#[serde(deny_unknown_fields)]
pub struct Cursor {
    #[n(0)]
    project: Option<String>,
    #[n(1)]
    revision: Revision,
    #[n(2)]
    after: String,
}

#[derive(
    Debug, Clone, PartialEq, Eq, Serialize, minicbor::Encode, minicbor::Decode,
)]
pub struct NavigationSnapshot {
    #[n(0)]
    pub revision: Revision,
    #[n(1)]
    pub route: Route,
    #[n(2)]
    pub project: Option<String>,
    #[n(3)]
    pub projects: Vec<ProjectRow>,
    #[n(4)]
    pub runs: Vec<RunRow>,
    #[n(5)]
    pub next: Option<Cursor>,
}

#[derive(
    Debug, Clone, PartialEq, Eq, Serialize, minicbor::Encode, minicbor::Decode,
)]
pub struct ProjectRow {
    #[n(0)]
    pub id: String,
    #[n(1)]
    pub name: String,
    #[n(2)]
    pub repositories: usize,
}

#[derive(
    Debug, Clone, PartialEq, Eq, Serialize, minicbor::Encode, minicbor::Decode,
)]
pub struct RunRow {
    #[n(0)]
    pub id: String,
    #[n(1)]
    pub title: String,
    #[n(2)]
    pub status: Status,
    #[n(3)]
    pub started: String,
    #[n(4)]
    pub selected: bool,
}

pub use heiko_ui_client::common::RunStatus as Status;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Error {
    StaleCursor,
}

static NEXT_VERSION: AtomicU64 = AtomicU64::new(1);

fn version() -> u64 {
    NEXT_VERSION.fetch_add(1, Ordering::Relaxed)
}

/// Tracks mutable access to the workspace replica without changing its
/// serialized form or the host's independent replica.
#[derive(Debug)]
pub struct WorkspaceReplica {
    state: Synced,
    version: u64,
}

impl Default for WorkspaceReplica {
    fn default() -> Self {
        Self {
            state: Synced::default(),
            version: version(),
        }
    }
}

impl Deref for WorkspaceReplica {
    type Target = Synced;
    fn deref(&self) -> &Synced {
        &self.state
    }
}

impl DerefMut for WorkspaceReplica {
    fn deref_mut(&mut self) -> &mut Synced {
        self.version = version();
        &mut self.state
    }
}

impl PartialEq<Synced> for WorkspaceReplica {
    fn eq(&self, other: &Synced) -> bool {
        self.state == *other
    }
}

impl PartialEq<WorkspaceReplica> for Synced {
    fn eq(&self, other: &WorkspaceReplica) -> bool {
        self.eq(&other.state)
    }
}

impl WorkspaceReplica {
    pub(crate) fn streaming(
        &mut self,
        event: &heiko_agent::event::RunEvent,
    ) -> &mut Synced {
        if !is_streaming_delta(event) {
            self.version = version();
        }
        &mut self.state
    }

    /// A host replacement with the same header, or a streaming text delta,
    /// keeps navigation valid without consulting transcript contents.
    pub(crate) fn updating(&mut self, update: &HostUpdate) -> &mut Synced {
        let keep = match update {
            HostUpdate::Event(event) => is_streaming_delta(event),
            HostUpdate::Run(run) => {
                let mut matches =
                    self.state.runs.iter().filter(|known| known.id == run.id);
                matches.next().is_some_and(|known| {
                    known.project == run.project
                        && known.title == run.title
                        && known.started == run.started
                        && public_status(known) == public_status(run)
                }) && matches.next().is_none()
            }
            _ => false,
        };
        if !keep {
            self.version = version();
        }
        &mut self.state
    }
}

pub(crate) fn public_status(run: &RunView) -> Status {
    match run.status {
        RunStatus::Planning => Status::Planning,
        RunStatus::Running => Status::Running,
        RunStatus::Finished(_) => Status::Finished,
        RunStatus::Interrupted => Status::Interrupted,
    }
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct NavigationWork {
    pub builds: usize,
    pub source_visits: usize,
    pub headers: usize,
    pub canonical_bytes: usize,
    pub rows: usize,
}

#[derive(Default)]
pub(crate) struct Cache {
    view: Option<View>,
    work: NavigationWork,
    selected: Option<SelectedPosition>,
    selected_work: SelectedRunWork,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct SelectedRunWork {
    pub builds: usize,
    pub source_visits: usize,
}

struct SelectedPosition {
    version: u64,
    id: RunId,
    index: Option<usize>,
}

struct View {
    version: u64,
    revision: Revision,
    route: Route,
    project: Option<String>,
    projects: Vec<ProjectRow>,
    rows: Vec<RunRow>,
    positions: BTreeMap<String, usize>,
}

impl View {
    fn build(
        workspace: &HeadlessWorkspace,
        route: Route,
        project: Option<String>,
        work: &mut NavigationWork,
    ) -> Self {
        let projects: Vec<_> = workspace
            .synced
            .catalog
            .listed_projects()
            .map(|project| ProjectRow {
                id: project.id.0.clone(),
                name: project.name.clone(),
                repositories: project.repos.len(),
            })
            .collect();
        let selected = workspace.route().run();
        let mut rows: Vec<_> = workspace
            .synced
            .runs
            .iter()
            .filter(|run| {
                project.as_deref() == Some(run.project.as_str())
                    && !workspace.synced.closed.contains(&run.id)
            })
            .map(|run| RunRow {
                id: run.id.0.to_string(),
                title: run.title.clone(),
                status: public_status(run),
                started: run.started.clone(),
                selected: selected == Some(&run.id),
            })
            .collect();
        rows.sort_unstable_by(|a, b| {
            b.started.cmp(&a.started).then_with(|| a.id.cmp(&b.id))
        });
        let (digest, size) =
            hash_value_with_size(&(&route, &project, &projects, &rows))
                .expect("navigation contains only serializable data");
        work.builds += 1;
        work.source_visits += workspace.synced.runs.len();
        work.headers += rows.len();
        work.canonical_bytes += size;
        let mut positions = BTreeMap::new();
        for (index, row) in rows.iter().enumerate() {
            positions.entry(row.id.clone()).or_insert(index);
        }
        Self {
            version: workspace.synced.version,
            revision: Revision::new(hex_encode(&digest)),
            route,
            project,
            projects,
            rows,
            positions,
        }
    }

    fn page(
        &self,
        limit: NonZeroUsize,
        cursor: Option<&Cursor>,
    ) -> Result<NavigationSnapshot, Error> {
        let start = if let Some(cursor) = cursor {
            if cursor.revision != self.revision
                || cursor.project != self.project
            {
                return Err(Error::StaleCursor);
            }
            self.positions
                .get(&cursor.after)
                .ok_or(Error::StaleCursor)?
                + 1
        } else {
            0
        };
        let end = (start + limit.get().min(MAX_RUN_PAGE)).min(self.rows.len());
        let next = (end < self.rows.len()).then(|| Cursor {
            project: self.project.clone(),
            revision: self.revision.clone(),
            after: self.rows[end - 1].id.clone(),
        });
        Ok(NavigationSnapshot {
            revision: self.revision.clone(),
            route: self.route.clone(),
            project: self.project.clone(),
            projects: self.projects.clone(),
            runs: self.rows[start..end].to_vec(),
            next,
        })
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
        let project = self.active_project_id().map(|id| id.0);
        let mut cache = self.navigation.lock().expect("navigation cache");
        if cache.view.as_ref().is_none_or(|view| {
            view.version != self.synced.version
                || view.route != route
                || view.project != project
        }) {
            cache.view =
                Some(View::build(self, route, project, &mut cache.work));
        }
        let page = cache
            .view
            .as_ref()
            .expect("cached navigation view")
            .page(limit, cursor)?;
        cache.work.rows += page.runs.len();
        Ok(page)
    }

    pub(crate) fn indexed_selected_run(&self, id: &RunId) -> Option<&RunView> {
        let runs = &self.synced.runs;
        let mut cache = self.navigation.lock().expect("navigation cache");
        if cache.selected.as_ref().is_none_or(|cached| {
            cached.version != self.synced.version
                || &cached.id != id
                || cached.index.is_some_and(|index| {
                    runs.get(index).is_none_or(|run| &run.id != id)
                })
        }) {
            let index = runs.iter().position(|run| &run.id == id);
            cache.selected_work.builds += 1;
            cache.selected_work.source_visits +=
                index.map_or(runs.len(), |index| index + 1);
            cache.selected = Some(SelectedPosition {
                version: self.synced.version,
                id: id.clone(),
                index,
            });
        }
        cache
            .selected
            .as_ref()?
            .index
            .and_then(|index| runs.get(index))
    }

    /// Native projection work counters for the selected run.
    pub fn selected_run_work(&self) -> SelectedRunWork {
        self.navigation
            .lock()
            .expect("navigation cache")
            .selected_work
    }

    /// Work counters for profiling the native projection. These values never
    /// become part of a client navigation payload.
    pub fn navigation_work(&self) -> NavigationWork {
        self.navigation.lock().expect("navigation cache").work
    }
}

#[cfg(test)]
mod tests {
    use heiko_agent::tool::RunId;

    use super::*;
    use crate::{
        catalog::{Catalog, Project},
        route::Route as WorkspaceRoute,
        test_support::replica,
        update::HostUpdate,
        view::Item,
    };

    fn navigation_catalog() -> Catalog {
        let mut hidden = Project::new("hidden", "Hidden", []);
        hidden.hidden = true;
        Catalog {
            projects: vec![
                Project::new("work", "Work", []),
                Project::new("home", "Home", []),
                hidden,
            ],
            ..Catalog::default()
        }
    }

    #[test]
    fn navigation_header_work_builds_once_per_fixture_and_counts_only_page_rows()
     {
        use crate::view::Item;

        let limit = NonZeroUsize::new(50).unwrap();
        for (count, pages, bytes) in
            [(16, 1, 616), (256, 6, 9498), (1024, 21, 37914)]
        {
            let mut ws = HeadlessWorkspace::new(replica(5));
            let _ = ws.apply(
                &HostUpdate::Catalog(Box::new(Catalog {
                    projects: vec![Project::new("work", "Work", [])],
                    ..Catalog::default()
                })),
                0,
            );
            ws.select_project(&"work".into());
            ws.navigate(WorkspaceRoute::inbox());
            for i in (0..count).rev() {
                let run = RunView::new(
                    RunId(format!("run-{i:05}").into()),
                    format!("Work {i:05}"),
                    "coder",
                    "model",
                )
                .started("2026-12-01")
                .in_project("work", "work");
                ws.apply(&HostUpdate::Run(Box::new(run)), 0);
            }
            let first = ws.client_navigation(limit, None).unwrap();
            let measured = ws.navigation_work();
            assert_eq!(measured.builds, 1);
            assert_eq!(measured.source_visits, count);
            assert_eq!(measured.headers, count);
            assert_eq!(measured.canonical_bytes, bytes, "{count} runs");
            assert_eq!(measured.rows, count.min(50));
            assert_eq!(ws.client_navigation(limit, None).unwrap(), first);
            let mut ids: Vec<_> =
                first.runs.iter().map(|run| run.id.clone()).collect();
            let mut cursor = first.next.clone();
            let mut visited = 1;
            while let Some(next) = cursor {
                let next = ws.client_navigation(limit, Some(&next)).unwrap();
                assert_eq!(next.revision, first.revision);
                visited += 1;
                ids.extend(next.runs.into_iter().map(|run| run.id));
                cursor = next.next;
            }
            assert_eq!(visited, pages);
            assert_eq!(
                ids,
                (0..count)
                    .map(|i| format!("run-{i:05}"))
                    .collect::<Vec<_>>()
            );
            assert_eq!(
                ws.navigation_work(),
                NavigationWork {
                    rows: count + count.min(50),
                    ..measured
                }
            );

            let mut last = ws.synced.runs.last().unwrap().clone();
            last.items
                .push(Item::Text("PRIVATE_TRANSCRIPT".repeat(200)));
            let id = last.id.clone();
            ws.apply(&HostUpdate::Run(Box::new(last)), 1);
            let after_text = ws.client_navigation(limit, None).unwrap();
            assert_eq!(after_text, first);
            assert_eq!(ws.navigation_work().builds, 1);
            assert_eq!(
                ws.navigation_work().canonical_bytes,
                measured.canonical_bytes
            );
            assert!(
                !serde_json::to_string(&after_text)
                    .unwrap()
                    .contains("PRIVATE_TRANSCRIPT")
            );
            if let Some(cursor) = &first.next {
                ws.apply(
                    &HostUpdate::Titled {
                        run: id,
                        title: "Off-page change".into(),
                    },
                    2,
                );
                assert_eq!(
                    ws.client_navigation(limit, Some(cursor)),
                    Err(Error::StaleCursor)
                );
                assert_eq!(ws.navigation_work().builds, 2);
            }
        }
    }

    #[test]
    fn navigation_header_work_matches_an_independent_walk_across_replica_changes()
     {
        let limit = NonZeroUsize::new(13).unwrap();
        for seed in 0..24 {
            let mut ws = HeadlessWorkspace::new(replica(8));
            let mut snapshot = Synced {
                catalog: navigation_catalog(),
                ..Synced::default()
            };
            let mut expected = Vec::new();
            for i in (0..(33 + seed)).rev() {
                let project = ["work", "home", "hidden"][(i + seed) % 3];
                let id = format!("run-{i:03}");
                let title = format!("Title {i}");
                let started = format!("2026-12-{:02}", 1 + (i / 3 + seed) % 4);
                let run = RunView::new(
                    RunId(id.as_str().into()),
                    title.clone(),
                    "coder",
                    "model",
                )
                .started(started.clone())
                .in_project(project, project);
                let closed = (i + seed) % 7 == 0;
                let selected_status = if i % 2 == 0 {
                    RunStatus::Running
                } else {
                    RunStatus::Planning
                };
                let mut run = run;
                run.status = selected_status;
                if closed {
                    snapshot.closed.insert(run.id.clone());
                }
                snapshot.runs.push(run);
                expected.push((
                    id,
                    title,
                    started,
                    project,
                    closed,
                    i % 2 == 0,
                ));
            }
            ws.apply(&HostUpdate::Snapshot(Box::new(snapshot.clone())), 0);

            let check =
                |ws: &HeadlessWorkspace,
                 expected: &[(String, String, String, &str, bool, bool)],
                 project: &str,
                 selected: Option<&str>| {
                    let mut rows = expected
                        .iter()
                        .filter(|(_, _, _, owner, closed, _)| {
                            *owner == project && !closed
                        })
                        .map(|(id, title, started, _, _, running)| RunRow {
                            id: id.clone(),
                            title: title.clone(),
                            started: started.clone(),
                            status: if *running {
                                Status::Running
                            } else {
                                Status::Planning
                            },
                            selected: selected == Some(id.as_str()),
                        })
                        .collect::<Vec<_>>();
                    rows.sort_by_key(|row| {
                        (std::cmp::Reverse(row.started.clone()), row.id.clone())
                    });
                    let first = ws.client_navigation(limit, None).unwrap();
                    assert_eq!(first.project.as_deref(), Some(project));
                    assert!(
                        first.projects.iter().all(|row| row.id != "hidden")
                    );
                    let mut cursor = None;
                    let mut covered = 0;
                    loop {
                        let page = ws
                            .client_navigation(limit, cursor.as_ref())
                            .unwrap();
                        let end = (covered + limit.get()).min(rows.len());
                        assert_eq!(page.runs, rows[covered..end]);
                        assert_eq!(page.revision, first.revision);
                        assert_eq!(
                            page.next,
                            (end < rows.len()).then(|| Cursor {
                                project: Some(project.to_owned()),
                                revision: first.revision.clone(),
                                after: rows[end - 1].id.clone(),
                            })
                        );
                        covered = end;
                        cursor = page.next;
                        if cursor.is_none() {
                            break;
                        }
                    }
                    assert_eq!(covered, rows.len());
                    first
                };

            ws.select_project(&"work".into());
            ws.navigate(WorkspaceRoute::inbox());
            let work = check(&ws, &expected, "work", None);
            let sampled = &work.runs.first().unwrap().id;
            ws.navigate(WorkspaceRoute::Run(RunId(sampled.as_str().into())));
            check(&ws, &expected, "work", Some(sampled));
            ws.select_project(&"home".into());
            check(&ws, &expected, "home", None);

            let id = expected
                .iter()
                .find(|(_, _, _, p, closed, _)| *p == "home" && !closed)
                .unwrap()
                .0
                .clone();
            snapshot.runs.retain(|run| run.id.0.as_ref() != id);
            expected.retain(|(candidate, ..)| candidate != &id);
            let renamed = snapshot
                .runs
                .iter_mut()
                .find(|run| run.project.as_str() == "home")
                .unwrap();
            renamed.title = "Renamed through snapshot".into();
            expected
                .iter_mut()
                .find(|(id, ..)| id == renamed.id.0.as_ref())
                .unwrap()
                .1 = renamed.title.clone();
            ws.apply(&HostUpdate::Snapshot(Box::new(snapshot)), 1);
            check(&ws, &expected, "home", None);
        }
    }

    #[test]
    fn client_navigation_snapshot_pages_visible_headers_without_transcripts() {
        let mut workspace = HeadlessWorkspace::new(replica(1));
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

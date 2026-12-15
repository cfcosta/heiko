//! Scoped reads of native workspace data for client presentation.

use heiko_crdt::canonical::{hash_value, hex_encode};
use heiko_ui_client::{
    Revision,
    common::{
        RUN_HEADER_VERSION as VERSION,
        RunHeader as Header,
        RunHeaderRead as Read,
    },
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

#[cfg(test)]
mod tests {
    use heiko_agent::tool::RunId;
    use heiko_ui_client::common::RunStatus as Status;

    use super::*;
    use crate::{
        catalog::{Catalog, Project},
        route::Route,
        test_support::replica,
        update::HostUpdate,
        view::{Item, RunView},
    };

    fn seeded(count: usize, messages: usize) -> HeadlessWorkspace {
        let mut workspace = HeadlessWorkspace::new(replica(7));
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
        let mut phone = HeadlessWorkspace::new(replica(8));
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

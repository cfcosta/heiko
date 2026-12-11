//! Active work (ADR 0080): every open run of every project the person
//! keeps, in one list, sorted into what needs them, what is working and
//! what sits idle. The list is derived from the synced state alone, so a
//! phone and the desktop show the same rows, and it is the same whichever
//! project is open.

use heiko_agent::tool::RunId;
use heiko_ui_plugin::ProjectId;

use crate::{
    attention::Attention,
    view::{Origin, RunView},
    workspace::{headless::run_attention, synced::Synced},
};

/// Where a run of [`ActiveWork`] is listed.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Lane {
    /// It asks, would conflict, is ready to land, failed, was cut off,
    /// or said something the person has not read.
    NeedsYou,
    /// It is going.
    Working,
    /// It stopped and waits for the person's next message, at their
    /// pace.
    Idle,
}

impl Lane {
    pub const ALL: [Self; 3] = [Self::NeedsYou, Self::Working, Self::Idle];

    /// The lane's heading.
    pub fn title(self) -> &'static str {
        match self {
            Self::NeedsYou => "Needs you",
            Self::Working => "Working",
            Self::Idle => "Idle",
        }
    }

    /// The lane `run` belongs in, from its attention and what of it is
    /// unread.
    pub fn of(run: &RunView, attention: &Attention, unread: usize) -> Self {
        if attention.needs_you()
            || unread > 0
            || matches!(attention, Attention::Failed | Attention::Interrupted)
        {
            Self::NeedsYou
        } else if run.status.is_live() {
            Self::Working
        } else {
            Self::Idle
        }
    }
}

/// One row of [`ActiveWork`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ActiveRun {
    pub run: RunId,
    pub project: ProjectId,
    /// The project's name, as the switcher shows it.
    pub project_name: String,
    pub title: String,
    /// The issue it works on, when it has one.
    pub issue: Option<String>,
    pub lane: Lane,
    pub attention: Attention,
    /// Replies the person has not read.
    pub unread: usize,
    /// It is going: it can be stopped. One that is not can be closed.
    pub live: bool,
}

/// Every open top-level run and fork of the listed projects, by lane:
/// what needs the person first. A sub-agent is its parent's, a closed
/// run or one that landed or was dropped is no longer work, and a run of
/// a hidden project is not listed.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ActiveWork {
    pub runs: Vec<ActiveRun>,
}

impl ActiveWork {
    /// Gathers the active work of `synced`, given how many replies of
    /// each run are unread on this device and which project each run is
    /// of.
    pub fn of(
        synced: &Synced,
        unread: impl Fn(&RunView) -> usize,
        project_of: impl Fn(&RunView) -> ProjectId,
    ) -> Self {
        let catalog = &synced.catalog;
        let order: Vec<&ProjectId> = catalog
            .listed_projects()
            .map(|project| &project.id)
            .collect();
        let mut runs: Vec<(usize, usize, ActiveRun)> = synced
            .runs
            .iter()
            .enumerate()
            .filter(|(_, run)| {
                !synced.closed.contains(&run.id)
                    && run.ending.is_none()
                    && !matches!(run.origin, Origin::SubAgent { .. })
            })
            .filter_map(|(at, run)| {
                let project = project_of(run);
                let place = order.iter().position(|id| **id == project)?;
                let attention = run_attention(run);
                let unread = unread(run);
                let lane = Lane::of(run, &attention, unread);
                Some((
                    place,
                    at,
                    ActiveRun {
                        run: run.id.clone(),
                        project_name: catalog.project_name(&project).to_owned(),
                        project,
                        title: run.title.clone(),
                        issue: run.issue.clone(),
                        lane,
                        attention,
                        unread,
                        live: run.status.is_live(),
                    },
                ))
            })
            .collect();
        runs.sort_by_key(|(place, at, row)| {
            let lane = Lane::ALL.iter().position(|lane| *lane == row.lane);
            (lane, *place, *at)
        });
        Self {
            runs: runs.into_iter().map(|(_, _, row)| row).collect(),
        }
    }

    /// The rows of `lane`, in order.
    pub fn lane(&self, lane: Lane) -> impl Iterator<Item = &ActiveRun> {
        self.runs.iter().filter(move |row| row.lane == lane)
    }

    /// How many need the person.
    pub fn needs_you(&self) -> usize {
        self.lane(Lane::NeedsYou).count()
    }

    pub fn is_empty(&self) -> bool {
        self.runs.is_empty()
    }

    pub fn len(&self) -> usize {
        self.runs.len()
    }
}

#[cfg(test)]
mod tests {
    use std::collections::HashSet;

    use hegel::{TestCase, generators as gs};
    use heiko_agent::event::StopReason;
    use heiko_crdt::dot::ReplicaId;

    use super::*;
    use crate::{
        catalog::{Catalog, Project},
        route::Route,
        update::HostUpdate,
        view::{Ending, RunStatus},
        workspace::{WorkspaceEvent, headless::HeadlessWorkspace},
    };

    /// The projects: two the person keeps, and one hidden.
    const PROJECTS: [(&str, bool); 3] =
        [("heiko", false), ("docbert", false), ("old", true)];

    fn workspace() -> HeadlessWorkspace {
        let mut catalog = Catalog::default();
        for (id, hidden) in PROJECTS {
            let mut project = Project::new(id, id, []);
            project.hidden = hidden;
            catalog.projects.push(project);
        }
        let mut ws = HeadlessWorkspace::new(ReplicaId::from_bytes([3; 16]));
        ws.apply(&HostUpdate::Catalog(Box::new(catalog)), 1);
        ws
    }

    fn statuses() -> [RunStatus; 6] {
        [
            RunStatus::Planning,
            RunStatus::Running,
            RunStatus::Finished(StopReason::Stop),
            RunStatus::Finished(StopReason::Cancelled),
            RunStatus::Finished(StopReason::Error("boom".into())),
            RunStatus::Interrupted,
        ]
    }

    /// What the model knows of a run.
    #[derive(Debug, Clone)]
    struct Kept {
        id: RunId,
        project: usize,
        status: RunStatus,
        sub_agent: bool,
        dropped: bool,
    }

    impl Kept {
        fn view(&self) -> RunView {
            let mut view = RunView::new(
                self.id.clone(),
                self.id.0.as_ref(),
                "coder",
                "test",
            );
            view.project = ProjectId::from(PROJECTS[self.project].0);
            view.status = self.status.clone();
            if self.sub_agent {
                view.origin = Origin::SubAgent {
                    parent: RunId("parent".into()),
                };
            }
            if self.dropped {
                view.ending = Some(Ending::Dropped);
            }
            view
        }

        fn lane(&self) -> Lane {
            match &self.status {
                RunStatus::Planning | RunStatus::Running => Lane::Working,
                RunStatus::Finished(StopReason::Error(_))
                | RunStatus::Interrupted => Lane::NeedsYou,
                RunStatus::Finished(_) => Lane::Idle,
            }
        }
    }

    struct Model {
        ws: HeadlessWorkspace,
        runs: Vec<Kept>,
        closed: HashSet<RunId>,
        made: usize,
    }

    impl Model {
        fn new() -> Self {
            Self {
                ws: workspace(),
                runs: Vec::new(),
                closed: HashSet::new(),
                made: 0,
            }
        }

        /// The rows the model says, in order: by lane, then the project's
        /// place, then the sidebar's order of the runs.
        fn expected(&self) -> Vec<(RunId, Lane, &'static str)> {
            let place_of = |id: &RunId| {
                self.ws
                    .synced
                    .runs
                    .iter()
                    .position(|run| &run.id == id)
                    .unwrap()
            };
            let mut rows: Vec<(
                usize,
                usize,
                usize,
                RunId,
                Lane,
                &'static str,
            )> = self
                .runs
                .iter()
                .map(|run| (place_of(&run.id), run))
                .filter(|(_, run)| {
                    !PROJECTS[run.project].1
                        && !run.sub_agent
                        && !run.dropped
                        && !self.closed.contains(&run.id)
                })
                .map(|(at, run)| {
                    let lane = run.lane();
                    let place =
                        Lane::ALL.iter().position(|l| *l == lane).unwrap();
                    (
                        place,
                        run.project,
                        at,
                        run.id.clone(),
                        lane,
                        PROJECTS[run.project].0,
                    )
                })
                .collect();
            rows.sort_by_key(|(lane, project, at, ..)| (*lane, *project, *at));
            rows.into_iter()
                .map(|(_, _, _, id, lane, project)| (id, lane, project))
                .collect()
        }

        fn check(&self) {
            let work = self.ws.active_work();
            let got: Vec<(RunId, Lane, &str)> = work
                .runs
                .iter()
                .map(|row| (row.run.clone(), row.lane, row.project.0.as_str()))
                .collect();
            let want: Vec<(RunId, Lane, &str)> = self.expected();
            assert_eq!(got, want);
            for row in &work.runs {
                let kept =
                    self.runs.iter().find(|run| run.id == row.run).unwrap();
                assert_eq!(row.live, kept.status.is_live(), "{}", row.run);
                assert_eq!(row.project_name, PROJECTS[kept.project].0);
            }
            assert_eq!(
                work.needs_you(),
                want.iter()
                    .filter(|(_, lane, _)| *lane == Lane::NeedsYou)
                    .count()
            );
        }

        fn a_run(&self, tc: &TestCase) -> Option<Kept> {
            (!self.runs.is_empty()).then(|| {
                let at = tc.draw(
                    gs::integers::<usize>().max_value(self.runs.len() - 1),
                );
                self.runs[at].clone()
            })
        }
    }

    #[hegel::state_machine]
    impl Model {
        #[rule(weight = 4)]
        fn start(&mut self, tc: TestCase) {
            self.made += 1;
            let statuses = statuses();
            let kept = Kept {
                id: RunId(format!("run-{}", self.made).into()),
                project: tc.draw(
                    gs::integers::<usize>().max_value(PROJECTS.len() - 1),
                ),
                status: statuses[tc.draw(
                    gs::integers::<usize>().max_value(statuses.len() - 1),
                )]
                .clone(),
                sub_agent: tc.draw(gs::integers::<u8>().max_value(5)) == 0,
                dropped: false,
            };
            self.ws.apply(&HostUpdate::Run(Box::new(kept.view())), 2);
            self.runs.push(kept);
            self.check();
        }

        #[rule(weight = 4)]
        fn status(&mut self, tc: TestCase) {
            let Some(mut kept) = self.a_run(&tc) else {
                return;
            };
            let statuses = statuses();
            kept.status = statuses[tc
                .draw(gs::integers::<usize>().max_value(statuses.len() - 1))]
            .clone();
            self.ws.apply(&HostUpdate::Run(Box::new(kept.view())), 3);
            let at =
                self.runs.iter().position(|run| run.id == kept.id).unwrap();
            self.runs[at] = kept;
            self.check();
        }

        #[rule(weight = 1)]
        fn drop_run(&mut self, tc: TestCase) {
            let Some(mut kept) = self.a_run(&tc) else {
                return;
            };
            kept.dropped = true;
            self.ws.apply(&HostUpdate::Run(Box::new(kept.view())), 4);
            let at =
                self.runs.iter().position(|run| run.id == kept.id).unwrap();
            self.runs[at] = kept;
            self.check();
        }

        #[rule(weight = 2)]
        fn close(&mut self, tc: TestCase) {
            let Some(kept) = self.a_run(&tc) else { return };
            let event = self.ws.close_run(&kept.id, 5);
            assert!(matches!(
                event,
                WorkspaceEvent::CloseRun { ref run, class_a: Some(_) } if *run == kept.id
            ));
            self.closed.insert(kept.id);
            self.check();
        }

        #[rule(weight = 2)]
        fn select(&mut self, tc: TestCase) {
            let project =
                PROJECTS[tc.draw(gs::integers::<usize>().max_value(1))].0;
            let before = self.ws.active_work();
            self.ws.select_project(&ProjectId::from(project));
            assert_eq!(
                self.ws.active_work(),
                before,
                "the open project changes no row"
            );
            self.check();
        }

        #[rule(weight = 3)]
        fn open(&mut self, tc: TestCase) {
            let work = self.ws.active_work();
            if work.is_empty() {
                return;
            }
            let at = tc.draw(gs::integers::<usize>().max_value(work.len() - 1));
            let row = &work.runs[at];
            self.ws.open_active(&row.run);
            assert_eq!(self.ws.project.as_ref(), Some(&row.project));
            assert_eq!(self.ws.route(), &Route::Run(row.run.clone()));
            assert_eq!(
                self.ws.active_work(),
                work,
                "opening a run changes no row"
            );
            self.check();
        }
    }

    #[hegel::test(test_cases = 150)]
    fn active_work_lists_every_open_run_of_every_kept_project(tc: TestCase) {
        hegel::stateful::machine(Model::new()).steps(30).run(tc);
    }

    /// The lanes, by example: one run of each kind, in two projects and a
    /// hidden one, and what is never listed.
    #[test]
    fn needs_you_then_working_then_idle_across_projects() {
        let mut model = Model::new();
        let runs = [
            ("idle", 0, RunStatus::Finished(StopReason::Stop), false),
            ("working-docbert", 1, RunStatus::Running, false),
            (
                "failed-docbert",
                1,
                RunStatus::Finished(StopReason::Error("x".into())),
                false,
            ),
            ("hidden", 2, RunStatus::Running, false),
            ("sub", 0, RunStatus::Running, true),
            ("working-heiko", 0, RunStatus::Running, false),
            ("cut-off", 0, RunStatus::Interrupted, false),
        ];
        for (id, project, status, sub_agent) in runs {
            let kept = Kept {
                id: RunId(id.into()),
                project,
                status,
                sub_agent,
                dropped: false,
            };
            model.ws.apply(&HostUpdate::Run(Box::new(kept.view())), 2);
            model.runs.push(kept);
        }
        let ids = |ws: &HeadlessWorkspace| -> Vec<String> {
            ws.active_work()
                .runs
                .iter()
                .map(|row| row.run.0.to_string())
                .collect()
        };
        assert_eq!(
            ids(&model.ws),
            [
                "cut-off",
                "failed-docbert",
                "working-heiko",
                "working-docbert",
                "idle"
            ]
        );
        assert_eq!(model.ws.active_work().needs_you(), 2);
        model.ws.close_run(&RunId("idle".into()), 3);
        assert_eq!(
            ids(&model.ws),
            [
                "cut-off",
                "failed-docbert",
                "working-heiko",
                "working-docbert"
            ]
        );
        model.ws.select_project(&ProjectId::from("heiko"));
        model.ws.open_active(&RunId("failed-docbert".into()));
        assert_eq!(model.ws.project, Some(ProjectId::from("docbert")));
        assert_eq!(
            model.ws.route(),
            &Route::Run(RunId("failed-docbert".into()))
        );
    }
}

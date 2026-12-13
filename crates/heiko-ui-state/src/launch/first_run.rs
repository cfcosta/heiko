//! The first run asked for at the end of onboarding starts in the
//! project being set up, and only once it is there (issue #109).

use hegel::{TestCase, generators as gs};
use heiko_crdt::dot::ReplicaId;
use heiko_ui_plugin::{ProjectId, RepoId};

use crate::{
    catalog::{Catalog, Project, Repo},
    models::ModelChoice,
    route::Route,
    setup::{CloneState, RepoClone, SetupUpdate},
    update::HostUpdate,
    workspace::{
        AddTo,
        WorkspaceEvent,
        headless::{FirstRunWait, HeadlessWorkspace},
    },
};

const TASK: &str = "honor Retry-After on 429s";

/// The catalog before onboarding: one project there already.
fn before() -> Catalog {
    Catalog {
        repos: vec![Repo::new("org/old", "/tmp/old").in_project("old")],
        projects: vec![Project::new(
            "old",
            "old",
            [RepoId("org/old".to_owned())],
        )],
        ..Catalog::default()
    }
}

/// The catalog once the new project `fresh` holds its clone.
fn after() -> Catalog {
    let mut catalog = before();
    catalog
        .repos
        .push(Repo::new("org/web", "/tmp/web").in_project("p-fresh"));
    catalog.projects.push(Project::new(
        "p-fresh",
        "fresh",
        [RepoId("org/web".to_owned())],
    ));
    catalog
}

fn clone(state: CloneState, ready: bool) -> HostUpdate {
    HostUpdate::Setup(SetupUpdate::Clone(RepoClone {
        name: "org/web".into(),
        state,
        id: ready.then(|| RepoId("org/web".to_owned())),
    }))
}

/// Onboarding that cloned `org/web` into the new project `fresh`, its
/// clone and the catalog still on their way.
fn onboarding() -> HeadlessWorkspace {
    let mut ws = HeadlessWorkspace::new(ReplicaId::from_bytes([3; 16]));
    ws.apply(&HostUpdate::Catalog(Box::new(before())), 1);
    ws.adding_to = AddTo::New("fresh".into());
    ws.apply(
        &clone(
            CloneState::Cloning {
                share: 0.0,
                detail: "starting".into(),
            },
            false,
        ),
        2,
    );
    ws
}

fn new_runs(events: &[WorkspaceEvent]) -> Vec<(String, String)> {
    events
        .iter()
        .filter_map(|event| match event {
            WorkspaceEvent::NewRun {
                project, prompt, ..
            } => Some((project.as_str().to_owned(), prompt.clone())),
            _ => None,
        })
        .collect()
}

#[test]
fn the_first_run_waits_for_the_new_project_not_the_existing_one() {
    let mut ws = onboarding();
    let events = ws.start_first_run(TASK.into(), ModelChoice::default(), 3);
    assert!(new_runs(&events).is_empty(), "{events:?}");
    assert_eq!(
        ws.first_run_wait(),
        Some(FirstRunWait::Cloning("org/web".into()))
    );

    // The clone fails: the task is kept.
    let failed = ws.apply(&clone(CloneState::Failed("net".into()), false), 4);
    assert!(new_runs(&failed.events).is_empty());
    assert!(matches!(
        ws.first_run_wait(),
        Some(FirstRunWait::CloneFailed(..))
    ));
    assert_eq!(ws.first_run.as_ref().map(|f| f.prompt.as_str()), Some(TASK));

    // Retried, it clones; the catalog comes after.
    let retried = ws.retry_clone("org/web");
    assert!(retried.is_some());
    let ready = ws.apply(&clone(CloneState::Ready, true), 5);
    assert!(new_runs(&ready.events).is_empty(), "not listed yet");
    assert_eq!(ws.first_run_wait(), Some(FirstRunWait::Project));
    let listed = ws.apply(&HostUpdate::Catalog(Box::new(after())), 6);
    assert_eq!(
        new_runs(&listed.events),
        [("p-fresh".to_owned(), TASK.to_owned())]
    );
    assert_eq!(ws.route(), &Route::NewRun);
    assert_eq!(ws.active_project_id(), Some(ProjectId::from("p-fresh")));
    assert!(ws.first_run.is_none());
    // Nothing more starts it again.
    let again = ws.apply(&HostUpdate::Catalog(Box::new(after())), 7);
    assert!(new_runs(&again.events).is_empty());
}

struct FirstRunModel {
    ws: HeadlessWorkspace,
    visible: String,
    armed: Option<String>,
    left_setup: bool,
    cloned: bool,
    listed: bool,
    started: usize,
    clock: u64,
}

impl FirstRunModel {
    fn tick(&mut self) -> u64 {
        self.clock += 1;
        self.clock
    }

    fn check(&mut self, events: &[WorkspaceEvent]) {
        let expected = if self.cloned && self.listed {
            self.armed
                .take()
                .map(|prompt| ("p-fresh".to_owned(), prompt.trim().to_owned()))
        } else {
            None
        };
        assert_eq!(
            new_runs(events),
            expected.iter().cloned().collect::<Vec<_>>()
        );
        if expected.is_some() {
            self.started += 1;
            self.visible.clear();
            self.left_setup = true;
        }
        assert!(self.started <= 1, "the first run starts once");
        assert_eq!(self.ws.fields.first_task.text(), self.visible);
        assert_eq!(
            self.ws.first_run.as_ref().map(|first| &first.prompt),
            self.armed.as_ref()
        );
    }
}

#[hegel::state_machine]
impl FirstRunModel {
    #[rule]
    fn edit(&mut self, tc: TestCase) {
        if self.left_setup {
            return;
        }
        let next = tc
            .draw(gs::sampled_from(vec![
                TASK,
                "replace the task",
                " with spaces ",
                "",
            ]))
            .to_owned();
        if self.visible != next {
            self.visible = next.clone();
            self.armed = None;
        }
        self.ws.edit_first_task(next);
        self.check(&[]);
    }

    #[rule]
    fn start(&mut self, _tc: TestCase) {
        if self.left_setup {
            return;
        }
        let prompt = self.visible.clone();
        if !prompt.trim().is_empty() {
            self.armed = Some(prompt.clone());
        }
        let now = self.tick();
        let events =
            self.ws.start_first_run(prompt, ModelChoice::default(), now);
        self.check(&events);
    }

    #[rule]
    fn skip(&mut self, _tc: TestCase) {
        self.left_setup = true;
        self.armed = None;
        let events = self.ws.finish_setup();
        self.check(&events);
    }

    #[rule]
    fn clone_reply(&mut self, tc: TestCase) {
        let to = tc.draw(gs::integers::<u8>().min_value(0).max_value(2));
        let (state, ready) = match to {
            0 => (
                CloneState::Cloning {
                    share: 0.5,
                    detail: "objects".into(),
                },
                false,
            ),
            1 => (CloneState::Failed("net".into()), false),
            _ => (CloneState::Ready, true),
        };
        self.cloned = ready;
        let now = self.tick();
        let applied = self.ws.apply(&clone(state, ready), now);
        self.check(&applied.events);
    }

    #[rule]
    fn catalog_reply(&mut self, tc: TestCase) {
        let listed = tc.draw(gs::booleans());
        self.listed = self.listed || listed;
        let catalog = if self.listed { after() } else { before() };
        let now = self.tick();
        let applied =
            self.ws.apply(&HostUpdate::Catalog(Box::new(catalog)), now);
        self.check(&applied.events);
    }

    #[rule]
    fn retry(&mut self, _tc: TestCase) {
        if let Some(event) = self.ws.retry_clone("org/web") {
            assert!(matches!(event, WorkspaceEvent::CloneRepos { .. }));
            self.cloned = false;
        }
    }
}

#[hegel::test(test_cases = 100)]
fn the_first_run_starts_once_in_the_project_being_set_up(tc: TestCase) {
    hegel::stateful::machine(FirstRunModel {
        ws: onboarding(),
        visible: String::new(),
        armed: None,
        left_setup: false,
        cloned: false,
        listed: false,
        started: 0,
        clock: 10,
    })
    .steps(30)
    .run(tc);
}

#[test]
fn pending_first_run_rejects_a_clone_from_another_project() {
    let mut ws = onboarding();
    let _ = ws.navigate(Route::Setup(crate::setup::SetupStep::Ready));
    let initial = ws.start_first_run(TASK.into(), ModelChoice::default(), 3);
    assert!(new_runs(&initial).is_empty());

    let foreign = HostUpdate::Setup(SetupUpdate::Clone(RepoClone {
        name: "org/web".into(),
        state: CloneState::Ready,
        id: Some(RepoId("org/old".into())),
    }));
    let applied = ws.apply(&foreign, 4);
    assert!(
        new_runs(&applied.events).is_empty(),
        "foreign clone started the task: {:?}",
        applied.events
    );
    assert_eq!(ws.fields.first_task.text(), TASK);

    let unrelated = HostUpdate::Setup(SetupUpdate::Clone(RepoClone {
        name: "org/unrelated".into(),
        state: CloneState::Failed("unrelated failure".into()),
        id: None,
    }));
    assert!(new_runs(&ws.apply(&unrelated, 5).events).is_empty());
    assert!(
        new_runs(&ws.apply(&HostUpdate::Catalog(Box::new(after())), 6).events)
            .is_empty()
    );
    let correct = clone(CloneState::Ready, true);
    assert_eq!(
        new_runs(&ws.apply(&correct, 7).events),
        [("p-fresh".into(), TASK.into())]
    );
    assert!(new_runs(&ws.apply(&correct, 8).events).is_empty());
}

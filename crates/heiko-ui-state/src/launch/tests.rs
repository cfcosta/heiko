//! The launch flow of two interfaces sharing one host, with replies that
//! come late and out of order (issue #102).

use std::collections::{BTreeMap, HashSet};

use hegel::{TestCase, generators as gs};
use heiko_agent::tool::RunId;
use heiko_crdt::dot::ReplicaId;
use heiko_ui_plugin::{ProjectId, RepoId};

use crate::{
    catalog::{Catalog, Project, Repo},
    models::ModelChoice,
    route::Route,
    update::HostUpdate,
    view::RunView,
    workspace::{WorkspaceEvent, headless::HeadlessWorkspace},
};

const PROJECTS: [&str; 2] = ["alpha", "beta"];

fn catalog() -> Catalog {
    Catalog {
        repos: PROJECTS
            .iter()
            .map(|p| Repo::new(format!("org/{p}"), format!("/tmp/{p}")).in_project(*p))
            .collect(),
        projects: PROJECTS
            .iter()
            .map(|p| Project::new(*p, *p, [RepoId(format!("org/{p}"))]))
            .collect(),
        ..Catalog::default()
    }
}

fn interface(byte: u8) -> HeadlessWorkspace {
    let mut ws = HeadlessWorkspace::new(ReplicaId::from_bytes([byte; 16]));
    ws.apply(&HostUpdate::Catalog(Box::new(catalog())), 1);
    ws
}

/// The run the host starts for `project`, echoing `request`.
fn started_run(id: &str, project: &str, request: Option<&str>) -> RunView {
    let mut run = RunView::new(RunId(id.into()), id, "coder", "model");
    run.project = ProjectId::from(project);
    run.repos = vec![RepoId(format!("org/{project}"))];
    run.fork_request = request.map(str::to_owned);
    run
}

fn launch(ws: &mut HeadlessWorkspace, prompt: &str, now: u64) -> String {
    let events = ws.launch_new_run(
        prompt.to_owned(),
        Vec::new(),
        ModelChoice::default(),
        None,
        now,
    );
    events
        .iter()
        .find_map(|event| match event {
            WorkspaceEvent::NewRun {
                request: Some(request),
                ..
            } => Some(request.clone()),
            _ => None,
        })
        .expect("a launch sends its request")
}

#[test]
fn an_unrelated_run_does_not_open_and_the_own_one_opens_late() {
    let mut ws = interface(1);
    ws.navigate(Route::NewRun);
    let request = launch(&mut ws, "prompt A", 10);
    assert!(ws.launches.get(&request).is_some());

    // Another client's run B in the same project arrives first.
    let b = started_run("run-b", "alpha", None);
    ws.apply(&HostUpdate::Run(Box::new(b)), 11);
    assert_eq!(ws.route(), &Route::NewRun, "B must not steal focus");

    // A's answer comes after B.
    let a = started_run("run-a", "alpha", Some(&request));
    ws.apply(&HostUpdate::Run(Box::new(a)), 12);
    assert_eq!(ws.route(), &Route::Run(RunId("run-a".into())));
    assert!(ws.launches.is_empty());
}

#[test]
fn a_late_answer_does_not_pull_the_person_back() {
    let mut ws = interface(1);
    ws.navigate(Route::NewRun);
    let request = launch(&mut ws, "prompt A", 10);
    ws.navigate(Route::History);
    let a = started_run("run-a", "alpha", Some(&request));
    ws.apply(&HostUpdate::Run(Box::new(a)), 11);
    assert_eq!(ws.route(), &Route::History);
    assert!(ws.launches.is_empty(), "the launch is answered anyway");

    // Switched projects: back on New run, but of beta.
    ws.navigate(Route::NewRun);
    let request = launch(&mut ws, "prompt C", 12);
    ws.select_project(&ProjectId::from("beta"));
    ws.navigate(Route::NewRun);
    let c = started_run("run-c", "alpha", Some(&request));
    ws.apply(&HostUpdate::Run(Box::new(c)), 13);
    assert_eq!(ws.route(), &Route::NewRun);
}

#[test]
fn two_launches_have_two_requests() {
    let mut one = interface(1);
    let mut two = interface(2);
    let a = launch(&mut one, "same", 10);
    let b = launch(&mut one, "same", 10);
    let c = launch(&mut two, "same", 10);
    assert_ne!(a, b, "a second launch is a new request");
    assert_ne!(a, c, "another interface's launch is its own");
    assert_ne!(b, c);
}

/// What one interface asked for and was answered, as the model sees it.
#[derive(Default)]
struct Asked {
    /// Request → project.
    pending: BTreeMap<String, String>,
}

struct LaunchModel {
    interfaces: [HeadlessWorkspace; 2],
    asked: [Asked; 2],
    /// Requests the host claimed (in flight or started).
    claimed: HashSet<String>,
    /// Sent requests the host has not answered, in send order.
    inflight: Vec<(usize, String, String)>,
    /// Every request any interface issued.
    issued: HashSet<String>,
    runs: usize,
    clock: u64,
}

impl LaunchModel {
    fn new() -> Self {
        Self {
            interfaces: [interface(1), interface(2)],
            asked: [Asked::default(), Asked::default()],
            claimed: HashSet::new(),
            inflight: Vec::new(),
            issued: HashSet::new(),
            runs: 0,
            clock: 10,
        }
    }

    fn tick(&mut self) -> u64 {
        self.clock += 1;
        self.clock
    }

    /// Delivers `run` to both interfaces, checking that each opens it
    /// only when it is its own launch and it is still on that project's
    /// New run screen.
    fn deliver(&mut self, run: &RunView) {
        let now = self.tick();
        for (n, ws) in self.interfaces.iter_mut().enumerate() {
            let before = ws.route().clone();
            let active = ws.active_project_id().unwrap_or_default();
            let own = run
                .fork_request
                .as_ref()
                .and_then(|req| self.asked[n].pending.remove(req));
            ws.apply(&HostUpdate::Run(Box::new(run.clone())), now);
            let opens = own.as_deref().is_some_and(|project| {
                before == Route::NewRun && active.as_str() == project
            });
            if opens {
                assert_eq!(ws.route(), &Route::Run(run.id.clone()));
            } else {
                assert_eq!(ws.route(), &before, "{n} moved for {:?}", run.id);
            }
        }
    }
}

#[hegel::state_machine]
impl LaunchModel {
    #[rule]
    fn submit(&mut self, tc: TestCase) {
        let n = tc.draw(gs::integers::<usize>().min_value(0).max_value(1));
        let now = self.tick();
        let ws = &mut self.interfaces[n];
        if ws.route() != &Route::NewRun {
            ws.navigate(Route::NewRun);
        }
        let project = ws.active_project_id().unwrap_or_default();
        let request = launch(ws, "do the work", now);
        assert!(self.issued.insert(request.clone()), "request reused");
        let launch = ws.launches.get(&request).expect("kept until answered");
        assert_eq!(launch.project, project);
        assert_eq!(launch.prompt, "do the work");
        self.asked[n]
            .pending
            .insert(request.clone(), project.0.to_string());
        if self.claimed.insert(request.clone()) {
            self.inflight.push((n, request, project.0.to_string()));
        }
    }

    #[rule]
    fn resend_pending(&mut self, tc: TestCase) {
        // The same launch sent again (a reconnect) starts nothing new.
        let n = tc.draw(gs::integers::<usize>().min_value(0).max_value(1));
        let Some(launch) = self.interfaces[n].launches.all().first().cloned()
        else {
            return;
        };
        let WorkspaceEvent::NewRun {
            request: Some(request),
            ..
        } = launch.event()
        else {
            panic!("a launch's event is a NewRun with its request");
        };
        assert_eq!(request, launch.request);
        assert!(!self.claimed.insert(request), "a repeat is claimed already");
    }

    #[rule]
    fn host_starts_one(&mut self, tc: TestCase) {
        if self.inflight.is_empty() {
            return;
        }
        let at = tc.draw(
            gs::integers::<usize>()
                .min_value(0)
                .max_value(self.inflight.len() - 1),
        );
        let (_, request, project) = self.inflight.remove(at);
        self.runs += 1;
        let run = started_run(
            &format!("run-{}", self.runs),
            &project,
            Some(&request),
        );
        self.deliver(&run);
    }

    #[rule]
    fn another_client_starts_one(&mut self, tc: TestCase) {
        let project = tc.draw(gs::sampled_from(PROJECTS.to_vec()));
        self.runs += 1;
        let run = started_run(&format!("run-{}", self.runs), project, None);
        self.deliver(&run);
    }

    #[rule]
    fn wander(&mut self, tc: TestCase) {
        let n = tc.draw(gs::integers::<usize>().min_value(0).max_value(1));
        let to = tc.draw(gs::integers::<u8>().min_value(0).max_value(3));
        let ws = &mut self.interfaces[n];
        match to {
            0 => drop(ws.navigate(Route::NewRun)),
            1 => drop(ws.navigate(Route::History)),
            2 => drop(ws.navigate(Route::inbox())),
            _ => {
                let project = tc.draw(gs::sampled_from(PROJECTS.to_vec()));
                drop(ws.select_project(&ProjectId::from(project)));
            }
        }
    }

    #[invariant]
    fn launches_match_what_is_unanswered(&self, _tc: TestCase) {
        for (ws, asked) in self.interfaces.iter().zip(&self.asked) {
            let kept: Vec<&str> =
                ws.launches.all().iter().map(|l| l.request.as_str()).collect();
            let pending: Vec<&str> =
                asked.pending.keys().map(String::as_str).collect();
            let mut kept_sorted = kept.clone();
            kept_sorted.sort_unstable();
            assert_eq!(kept_sorted, pending);
        }
    }
}

#[hegel::test(test_cases = 100)]
fn launches_open_only_their_own_run(tc: TestCase) {
    hegel::stateful::machine(LaunchModel::new()).steps(40).run(tc);
}

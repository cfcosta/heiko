//! The launch flow of two interfaces sharing one host, with replies that
//! come late and out of order (issue #102).

use std::collections::{BTreeMap, HashSet};

use hegel::{TestCase, generators as gs};
use heiko_agent::tool::RunId;
use heiko_crdt::dot::ReplicaId;
use heiko_ui_plugin::{ProjectId, RepoId};

use super::{Launch, LaunchState};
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
            .map(|p| {
                Repo::new(format!("org/{p}"), format!("/tmp/{p}"))
                    .in_project(*p)
            })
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

#[test]
fn a_rejected_launch_keeps_its_prompt_and_retries_as_itself() {
    let mut ws = interface(1);
    ws.navigate(Route::NewRun);
    let request = launch(&mut ws, "prompt A", 10);
    assert_eq!(ws.fields.composer.text(), "", "the launch holds the prompt");
    ws.apply(
        &HostUpdate::LaunchFailed {
            request: request.clone(),
            error: "Could not start the run".into(),
        },
        11,
    );
    let failed = ws.launches.get(&request).expect("kept");
    assert_eq!(failed.prompt, "prompt A");
    assert!(matches!(failed.state, LaunchState::Failed(_)));
    let events = ws.retry_launch(&request);
    assert!(matches!(
        events.as_slice(),
        [WorkspaceEvent::NewRun { request: Some(r), prompt, .. }]
            if *r == request && prompt == "prompt A"
    ));
    // Success consumes it once.
    let a = started_run("run-a", "alpha", Some(&request));
    ws.apply(&HostUpdate::Run(Box::new(a.clone())), 12);
    assert!(ws.launches.is_empty());
    ws.navigate(Route::NewRun);
    ws.apply(&HostUpdate::Run(Box::new(a)), 13);
    assert_eq!(ws.route(), &Route::NewRun, "answered once");
}

#[test]
fn editing_a_rejected_launch_keeps_a_newer_draft() {
    let mut ws = interface(1);
    ws.navigate(Route::NewRun);
    let request = launch(&mut ws, "prompt A", 10);
    ws.apply(
        &HostUpdate::LaunchFailed {
            request: request.clone(),
            error: "no".into(),
        },
        11,
    );
    drop(ws.edit_composer(12, |field| field.set_text("prompt B")));
    let (launch, event) = ws.edit_launch(&request, 13).expect("edits");
    assert_eq!(launch.prompt, "prompt A");
    assert!(event.is_some(), "the merged draft syncs");
    assert_eq!(ws.fields.composer.text(), "prompt B\n\nprompt A");
    assert!(ws.edit_launch(&request, 14).is_none());
}

#[test]
fn an_issue_picked_in_one_project_stays_there() {
    let mut ws = interface(1);
    ws.navigate(Route::NewRun);
    ws.select_new_run_issue(Some("is-14cd".into()));
    ws.select_project(&ProjectId::from("beta"));
    ws.navigate(Route::NewRun);
    assert_eq!(ws.new_run_issue(), None);
    let events =
        ws.launch_new_run("go".into(), Vec::new(), ModelChoice::default(), 20);
    assert!(
        events.iter().any(|e| matches!(
            e,
            WorkspaceEvent::NewRun { project, issue: None, .. }
                if project.as_str() == "beta"
        )),
        "{events:?}"
    );
    ws.select_project(&ProjectId::from("alpha"));
    ws.navigate(Route::NewRun);
    assert_eq!(ws.new_run_issue(), Some("is-14cd"), "alpha keeps its own");
}

/// What one interface asked for and was answered, as the model sees it.
#[derive(Default)]
struct Asked {
    /// Request → project, until answered.
    pending: BTreeMap<String, String>,
    opens: Option<String>,
    /// The requests the host could not start, not sent again since.
    failed: HashSet<String>,
    /// Project → the issue its New run starts on (issue #103).
    issues: BTreeMap<String, String>,
    /// Request → the issue it was launched on.
    launched_on: BTreeMap<String, Option<String>>,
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
                before == Route::NewRun
                    && active.as_str() == project
                    && run.fork_request == self.asked[n].opens
            });
            if opens {
                self.asked[n].opens = None;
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
        let issue = self.asked[n].issues.remove(project.as_str());
        assert_eq!(launch.issue, issue, "only this project's pick goes");
        assert_eq!(ws.new_run_issue(), None, "the launch took the pick");
        self.asked[n].opens = Some(request.clone());
        self.asked[n].launched_on.insert(request.clone(), issue);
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
        let Some(launch) = self.interfaces[n]
            .launches
            .all()
            .iter()
            .find(|l| l.state == LaunchState::Pending)
            .cloned()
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
    fn host_fails_one(&mut self, tc: TestCase) {
        if self.inflight.is_empty() {
            return;
        }
        let at = tc.draw(
            gs::integers::<usize>()
                .min_value(0)
                .max_value(self.inflight.len() - 1),
        );
        let (owner, request, _) = self.inflight.remove(at);
        self.claimed.remove(&request);
        let now = self.tick();
        let update = HostUpdate::LaunchFailed {
            request: request.clone(),
            error: "Could not start the run".into(),
        };
        for (n, ws) in self.interfaces.iter_mut().enumerate() {
            let before = ws.route().clone();
            let others: Vec<Launch> = ws
                .launches
                .all()
                .iter()
                .filter(|l| l.request != request)
                .cloned()
                .collect();
            ws.apply(&update, now);
            assert_eq!(ws.route(), &before, "a failure moves no one");
            let after: Vec<Launch> = ws
                .launches
                .all()
                .iter()
                .filter(|l| l.request != request)
                .cloned()
                .collect();
            assert_eq!(others, after, "other launches stay as they were");
            if n == owner {
                let failed = ws.launches.get(&request).expect("kept to retry");
                assert_eq!(
                    failed.state,
                    LaunchState::Failed("Could not start the run".into())
                );
                assert_eq!(failed.prompt, "do the work", "the prompt is kept");
                self.asked[n].failed.insert(request.clone());
            }
        }
    }

    #[rule]
    fn retry_failed(&mut self, tc: TestCase) {
        let n = tc.draw(gs::integers::<usize>().min_value(0).max_value(1));
        let Some(request) = self.asked[n].failed.iter().next().cloned() else {
            return;
        };
        let ws = &mut self.interfaces[n];
        let project = &self.asked[n].pending[&request];
        if ws.route() == &Route::NewRun
            && ws.active_project_id().unwrap_or_default().as_str() == project
            && ws.fields.composer.text().is_empty()
            && !self.asked[n].issues.contains_key(project)
        {
            self.asked[n].opens = Some(request.clone());
        }
        let events = ws.retry_launch(&request);
        let [
            WorkspaceEvent::NewRun {
                request: Some(sent),
                prompt,
                ..
            },
        ] = events.as_slice()
        else {
            panic!("a retry sends its NewRun once: {events:?}");
        };
        assert_eq!(sent, &request, "a retry is the same launch");
        assert_eq!(prompt, "do the work");
        assert!(self.interfaces[n].retry_launch(&request).is_empty());
        self.asked[n].failed.remove(&request);
        let project = self.asked[n].pending[&request].clone();
        assert!(self.claimed.insert(request.clone()));
        self.inflight.push((n, request, project));
    }

    #[rule]
    fn edit_failed_over_a_newer_draft(&mut self, tc: TestCase) {
        let n = tc.draw(gs::integers::<usize>().min_value(0).max_value(1));
        let Some(request) = self.asked[n].failed.iter().next().cloned() else {
            return;
        };
        self.asked[n].opens = None;
        let newer = tc.draw(gs::sampled_from(vec!["", "newer idea"]));
        let project = self.asked[n].pending[&request].clone();
        let now = self.tick();
        let ws = &mut self.interfaces[n];
        drop(ws.select_project(&ProjectId::from(project.as_str())));
        drop(ws.navigate(Route::NewRun));
        drop(ws.edit_composer(now, |field| field.set_text(newer)));
        let (launch, _) = ws.edit_launch(&request, now + 1).expect("edits");
        assert_eq!(launch.request, request);
        let on = self.asked[n].launched_on.remove(&request).flatten();
        let picked = self.asked[n].issues.get(&project).cloned().or(on);
        if let Some(issue) = &picked {
            self.asked[n].issues.insert(project.clone(), issue.clone());
        }
        assert_eq!(ws.new_run_issue(), picked.as_deref(), "a newer pick wins");
        let want = if newer.is_empty() {
            "do the work".to_owned()
        } else {
            format!("{newer}\n\ndo the work")
        };
        assert_eq!(ws.fields.composer.text(), want, "newer text is kept");
        assert!(ws.launches.get(&request).is_none(), "taken back once");
        self.asked[n].failed.remove(&request);
        self.asked[n].pending.remove(&request);
    }

    #[rule]
    fn pick_issue(&mut self, tc: TestCase) {
        let n = tc.draw(gs::integers::<usize>().min_value(0).max_value(1));
        let issue =
            tc.draw(gs::sampled_from(vec![None, Some("is-1"), Some("is-2")]));
        let ws = &mut self.interfaces[n];
        let project = ws.active_project_id().unwrap_or_default();
        if self.asked[n]
            .issues
            .get(project.as_str())
            .map(String::as_str)
            != issue
        {
            self.asked[n].opens = None;
        }
        ws.select_new_run_issue(issue.map(str::to_owned));
        match issue {
            Some(issue) => {
                self.asked[n]
                    .issues
                    .insert(project.0.to_string(), issue.to_owned());
            }
            None => {
                self.asked[n].issues.remove(project.as_str());
            }
        }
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
        let before = ws.composer_draft_key();
        match to {
            0 => drop(ws.navigate(Route::NewRun)),
            1 => drop(ws.navigate(Route::History)),
            2 => drop(ws.navigate(Route::inbox())),
            _ => {
                let project = tc.draw(gs::sampled_from(PROJECTS.to_vec()));
                drop(ws.select_project(&ProjectId::from(project)));
            }
        }
        if before != ws.composer_draft_key() {
            self.asked[n].opens = None;
        }
    }

    #[rule]
    fn edit_new_draft(&mut self, tc: TestCase) {
        let n = tc.draw(gs::integers::<usize>().min_value(0).max_value(1));
        let now = self.tick();
        let ws = &mut self.interfaces[n];
        if ws.route() == &Route::NewRun {
            let text = format!("new idea {now}");
            drop(ws.edit_composer(now, |field| field.set_text(text)));
            self.asked[n].opens = None;
        }
    }

    #[invariant]
    fn launches_match_what_is_unanswered(&self, _tc: TestCase) {
        for (ws, asked) in self.interfaces.iter().zip(&self.asked) {
            let kept: Vec<&str> = ws
                .launches
                .all()
                .iter()
                .map(|l| l.request.as_str())
                .collect();
            let pending: Vec<&str> =
                asked.pending.keys().map(String::as_str).collect();
            let mut kept_sorted = kept.clone();
            kept_sorted.sort_unstable();
            assert_eq!(kept_sorted, pending);
            let project = ws.active_project_id().unwrap_or_default();
            assert_eq!(
                ws.new_run_issue(),
                asked.issues.get(project.as_str()).map(String::as_str),
                "the shown pick is the active project's own"
            );
            for launch in ws.launches.all() {
                assert_eq!(
                    asked.failed.contains(&launch.request),
                    matches!(launch.state, LaunchState::Failed(_)),
                );
            }
        }
    }
}

#[hegel::test(test_cases = 100)]
fn launches_open_only_their_own_run(tc: TestCase) {
    hegel::stateful::machine(LaunchModel::new())
        .steps(40)
        .run(tc);
}

#[test]
fn issue_launch_waits_retries_and_matches_the_originating_issue_and_project() {
    let mut ws = interface(1);
    let issue = Route::issue("is-14cd");
    ws.navigate(issue.clone());
    let start = |ws: &mut HeadlessWorkspace, now| {
        ws.launch_issue(
            "is-14cd".into(),
            "Work on this".into(),
            ModelChoice::default(),
            now,
        )
    };

    let events = start(&mut ws, 10);
    let [
        WorkspaceEvent::NewRun {
            project,
            issue: Some(id),
            request: Some(request),
            ..
        },
    ] = events.as_slice()
    else {
        panic!("expected one correlated launch: {events:?}")
    };
    assert_eq!(project.as_str(), "alpha");
    assert_eq!(id, "is-14cd");
    assert!(start(&mut ws, 11).is_empty());
    ws.apply(
        &HostUpdate::Run(Box::new(started_run("other", "alpha", None))),
        12,
    );
    assert_eq!(ws.route(), &issue);
    assert!(start(&mut ws, 13).is_empty());

    ws.apply(
        &HostUpdate::LaunchFailed {
            request: request.clone(),
            error: "offline".into(),
        },
        14,
    );
    assert!(matches!(
        ws.issue_launch(id).unwrap().state,
        LaunchState::Failed(_)
    ));
    assert_eq!(start(&mut ws, 15), events);
    assert!(start(&mut ws, 16).is_empty());

    ws.select_project(&ProjectId::from("beta"));
    ws.navigate(issue.clone());
    assert!(ws.issue_launch(id).is_none());
    let launched =
        HostUpdate::Run(Box::new(started_run("ours", "alpha", Some(request))));
    ws.apply(&launched, 17);
    assert_eq!(
        ws.route(),
        &issue,
        "late acknowledgment must not open in another project"
    );

    ws.select_project(&ProjectId::from("alpha"));
    ws.navigate(issue);
    let later = start(&mut ws, 18);
    let [
        WorkspaceEvent::NewRun {
            request: Some(later_request),
            ..
        },
    ] = later.as_slice()
    else {
        panic!("expected a new launch: {later:?}")
    };
    assert_ne!(later_request, request);
    ws.apply(
        &HostUpdate::Run(Box::new(started_run(
            "later",
            "alpha",
            Some(later_request),
        ))),
        19,
    );
    assert_eq!(ws.route(), &Route::Run(RunId("later".into())));
}

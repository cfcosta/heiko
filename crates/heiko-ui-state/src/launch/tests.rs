//! The launch flow of two interfaces sharing one host, with replies that
//! come late and out of order (issue #102).

use std::collections::{BTreeMap, HashSet};

use hegel::{TestCase, generators as gs};
use heiko_agent::tool::RunId;
use heiko_crdt::dot::ReplicaId;
use heiko_ui_plugin::{OwnerId, RepoId};

use super::{Launch, LaunchState};
use crate::{
    RequestId,
    catalog::{Catalog, OwnerCatalog, Repo},
    models::ModelChoice,
    route::Route,
    update::HostUpdate,
    view::RunView,
    workspace::{HostCommand, WorkspaceEvent, headless::HeadlessWorkspace},
};

fn owners() -> [OwnerId; 2] {
    [
        OwnerId::Personal,
        "agent-0199b283-f06a-722b-8c75-476700ee0004"
            .parse()
            .unwrap(),
    ]
}

fn catalog() -> Catalog {
    Catalog {
        repos: owners()
            .iter()
            .map(|p| Repo::new(format!("org/{p}"), format!("/tmp/{p}")))
            .collect(),
        owners: Some(OwnerCatalog::new(owners().map(|p| (p, p.to_string())))),
        ..Catalog::default()
    }
}

fn interface(byte: u8) -> HeadlessWorkspace {
    let mut ws = HeadlessWorkspace::new(ReplicaId::from_bytes([byte; 16]));
    ws.apply(&HostUpdate::Catalog(Box::new(catalog())), 1);
    ws.select_owner(OwnerId::Personal);
    ws
}

/// The run the host starts for `project`, echoing `request`.
fn started_run(
    id: &str,
    project: OwnerId,
    request: Option<&RequestId>,
) -> HostUpdate {
    let mut run = RunView::new(RunId(id.into()), id, "coder", "model");
    run.project = project;
    run.checkout = Some(RepoId(format!("org/{project}")));
    match request {
        Some(request) => HostUpdate::started(run, *request),
        None => HostUpdate::Run(Box::new(run)),
    }
}

fn launch(ws: &mut HeadlessWorkspace, prompt: &str, now: u64) -> RequestId {
    let events = ws.launch_new_run(
        prompt.to_owned(),
        Vec::new(),
        ModelChoice::default(),
        now,
    );
    events
        .iter()
        .find_map(|event| match event {
            WorkspaceEvent::Command(HostCommand::NewRun {
                request, ..
            }) => Some(*request),
            _ => None,
        })
        .expect("a launch sends its request")
}

/// What one interface asked for and was answered, as the model sees it.
#[derive(Default)]
struct Asked {
    /// Request → project, until answered.
    pending: BTreeMap<RequestId, OwnerId>,
    opens: Option<RequestId>,
    /// The requests the host could not start, not sent again since.
    failed: HashSet<RequestId>,
    /// Project → the issue its New run starts on (issue #103).
    issues: BTreeMap<OwnerId, String>,
    /// Request → the issue it was launched on.
    launched_on: BTreeMap<RequestId, Option<String>>,
}

struct LaunchModel {
    interfaces: [HeadlessWorkspace; 2],
    asked: [Asked; 2],
    /// Requests the host claimed (in flight or started).
    claimed: HashSet<RequestId>,
    /// Sent requests the host has not answered, in send order.
    inflight: Vec<(usize, RequestId, OwnerId)>,
    /// Every request any interface issued.
    issued: HashSet<RequestId>,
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
    fn deliver(&mut self, update: &HostUpdate) {
        let (run, request) = match update {
            HostUpdate::Launched { view, request } => (view, Some(request)),
            HostUpdate::Run(view) => (view, None),
            _ => panic!("expected a run update"),
        };
        let now = self.tick();
        for (n, ws) in self.interfaces.iter_mut().enumerate() {
            let before = ws.route().clone();
            let active = ws.project;
            let own = request.and_then(|req| self.asked[n].pending.remove(req));
            ws.apply(update, now);
            let opens = own.is_some_and(|project| {
                before == Route::NewRun
                    && active == project
                    && request == self.asked[n].opens.as_ref()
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
        let project = ws.project;
        let request = launch(ws, "do the work", now);
        assert!(self.issued.insert(request), "request reused");
        let launch = ws.launches.get(request).expect("kept until answered");
        assert_eq!(launch.ask.project, project);
        assert_eq!(launch.ask.prompt, "do the work");
        let issue = self.asked[n].issues.remove(&project);
        assert_eq!(
            launch.ask.issue(),
            issue.as_deref(),
            "only this project's pick goes"
        );
        assert_eq!(ws.new_run_issue(), None, "the launch took the pick");
        self.asked[n].opens = Some(request);
        self.asked[n].launched_on.insert(request, issue);
        self.asked[n].pending.insert(request, project);
        if self.claimed.insert(request) {
            self.inflight.push((n, request, project));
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
        let WorkspaceEvent::Command(HostCommand::NewRun { request, .. }) =
            launch.event()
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
        let run =
            started_run(&format!("run-{}", self.runs), project, Some(&request));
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
            request,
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
                let failed = ws.launches.get(request).expect("kept to retry");
                assert_eq!(
                    failed.state,
                    LaunchState::Failed("Could not start the run".into())
                );
                assert_eq!(
                    failed.ask.prompt, "do the work",
                    "the prompt is kept"
                );
                self.asked[n].failed.insert(request);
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
            && ws.project == *project
            && ws.fields.composer.text().is_empty()
            && !self.asked[n].issues.contains_key(project)
        {
            self.asked[n].opens = Some(request);
        }
        let events = ws.retry_launch(request);
        let [
            WorkspaceEvent::Command(HostCommand::NewRun {
                request: sent,
                prompt,
                ..
            }),
        ] = events.as_slice()
        else {
            panic!("a retry sends its NewRun once: {events:?}");
        };
        assert_eq!(sent, &request, "a retry is the same launch");
        assert_eq!(prompt, "do the work");
        assert!(self.interfaces[n].retry_launch(request).is_empty());
        self.asked[n].failed.remove(&request);
        let project = self.asked[n].pending[&request];
        assert!(self.claimed.insert(request));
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
        let project = self.asked[n].pending[&request];
        let now = self.tick();
        let ws = &mut self.interfaces[n];
        drop(ws.select_owner(project));
        drop(ws.navigate(Route::NewRun));
        drop(ws.edit_composer(now, |field| field.set_text(newer)));
        let (launch, _) = ws.edit_launch(request, now + 1).expect("edits");
        assert_eq!(launch.request, request);
        let on = self.asked[n].launched_on.remove(&request).flatten();
        let picked = self.asked[n].issues.get(&project).cloned().or(on);
        if let Some(issue) = &picked {
            self.asked[n].issues.insert(project, issue.clone());
        }
        assert_eq!(ws.new_run_issue(), picked.as_deref(), "a newer pick wins");
        let want = if newer.is_empty() {
            "do the work".to_owned()
        } else {
            format!("{newer}\n\ndo the work")
        };
        assert_eq!(ws.fields.composer.text(), want, "newer text is kept");
        assert!(ws.launches.get(request).is_none(), "taken back once");
        self.asked[n].failed.remove(&request);
        self.asked[n].pending.remove(&request);
    }

    #[rule]
    fn pick_issue(&mut self, tc: TestCase) {
        let n = tc.draw(gs::integers::<usize>().min_value(0).max_value(1));
        let issue =
            tc.draw(gs::sampled_from(vec![None, Some("is-1"), Some("is-2")]));
        let ws = &mut self.interfaces[n];
        let project = ws.project;
        if self.asked[n].issues.get(&project).map(String::as_str) != issue {
            self.asked[n].opens = None;
        }
        ws.select_new_run_issue(issue.map(str::to_owned));
        match issue {
            Some(issue) => {
                self.asked[n].issues.insert(project, issue.to_owned());
            }
            None => {
                self.asked[n].issues.remove(&project);
            }
        }
    }

    #[rule]
    fn another_client_starts_one(&mut self, tc: TestCase) {
        let project = owners()[usize::from(tc.draw(gs::booleans()))];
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
                let project = owners()[usize::from(tc.draw(gs::booleans()))];
                drop(ws.select_owner(project));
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
            let mut kept: Vec<_> =
                ws.launches.all().iter().map(|l| l.request).collect();
            let pending: Vec<_> = asked.pending.keys().copied().collect();
            kept.sort_unstable();
            assert_eq!(kept, pending);
            let project = ws.project;
            assert_eq!(
                ws.new_run_issue(),
                asked.issues.get(&project).map(String::as_str),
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
    let start = |ws: &mut HeadlessWorkspace| {
        ws.launch_issue(
            "is-14cd".into(),
            "Work on this".into(),
            ModelChoice::default(),
        )
    };

    let events = start(&mut ws);
    let [
        WorkspaceEvent::Command(HostCommand::NewRun {
            project,
            issue: Some(id),
            request,
            ..
        }),
    ] = events.as_slice()
    else {
        panic!("expected one correlated launch: {events:?}")
    };
    assert_eq!(*project, OwnerId::Personal);
    assert_eq!(id, "is-14cd");
    assert!(start(&mut ws).is_empty());
    ws.apply(&started_run("other", OwnerId::Personal, None), 12);
    assert_eq!(ws.route(), &issue);
    assert!(start(&mut ws).is_empty());

    ws.apply(
        &HostUpdate::LaunchFailed {
            request: *request,
            error: "offline".into(),
        },
        14,
    );
    assert!(matches!(
        ws.issue_launch(id).unwrap().state,
        LaunchState::Failed(_)
    ));
    assert_eq!(start(&mut ws), events);
    assert!(start(&mut ws).is_empty());

    ws.select_owner(owners()[1]);
    ws.navigate(issue.clone());
    assert!(ws.issue_launch(id).is_none());
    let launched = started_run("ours", OwnerId::Personal, Some(request));
    ws.apply(&launched, 17);
    assert_eq!(
        ws.route(),
        &issue,
        "late acknowledgment must not open in another project"
    );

    ws.select_owner(OwnerId::Personal);
    ws.navigate(issue);
    let later = start(&mut ws);
    let [
        WorkspaceEvent::Command(HostCommand::NewRun {
            request: later_request,
            ..
        }),
    ] = later.as_slice()
    else {
        panic!("expected a new launch: {later:?}")
    };
    assert_ne!(later_request, request);
    ws.apply(
        &started_run("later", OwnerId::Personal, Some(later_request)),
        19,
    );
    assert_eq!(ws.route(), &Route::Run(RunId("later".into())));
}

#[test]
fn checkout_is_part_of_a_launch_and_never_chosen_from_the_current_catalog() {
    let mut ws = interface(1);
    ws.navigate(Route::NewRun);
    let a = RepoId("org/alpha".into());
    let b = RepoId("org/beta".into());
    let first = launch(&mut ws, "chat", 2);
    assert_eq!(ws.launches.get(first).unwrap().ask.checkout, None);

    ws.select_new_run_checkout(Some(b.clone()));
    let request = launch(&mut ws, "make a change", 3);
    assert_eq!(ws.new_run_checkout(), None);
    let failure = HostUpdate::LaunchFailed {
        request,
        error: "offline".into(),
    };
    ws.apply(&failure, 4);
    ws.select_new_run_checkout(Some(a.clone()));
    let sent = ws.retry_launch(request);
    assert!(
        matches!(sent.as_slice(), [WorkspaceEvent::Command(HostCommand::NewRun { checkout: Some(id), .. })] if *id == b)
    );
    ws.apply(&failure, 5);
    ws.edit_launch(request, 6).unwrap();
    assert_eq!(ws.new_run_checkout(), Some(&a));

    let request = launch(&mut ws, "again", 7);
    ws.apply(
        &HostUpdate::LaunchFailed {
            request,
            error: "stale checkout".into(),
        },
        8,
    );
    ws.edit_launch(request, 9).unwrap();
    assert_eq!(ws.new_run_checkout(), Some(&a));
}

#[test]
fn delayed_launch_receipt_keeps_newer_transcript_and_current_screen() {
    let mut ws = interface(1);
    ws.navigate(Route::NewRun);
    let request = launch(&mut ws, "start here", 10);
    let reply = started_run("one", OwnerId::Personal, Some(&request));
    ws.apply(&reply, 11);
    let run = &mut ws.synced.runs[0];
    run.push_user("second message after acceptance");
    let items = run.items.clone();
    ws.navigate(Route::NewRun);
    ws.apply(&reply, 12);
    assert_eq!(ws.route(), &Route::NewRun);
    assert_eq!(ws.synced.runs.len(), 1);
    assert_eq!(
        ws.synced.runs[0].items, items,
        "a repeated launch receipt must preserve later input"
    );
}

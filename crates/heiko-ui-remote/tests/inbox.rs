//! The inbox (ADR 0075): what waits on the person in a project, and
//! what they answered. A computer's window and a phone's, over two
//! projects with any runs, plugin items, proposed moves, unpushed
//! changes and ready issues, under any sequence of answers and of
//! moves about the screen. The laws:
//!
//! - a run is in Waiting at most once, as the first thing it waits for;
//! - a run at work that needs nothing is never there;
//! - Waiting is exactly what the model says waits;
//! - an answer takes its item out of Waiting and adds exactly one entry
//!   to Done, whichever device gave it;
//! - the sidebar's count is Waiting's length;
//! - no project has another's items;
//! - a phone shows the same Waiting and Done, and so does a window
//!   opened anew from what the computer keeps;
//! - Esc after Enter returns to the same row;
//! - the selection is a row that is there, or none.

use std::{
    cell::RefCell,
    collections::BTreeSet,
    rc::Rc,
    sync::{Mutex, Once},
};

use gpui::{Entity, TestAppContext, VisualTestContext, px, size};
use hegel::{TestCase, generators as gs};
use heiko_agent::{event::StopReason, tool::RunId};
use heiko_ui_kit::{assets::Icon, probe};
use heiko_ui_plugin::{
    Manifest,
    ProjectId,
    UiPlugin,
    ViewCx,
    points::{
        self,
        InboxAction,
        InboxItem,
        InboxMark,
        IssueBook,
        IssueColumn,
        IssueHead,
        MoveAnswer,
        ProposedMove,
    },
    tree::Node,
};
use heiko_ui_remote::{
    Workspace,
    attention::Forecast,
    catalog::{Catalog, Repo},
    inbox::{DONE_KEPT, Rank},
    plugins,
    route::Route,
    update::HostUpdate,
    view::{Origin, RunStatus, RunView},
    workspace::WorkspaceEvent,
};
use serde_json::json;

const ALPHA: &str = "alpha";
const BETA: &str = "beta";
const PROJECTS: [&str; 2] = [ALPHA, BETA];
const TRACKER: &str = "tracker";

/// What [`Tracker`] keeps: each project's inbox items, and each
/// project's book.
#[derive(Debug, Clone, Default)]
struct Kept {
    /// (project, item id, the run it holds).
    items: Vec<(String, String, Option<String>)>,
    /// (project, move id, issue, the run that proposed it).
    moves: Vec<(String, String, String, Option<String>)>,
    /// (project, issue id), each in the first column.
    ready: Vec<(String, String)>,
    /// Run ids that are currently asking the person a question.
    asking: Vec<String>,
}

static KEPT: Mutex<Kept> = Mutex::new(Kept {
    items: Vec::new(),
    moves: Vec::new(),
    ready: Vec::new(),
    asking: Vec::new(),
});

fn kept() -> Kept {
    KEPT.lock().unwrap().clone()
}

fn answer_of(label: &str, action: &str, id: &str) -> MoveAnswer {
    MoveAnswer {
        label: label.into(),
        action: action.into(),
        args: json!({ "id": id }),
    }
}

/// The book the tracker keeps of `project`: its ready issues, one more
/// that every move is of, in the last column but one, and its moves.
fn book_of(project: &str) -> IssueBook {
    let kept = kept();
    let column = |id: &str| IssueColumn {
        id: id.into(),
        title: id.into(),
    };
    let head = |id: &str, column: &str| IssueHead {
        id: id.into(),
        title: format!("Issue {id}"),
        column: column.into(),
        priority: "P2".into(),
        ..IssueHead::default()
    };
    let mut issues: Vec<IssueHead> = kept
        .ready
        .iter()
        .filter(|(of, _)| of == project)
        .map(|(_, id)| head(id, "ready"))
        .collect();
    let moves: Vec<ProposedMove> = kept
        .moves
        .iter()
        .filter(|(of, ..)| of == project)
        .map(|(_, id, issue, run)| ProposedMove {
            id: id.clone(),
            issue: issue.clone(),
            run: run.as_deref().map(run_id),
            to: "done".into(),
            title: format!("Landed {id}"),
            line: "Move it to Done?".into(),
            confirm: answer_of("Move to Done", "move", id),
            refuse: answer_of("Leave it", "move", id),
        })
        .collect();
    for proposed in &moves {
        if !issues.iter().any(|issue| issue.id == proposed.issue) {
            issues.push(head(&proposed.issue, "in_review"));
        }
    }
    IssueBook {
        columns: vec![column("ready"), column("in_review"), column("done")],
        issues,
        moves,
        ..IssueBook::default()
    }
}

/// A plugin that keeps both projects' issues and puts items in their
/// inboxes, and takes an item or a move away when its answer is given.
struct Tracker;

impl UiPlugin for Tracker {
    type State = ();
    type Data = ();
    type ProjectData = ();
    type Settings = ();

    fn name(&self) -> &'static str {
        TRACKER
    }

    fn declaration(&self) -> heiko_ui_plugin::Declaration {
        heiko_ui_plugin::Declaration::new()
    }

    fn manifest(&self) -> Manifest<Self> {
        Manifest::new()
            .contribute(points::ASKS, |at: &points::AtRun, _| {
                kept()
                    .asking
                    .iter()
                    .any(|id| id == at.run.id.0.as_ref())
                    .then(|| "Which branch should I use?".to_owned())
            })
            .contribute(points::ISSUES, |at: &points::AtProject, _| {
                Some(book_of(at.project.as_str()))
            })
            .contribute_many(points::INBOX, |at: &points::AtProject, _| {
                kept()
                    .items
                    .into_iter()
                    .filter(|(project, ..)| *project == at.project.0)
                    .map(|(_, id, run)| InboxItem {
                        id: id.clone(),
                        mark: InboxMark::Icon(Icon::Shield),
                        title: "Tracker".into(),
                        line: format!("{id} waits"),
                        at: None,
                        run: run.as_deref().map(run_id),
                        issue: None,
                        detail: Node::text(format!("What {id} is about")),
                        prompt: format!("{id} is held"),
                        actions: vec![
                            InboxAction {
                                label: "Send it back".into(),
                                action: "answer".into(),
                                args: json!({ "id": id }),
                                primary: true,
                                said: format!("You sent {id} back"),
                            },
                            InboxAction {
                                label: "Let it through".into(),
                                action: "answer".into(),
                                args: json!({ "id": id }),
                                primary: false,
                                said: String::new(),
                            },
                        ],
                        open: None,
                    })
                    .collect()
            })
    }

    fn on_action(
        &self,
        action: &str,
        args: &serde_json::Value,
        _: &mut ViewCx<'_, Self>,
    ) {
        let id = args["id"].as_str().unwrap_or_default();
        let mut kept = KEPT.lock().unwrap();
        match action {
            "answer" => kept.items.retain(|(_, item, _)| item != id),
            "move" => kept.moves.retain(|(_, proposed, ..)| proposed != id),
            _ => {}
        }
    }
}

fn install(cx: &mut TestAppContext) {
    static ONCE: Once = Once::new();
    ONCE.call_once(|| plugins::install(heiko_plugins::plugins().with(Tracker)));
    cx.update(|cx| {
        heiko_ui_remote::init(cx);
        probe::install(cx);
    });
}

fn run_id(name: &str) -> RunId {
    RunId(name.into())
}

/// How a run of the model stands.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Stands {
    /// At work, needing nothing.
    Working,
    /// At work, asking to work in another repository.
    Asking,
    /// A fork that finished with changes to land.
    Ready,
    /// A root run whose open PR set is green and ready to merge.
    PrReady,
    /// A root run whose open PR set has failing CI checks.
    PrFailed,
    /// The person stopped it.
    Cancelled,
    /// Done, with nothing to land.
    Finished,
    Landed,
    Closed,
}

/// The model: what the host holds, apart from the tracker's.
#[derive(Debug, Clone, Default)]
struct World {
    /// (project, name, how it stands).
    runs: Vec<(String, String, Stands)>,
    /// Ids of items the person left as they are.
    left: BTreeSet<String>,
    /// How many answers Done holds, by project.
    done: [usize; 2],
}

fn main_of(project: &str) -> String {
    format!("{project}-main")
}

impl World {
    fn stands(&self, run: &str) -> Option<(usize, Stands)> {
        self.runs
            .iter()
            .position(|(_, name, _)| name == run)
            .map(|at| (at, self.runs[at].2))
    }

    /// The run's own item, if it has one.
    fn own(name: &str, stands: Stands) -> Option<(Rank, String)> {
        match stands {
            Stands::Asking => Some((Rank::Ask, format!("ask:{name}"))),
            Stands::Cancelled => {
                Some((Rank::Stopped, format!("stopped:{name}:0")))
            }
            Stands::PrFailed => {
                Some((Rank::Stopped, format!("pr-attention:{name}:0")))
            }
            Stands::Ready => Some((Rank::Land, format!("land:{name}"))),
            Stands::PrReady => Some((Rank::Land, format!("pr-merge:{name}"))),
            _ => None,
        }
    }

    /// The ids that wait in `project`, as the laws say: each run once,
    /// as the first thing it waits for.
    fn waiting(&self, project: &str) -> BTreeSet<String> {
        let kept = kept();
        // Every candidate, with the run it is of and its rank, in the
        // order the inbox gathers them.
        let mut all: Vec<(String, Option<(String, Rank)>)> = Vec::new();
        for (of, name, stands) in &self.runs {
            if of != project {
                continue;
            }
            if let Some((rank, id)) = Self::own(name, *stands) {
                all.push((id, Some((name.clone(), rank))));
            }
        }
        let here = |run: &str| {
            self.runs
                .iter()
                .any(|(of, name, _)| of == project && name == run)
        };
        for (of, id, _, run) in &kept.moves {
            if of != project {
                continue;
            }
            let run = run.clone().filter(|run| here(run));
            all.push((format!("move:{id}"), run.map(|run| (run, Rank::Move))));
        }
        if kept.ready.iter().any(|(of, _)| of == project) {
            all.push(("issues".to_owned(), None));
        }
        for (of, id, run) in &kept.items {
            if of != project {
                continue;
            }
            // A plugin's item is its run's while the run is listed.
            let run = run.clone().filter(|run| {
                self.runs.iter().any(|(of, name, stands)| {
                    of == project
                        && name == run
                        && !matches!(stands, Stands::Landed | Stands::Closed)
                })
            });
            all.push((
                format!("plugin:{TRACKER}:{id}"),
                run.map(|run| (run, Rank::Held)),
            ));
        }
        all.retain(|(id, _)| !self.left.contains(id));
        let mut waiting = BTreeSet::new();
        for (at, (id, run)) in all.iter().enumerate() {
            let first = match run {
                None => true,
                Some((run, rank)) => {
                    !all.iter().enumerate().any(|(other, (_, of))| match of {
                        Some((of, has)) if of == run => {
                            has < rank || (has == rank && other < at)
                        }
                        _ => false,
                    })
                }
            };
            if first {
                waiting.insert(id.clone());
            }
        }
        waiting
    }
}

fn view_of(project: &str, name: &str, stands: Stands) -> RunView {
    let mut view = RunView::new(run_id(name), name, "coder", "gpt-5.5")
        .in_project(project, project);
    if name != main_of(project)
        && !matches!(stands, Stands::PrReady | Stands::PrFailed)
    {
        view = view.with_origin(Origin::Fork {
            from: run_id(&main_of(project)),
            turn: 1,
        });
    }
    view.status = match stands {
        Stands::Working | Stands::Asking => RunStatus::Running,
        Stands::Cancelled => RunStatus::Finished(StopReason::Cancelled),
        _ => RunStatus::Finished(StopReason::Stop),
    };
    if stands == Stands::Ready {
        view.forecast = Some(Forecast {
            changes: 2,
            conflicts: Vec::new(),
        });
    }
    if stands == Stands::Landed {
        view.ending = Some(heiko_ui_remote::view::Ending::Merged { prs: 1 });
    }
    view
}

fn pr_of(
    project: &str,
    stands: Stands,
) -> Option<heiko_ui_remote::pull_request::PullRequest> {
    use heiko_ui_remote::pull_request::{Checks, PrState, PullRequest, Review};
    let state = match stands {
        Stands::PrReady => PrState::Opened {
            number: 7,
            url: format!("https://github.com/me/{project}/pull/7"),
            checks: Checks::Passed,
            review: Review::Approved,
            mergeable: true,
        },
        Stands::PrFailed => PrState::Opened {
            number: 8,
            url: format!("https://github.com/me/{project}/pull/8"),
            checks: Checks::Failed,
            review: Review::None,
            mergeable: true,
        },
        _ => return None,
    };
    Some(PullRequest {
        repo: format!("me/{project}"),
        repo_name: project.into(),
        head: "heiko/branch".into(),
        base: "main".into(),
        mergeable: true,
        title: format!("PR in {project}"),
        keep_pushing: true,
        state,
        ..PullRequest::default()
    })
}

fn catalog(_world: &World) -> Catalog {
    let repo = |name: &str, project: &str| Repo {
        trunk: Some("main".into()),
        forge: Some(format!("me/{name}")),
        ..Repo::new(name, "").in_project(project)
    };
    Catalog {
        repos: vec![
            repo(ALPHA, ALPHA),
            repo("alpha-two", ALPHA),
            repo(BETA, BETA),
        ],
        open_projects: vec![ALPHA.into()],
        pull_requests: true,
        forge: Some("GitHub".into()),
        ..Default::default()
    }
}

type Events = Rc<RefCell<Vec<WorkspaceEvent>>>;

struct Device {
    ws: Entity<Workspace>,
    cx: VisualTestContext,
    events: Events,
}

fn watch(ws: &Entity<Workspace>, cx: &mut TestAppContext) -> Events {
    let events = Events::default();
    let seen = events.clone();
    cx.update(|cx| {
        cx.subscribe(ws, move |_, event: &WorkspaceEvent, _| {
            seen.borrow_mut().push(event.clone())
        })
        .detach()
    });
    events
}

fn sync_asking(world: &World) {
    KEPT.lock().unwrap().asking = world
        .runs
        .iter()
        .filter(|(_, _, stands)| *stands == Stands::Asking)
        .map(|(_, name, _)| name.clone())
        .collect();
}

fn computer(world: &World, cx: &mut TestAppContext) -> Device {
    install(cx);
    sync_asking(world);
    let runs: Vec<RunView> = world
        .runs
        .iter()
        .map(|(project, name, stands)| view_of(project, name, *stands))
        .collect();
    let catalog = catalog(world);
    let window = cx.add_window(|window, cx| {
        Workspace::new("heiko", runs, catalog, window, cx)
    });
    let ws = window.root(cx).unwrap();
    let events = watch(&ws, cx);
    let mut cx = VisualTestContext::from_window(window.into(), cx);
    for (project, name, stands) in &world.runs {
        if let Some(pr) = pr_of(project, *stands) {
            ws.update(&mut cx, |ws, cx| {
                ws.set_pull_request(&run_id(name), pr, cx)
            });
        }
    }
    cx.simulate_resize(size(px(1440.), px(900.)));
    cx.run_until_parked();
    Device { ws, cx, events }
}

/// A phone's window, or a computer's opened anew: both start from what
/// the computer keeps.
fn replica(from: &mut Device, phone: bool, cx: &mut TestAppContext) -> Device {
    let synced = from.ws.read_with(&from.cx, |ws, _| ws.synced());
    let window = cx.add_window(|window, cx| {
        let mut ws = Workspace::new(
            if phone { "phone" } else { "heiko" },
            Vec::new(),
            Catalog::default(),
            window,
            cx,
        );
        if phone {
            ws.draw_remote_views();
        }
        ws
    });
    let ws = window.root(cx).unwrap();
    let events = watch(&ws, cx);
    let mut cx = VisualTestContext::from_window(window.into(), cx);
    let width = if phone { 390. } else { 1440. };
    cx.simulate_resize(size(px(width), px(900.)));
    ws.update(&mut cx, |ws, cx| {
        ws.apply(HostUpdate::Snapshot(Box::new(synced)), cx)
    });
    cx.run_until_parked();
    Device { ws, cx, events }
}

fn settle(cx: &mut VisualTestContext) {
    cx.run_until_parked();
    cx.update(|window, cx| window.draw(cx).clear(cx));
    cx.run_until_parked();
}

/// The host: carries out what either device asked for on the computer,
/// until neither asks for more, then gives the phone what the computer
/// holds and the views it draws without.
fn serve(world: &mut World, computer: &mut Device, phone: Option<&mut Device>) {
    sync_asking(world);
    let mut phone = phone;
    for _ in 0..12 {
        settle(&mut computer.cx);
        let mut asked: Vec<(bool, WorkspaceEvent)> = computer
            .events
            .borrow_mut()
            .drain(..)
            .map(|event| (false, event))
            .collect();
        let mut views = Vec::new();
        if let Some(phone) = phone.as_deref_mut() {
            settle(&mut phone.cx);
            for event in phone.events.borrow_mut().drain(..) {
                match event {
                    WorkspaceEvent::AskViews(keys) => views.extend(keys),
                    event => asked.push((true, event)),
                }
            }
        }
        let mut heard = !views.is_empty();
        for (from_phone, event) in asked {
            let update = match event {
                WorkspaceEvent::Land { run } => {
                    if let Some((at, Stands::Ready)) = world.stands(&run.0) {
                        world.runs[at].2 = Stands::Landed;
                    }
                    Some(HostUpdate::Landed {
                        run,
                        landing: Ok(heiko_ui_plugin::vcs::Landing {
                            changes: Vec::new(),
                            conflicts: Vec::new(),
                            head: "head".into(),
                        }),
                    })
                }
                WorkspaceEvent::MergePullRequest { run } => {
                    if let Some((at, Stands::PrReady)) = world.stands(&run.0) {
                        world.runs[at].2 = Stands::Landed;
                    }
                    Some(HostUpdate::PullRequestMerged { run, prs: 1 })
                }
                // What a phone did to the shared state reaches the
                // computer as its delta.
                WorkspaceEvent::CloseRun { run, class_a } => {
                    if let Some((at, _)) = world.stands(&run.0) {
                        world.runs[at].2 = Stands::Closed;
                    }
                    class_a
                        .filter(|_| from_phone)
                        .and_then(|stamp| stamp.delta)
                        .map(HostUpdate::ClassADelta)
                }
                WorkspaceEvent::Ui { class_a, .. } => class_a
                    .filter(|_| from_phone)
                    .and_then(|stamp| stamp.delta)
                    .map(HostUpdate::ClassADelta),
                _ => None,
            };
            if let Some(update) = update {
                heard = true;
                computer
                    .ws
                    .update(&mut computer.cx, |ws, cx| ws.apply(update, cx));
            }
        }
        if let Some(phone) = phone.as_deref_mut() {
            let synced =
                computer.ws.read_with(&computer.cx, |ws, _| ws.synced());
            let before = phone.ws.read_with(&phone.cx, |ws, _| ws.synced());
            if before != synced {
                heard = true;
                phone.ws.update(&mut phone.cx, |ws, cx| {
                    ws.apply(HostUpdate::Snapshot(Box::new(synced)), cx)
                });
            }
            if !views.is_empty() {
                let built = computer.ws.update(&mut computer.cx, |ws, _| {
                    ws.ask_views("phone", views)
                });
                phone.ws.update(&mut phone.cx, |ws, cx| ws.apply(built, cx));
            }
            // The views the phone holds, built again where they changed.
            let changed = computer
                .ws
                .update(&mut computer.cx, |ws, _| ws.refresh_views());
            if let Some(changed) = changed {
                heard = true;
                phone
                    .ws
                    .update(&mut phone.cx, |ws, cx| ws.apply(changed, cx));
            }
        }
        if !heard {
            break;
        }
    }
}

fn ids(items: &[heiko_ui_remote::inbox::Item]) -> BTreeSet<String> {
    items.iter().map(|item| item.id.clone()).collect()
}

/// The laws of what one device shows, against the model.
fn check(world: &World, device: &mut Device, who: &str) {
    for (n, project) in PROJECTS.into_iter().enumerate() {
        let id = ProjectId::from(project);
        let (waiting, done) = device.ws.read_with(&device.cx, |ws, _| {
            (ws.waiting_in(&id), ws.done_in(&id))
        });
        // A run at most once.
        let mut runs: Vec<&RunId> = waiting
            .iter()
            .filter_map(|item| item.run.as_ref().map(|(run, _)| run))
            .collect();
        let listed = runs.len();
        runs.sort();
        runs.dedup();
        assert_eq!(runs.len(), listed, "{who}: a run twice in {project}");
        // Never one that works and needs nothing, nor another
        // project's.
        for (of, name, stands) in &world.runs {
            let there = waiting.iter().any(|item| {
                matches!(&item.run, Some((run, _)) if &*run.0 == name.as_str())
            });
            if of != project {
                assert!(!there, "{who}: {name} of {of} is in {project}");
            }
            let held = kept()
                .items
                .iter()
                .any(|(_, _, run)| run.as_deref() == Some(name.as_str()));
            let moved = kept()
                .moves
                .iter()
                .any(|(_, _, _, run)| run.as_deref() == Some(name.as_str()));
            if *stands == Stands::Working && !held && !moved {
                assert!(!there, "{who}: {name} works and needs nothing");
            }
        }
        // A run that waits as stopped ends its own chat on the card
        // that answers it, as its item does.
        for item in &waiting {
            let Some((run, Rank::Stopped)) = &item.run else {
                continue;
            };
            let ends = device.ws.read_with(&device.cx, |ws, _| {
                ws.run(run).is_some_and(|view| ws.ends_on_card(view))
            });
            assert!(ends, "{who}: {} stopped with no card", run.0);
        }
        assert_eq!(
            ids(&waiting),
            world.waiting(project),
            "{who}: what waits in {project}"
        );
        assert_eq!(ids(&waiting).len(), waiting.len(), "{who}: an id twice");
        assert_eq!(done.len(), world.done[n], "{who}: Done of {project}");
        assert!(done.len() <= DONE_KEPT);
    }
    // The sidebar counts what waits in the open project, and the
    // selection is a row that is there, or none.
    let (count, open, selected, rows) =
        device.ws.read_with(&device.cx, |ws, _| {
            (
                ws.inbox_count(),
                ws.open_project(),
                ws.inbox_selected(),
                ws.inbox_rows().len(),
            )
        });
    let open = open.expect("a project is open");
    assert_eq!(
        count,
        world.waiting(open.as_str()).len(),
        "{who}: the count"
    );
    if let Some(selected) = selected {
        assert!(selected < rows, "{who}: row {selected} of {rows}");
    }
}

/// What the phone shows of its open project is what the computer holds
/// of it.
fn same(computer: &mut Device, other: &mut Device, who: &str) {
    let open = other
        .ws
        .read_with(&other.cx, |ws, _| ws.open_project())
        .expect("a project is open");
    let of = |device: &mut Device| {
        device.ws.read_with(&device.cx, |ws, _| {
            (ids(&ws.waiting_in(&open)), ws.done_in(&open))
        })
    };
    assert_eq!(of(other), of(computer), "{who} and the computer, {open}");
}

fn world(tc: &TestCase) -> World {
    let mut world = World::default();
    let mut kept = Kept::default();
    for project in PROJECTS {
        world
            .runs
            .push((project.into(), main_of(project), Stands::Finished));
        let runs = tc.draw(gs::integers::<usize>().max_value(4));
        for n in 0..runs {
            let stands = [
                Stands::Working,
                Stands::Asking,
                Stands::Ready,
                Stands::PrReady,
                Stands::PrFailed,
                Stands::Cancelled,
                Stands::Finished,
            ][tc.draw(gs::integers::<usize>().max_value(6))];
            world.runs.push((
                project.into(),
                format!("{project}-run-{n}"),
                stands,
            ));
        }
        let run_of = |tc: &TestCase| {
            let at = tc.draw(gs::integers::<usize>().max_value(runs));
            (at < runs).then(|| format!("{project}-run-{at}"))
        };
        for n in 0..tc.draw(gs::integers::<usize>().max_value(2)) {
            kept.items.push((
                project.into(),
                format!("{project}-item-{n}"),
                run_of(tc),
            ));
        }
        for n in 0..tc.draw(gs::integers::<usize>().max_value(2)) {
            kept.moves.push((
                project.into(),
                format!("{project}-move-{n}"),
                format!("{project}-landed-{n}"),
                run_of(tc),
            ));
        }
        for n in 0..tc.draw(gs::integers::<usize>().max_value(2)) {
            kept.ready
                .push((project.into(), format!("{project}-ready-{n}")));
        }
    }
    *KEPT.lock().unwrap() = kept;
    world
}

/// One thing the person does, on the computer or the phone.
fn act(
    tc: &TestCase,
    world: &mut World,
    computer: &mut Device,
    phone: &mut Device,
) {
    let on_phone = tc.draw(gs::booleans());
    let project = PROJECTS[tc.draw(gs::integers::<usize>().max_value(1))];
    let id = ProjectId::from(project);
    let slot = PROJECTS.iter().position(|of| *of == project).unwrap();
    let waiting: Vec<heiko_ui_remote::inbox::Item> = computer
        .ws
        .read_with(&computer.cx, |ws, _| ws.waiting_in(&id));
    let pick = (!waiting.is_empty()).then(|| {
        waiting[tc.draw(gs::integers::<usize>().max_value(waiting.len() - 1))]
            .clone()
    });
    /// The device the person is at.
    fn at<'a>(
        on_phone: bool,
        computer: &'a mut Device,
        phone: &'a mut Device,
    ) -> &'a mut Device {
        if on_phone { phone } else { computer }
    }
    match tc.draw(gs::integers::<u8>().max_value(7)) {
        // Answer an item that waits, as its kind is answered.
        0..=3 => {
            let Some(item) = pick else { return };
            let run = item.run.as_ref().map(|(run, _)| run.clone());
            let kind = item.id.split(':').next().unwrap_or_default().to_owned();
            let answered = match kind.as_str() {
                "land" => {
                    let run = run.unwrap();
                    let device = at(on_phone, computer, phone);
                    device
                        .ws
                        .update(&mut device.cx, |ws, cx| ws.land(&run, cx));
                    true
                }
                "stopped" | "pr-attention" => {
                    let run = run.unwrap();
                    let device = at(on_phone, computer, phone);
                    device.ws.update(&mut device.cx, |ws, cx| {
                        ws.close_run(&run, cx)
                    });
                    true
                }
                "pr-merge" => {
                    let run = run.unwrap();
                    let device = at(on_phone, computer, phone);
                    device.ws.update(&mut device.cx, |ws, cx| {
                        ws.merge_pull_request(&run, cx)
                    });
                    true
                }
                // A plugin's are answered on the computer, which has
                // the plugin.
                "plugin" => {
                    let heiko_ui_remote::inbox::About::Plugin {
                        item: of, ..
                    } = &item.about
                    else {
                        unreachable!("a plugin's item is about it")
                    };
                    let action = of.actions
                        [tc.draw(gs::integers::<usize>().max_value(1))]
                    .clone();
                    computer.ws.update(&mut computer.cx, |ws, cx| {
                        ws.answer_inbox_item(
                            &id, &item.id, TRACKER, &action, cx,
                        )
                    });
                    true
                }
                "move" => {
                    let proposed = item.id["move:".len()..].to_owned();
                    let answer = answer_of("Move to Done", "move", &proposed);
                    computer.ws.update(&mut computer.cx, |ws, cx| {
                        ws.choose_project(&id, cx);
                        ws.answer_move(TRACKER, &answer, cx)
                    });
                    true
                }
                _ => false,
            };
            if answered {
                world.done[slot] += 1;
            }
        }
        // The person leaves a stopped run as it is.
        4 => {
            let Some(item) =
                pick.filter(|item| item.id.starts_with("stopped:"))
            else {
                return;
            };
            let device = at(on_phone, computer, phone);
            device.ws.update(&mut device.cx, |ws, cx| {
                ws.leave_inbox_item(&id, &item.id, cx)
            });
            world.left.insert(item.id);
            world.done[slot] += 1;
        }
        // About the screen: another project, a tab, a row, up and
        // down, and into an item and back.
        5 | 6 => {
            let done = tc.draw(gs::booleans());
            let by =
                tc.draw(gs::integers::<isize>().min_value(-3).max_value(3));
            let device = at(on_phone, computer, phone);
            device.ws.update(&mut device.cx, |ws, cx| {
                ws.choose_project(&id, cx);
                ws.show_inbox_tab(done, cx);
                ws.move_inbox(by, cx);
            });
        }
        _ => {
            let row = tc.draw(gs::integers::<usize>().max_value(5));
            computer.ws.update(&mut computer.cx, |ws, cx| {
                ws.open_inbox(false, cx);
                ws.select_inbox(row, cx);
                let before = ws.inbox_selected();
                let row =
                    before.and_then(|at| ws.inbox_rows().get(at).cloned());
                if ws.open_inbox_item(cx) {
                    assert!(
                        !matches!(ws.route(), Route::Inbox { .. }),
                        "Enter opened {:?}",
                        ws.route()
                    );
                    ws.escape(cx);
                    assert_eq!(
                        ws.route(),
                        &Route::Inbox {
                            done: false,
                            item: row,
                        },
                        "Esc after Enter"
                    );
                    assert_eq!(ws.inbox_selected(), before, "Esc after Enter");
                }
            });
        }
    }
}

#[hegel::test(test_cases = 120)]
fn the_inbox_holds_what_waits_and_what_was_answered(tc: TestCase) {
    let mut world = world(&tc);
    let mut app = TestAppContext::single();
    let mut computer = computer(&world, &mut app);
    let mut phone = replica(&mut computer, true, &mut app);
    serve(&mut world, &mut computer, Some(&mut phone));
    check(&world, &mut computer, "computer");
    same(&mut computer, &mut phone, "phone");
    for _ in 0..tc.draw(gs::integers::<usize>().max_value(14)) {
        act(&tc, &mut world, &mut computer, &mut phone);
        serve(&mut world, &mut computer, Some(&mut phone));
        check(&world, &mut computer, "computer");
        same(&mut computer, &mut phone, "phone");
        let pending = computer
            .ws
            .read_with(&computer.cx, |ws, _| ws.answers_pending())
            + phone.ws.read_with(&phone.cx, |ws, _| ws.answers_pending());
        assert_eq!(pending, 0, "an answer whose item left is in Done");
    }
    // Opened anew from what the computer keeps, a window shows the
    // same, in each project.
    let mut again = replica(&mut computer, false, &mut app);
    serve(&mut world, &mut computer, None);
    for project in PROJECTS {
        again.ws.update(&mut again.cx, |ws, cx| {
            ws.choose_project(&project.into(), cx)
        });
        check(&world, &mut again, "restarted");
        same(&mut computer, &mut again, "restarted");
    }
}

fn base() -> World {
    World {
        runs: PROJECTS
            .into_iter()
            .map(|project| {
                (project.to_owned(), main_of(project), Stands::Finished)
            })
            .collect(),
        ..World::default()
    }
}

/// Done says how each kind was answered, the newest first, and keeps
/// no more than its bound.
#[gpui::test]
fn done_says_how_and_keeps_the_newest(cx: &mut TestAppContext) {
    let mut world = base();
    world
        .runs
        .push((ALPHA.into(), "ready".into(), Stands::Ready));
    world
        .runs
        .push((ALPHA.into(), "pr-ready".into(), Stands::PrReady));
    world
        .runs
        .push((ALPHA.into(), "stopped".into(), Stands::Cancelled));
    *KEPT.lock().unwrap() = Kept {
        items: vec![(ALPHA.into(), "held".into(), None)],
        moves: vec![(ALPHA.into(), "mv".into(), "is-1".into(), None)],
        ..Kept::default()
    };
    let mut computer = computer(&world, cx);
    serve(&mut world, &mut computer, None);
    let alpha = ProjectId::from(ALPHA);
    computer.ws.update(&mut computer.cx, |ws, cx| {
        ws.land(&run_id("ready"), cx);
        ws.merge_pull_request(&run_id("pr-ready"), cx);
    });
    serve(&mut world, &mut computer, None);
    computer.ws.update(&mut computer.cx, |ws, cx| {
        ws.close_run(&run_id("stopped"), cx);
        let item = ws
            .waiting_in(&alpha)
            .into_iter()
            .find(|item| item.id == "plugin:tracker:held")
            .unwrap();
        let heiko_ui_remote::inbox::About::Plugin { item: of, .. } =
            &item.about
        else {
            unreachable!()
        };
        ws.answer_inbox_item(&alpha, &item.id, TRACKER, &of.actions[0], cx);
        ws.answer_move(TRACKER, &answer_of("Move to Done", "move", "mv"), cx);
    });
    serve(&mut world, &mut computer, None);
    let done = computer
        .ws
        .read_with(&computer.cx, |ws, _| ws.done_in(&alpha));
    let mut said: Vec<(&str, &str)> = done
        .iter()
        .map(|done| (done.id.as_str(), done.line.as_str()))
        .collect();
    said.sort();
    assert_eq!(
        said,
        [
            ("land:ready", "Landed in alpha"),
            ("move:mv", "Move to Done"),
            ("plugin:tracker:held", "You sent held back"),
            ("pr-merge:pr-ready", "You merged the pull requests"),
            ("stopped:stopped:0", "You closed it"),
        ]
    );
    assert!(
        computer
            .ws
            .read_with(&computer.cx, |ws, _| ws.waiting_in(&alpha))
            .is_empty()
    );
    // Past its bound Done forgets the oldest.
    for n in 0..DONE_KEPT + 3 {
        KEPT.lock().unwrap().items.push((
            ALPHA.into(),
            format!("more-{n}"),
            None,
        ));
        computer.ws.update(&mut computer.cx, |ws, cx| {
            let item = ws.waiting_in(&alpha).into_iter().next().unwrap();
            let heiko_ui_remote::inbox::About::Plugin { item: of, .. } =
                &item.about
            else {
                unreachable!()
            };
            ws.answer_inbox_item(&alpha, &item.id, TRACKER, &of.actions[1], cx);
        });
    }
    let done = computer
        .ws
        .read_with(&computer.cx, |ws, _| ws.done_in(&alpha));
    assert_eq!(done.len(), DONE_KEPT);
    assert_eq!(done[0].id, format!("plugin:tracker:more-{}", DONE_KEPT + 2));
    assert_eq!(done[0].line, "Let it through");
}

/// Found by the property: closing a run that stopped, with nothing
/// else happening after, is in Done at once. The run left Waiting as
/// it closed, with no word from the host to settle the answer on.
#[gpui::test]
fn closing_a_stopped_run_is_done_at_once(cx: &mut TestAppContext) {
    let mut world = base();
    world
        .runs
        .push((BETA.into(), "beta-run-0".into(), Stands::Cancelled));
    *KEPT.lock().unwrap() = Kept::default();
    let mut computer = computer(&world, cx);
    let beta = ProjectId::from(BETA);
    computer.ws.update(&mut computer.cx, |ws, cx| {
        assert_eq!(ws.waiting_count(&beta), 1);
        ws.close_run(&run_id("beta-run-0"), cx);
        assert_eq!(ws.waiting_count(&beta), 0);
        assert_eq!(ws.answers_pending(), 0);
        let done = ws.done_in(&beta);
        assert_eq!(done.len(), 1);
        assert_eq!(done[0].line, "You closed it");
    });
}

/// The model's law, pinned: a run the person stopped waits in the
/// inbox with its card, and its own chat lists a row past its items for
/// the same card.
#[gpui::test]
fn a_stopped_run_ends_its_chat_on_its_card(cx: &mut TestAppContext) {
    let mut world = base();
    world
        .runs
        .push((ALPHA.into(), "stopped".into(), Stands::Cancelled));
    *KEPT.lock().unwrap() = Kept::default();
    let computer = computer(&world, cx);
    computer.ws.read_with(&computer.cx, |ws, _| {
        let run = ws.run(&run_id("stopped")).expect("the run");
        assert!(ws.ends_on_card(run));
    });
}

/// A landing that failed leaves its run waiting, and Done says nothing
/// of it.
#[gpui::test]
fn a_landing_that_failed_is_not_done(cx: &mut TestAppContext) {
    let mut world = base();
    world
        .runs
        .push((ALPHA.into(), "ready".into(), Stands::Ready));
    *KEPT.lock().unwrap() = Kept::default();
    let mut computer = computer(&world, cx);
    let alpha = ProjectId::from(ALPHA);
    computer.ws.update(&mut computer.cx, |ws, cx| {
        ws.land(&run_id("ready"), cx);
        ws.apply(
            HostUpdate::Landed {
                run: run_id("ready"),
                landing: Err("main moved".into()),
            },
            cx,
        );
        assert_eq!(ws.answers_pending(), 0);
        assert_eq!(ids(&ws.waiting_in(&alpha)).len(), 1);
        assert!(ws.done_in(&alpha).is_empty());
    });
}

/// The inbox on a desktop: the list at the left with its tabs, the
/// selected item's detail at the right, up and down moving the
/// selection, and the sidebar's count beside Inbox. Empty, it says one
/// calm line.
#[gpui::test]
fn the_inbox_draws_its_list_and_what_the_item_is_about(
    cx: &mut TestAppContext,
) {
    let mut world = base();
    world
        .runs
        .push((ALPHA.into(), "asks".into(), Stands::Asking));
    world
        .runs
        .push((ALPHA.into(), "pr-ready".into(), Stands::PrReady));
    *KEPT.lock().unwrap() = Kept {
        items: vec![(ALPHA.into(), "held".into(), None)],
        ready: vec![(ALPHA.into(), "is-9".into())],
        ..Kept::default()
    };
    let mut computer = computer(&world, cx);
    serve(&mut world, &mut computer, None);
    let cx = &mut computer.cx;
    let ws = computer.ws.clone();
    assert!(
        ws.read_with(cx, |ws, _| matches!(ws.route(), Route::Inbox { .. }))
    );
    settle(cx);
    let list = cx.debug_bounds("inbox-list").expect("the list");
    let detail = cx.debug_bounds("inbox-detail").expect("the detail");
    assert!(list.right() <= detail.left() + px(1.));
    for id in [
        "ask:asks",
        "pr-merge:pr-ready",
        "issues",
        "plugin:tracker:held",
    ] {
        let row = cx
            .debug_bounds(format!("inbox-item:{id}").leak())
            .unwrap_or_else(|| panic!("{id} has a row"));
        assert!(row.left() >= list.left() && row.right() <= list.right());
    }
    assert_eq!(ws.read_with(cx, |ws, _| ws.inbox_selected()), Some(0));
    // Down to the plugin's item, whose answers are drawn; past the end
    // it stays.
    ws.update(cx, |ws, cx| {
        assert!(ws.move_inbox(1, cx));
        ws.move_inbox(9, cx);
    });
    settle(cx);
    assert_eq!(ws.read_with(cx, |ws, _| ws.inbox_selected()), Some(3));
    assert!(cx.debug_bounds("inbox-answer:Send it back").is_some());
    assert!(cx.debug_bounds("inbox-answer:Let it through").is_some());
    // The ready issues, each with its way to start a run.
    ws.update(cx, |ws, cx| {
        ws.move_inbox(-1, cx);
    });
    settle(cx);
    assert!(cx.debug_bounds("inbox-start:is-9").is_some());
    // The sidebar counts them.
    let drawn = cx.update(|_, cx| probe::snapshot(cx));
    assert!(
        drawn
            .iter()
            .any(|el| el.kind == "inbox-count" && el.text == "4"),
        "the count beside Inbox"
    );
    // Nothing waiting in the other project: one calm line.
    ws.update(cx, |ws, cx| ws.choose_project(&BETA.into(), cx));
    settle(cx);
    assert!(cx.debug_bounds("inbox-empty").is_some());
    assert_eq!(ws.read_with(cx, |ws, _| ws.inbox_selected()), None);
}

/// A phone shows the list alone; an item opens to its answer, and the
/// way back returns to the list. Back from a run opened from the inbox
/// returns to the inbox.
#[gpui::test]
fn a_phone_opens_an_item_to_its_answer(cx: &mut TestAppContext) {
    let mut world = base();
    world
        .runs
        .push((ALPHA.into(), "asks".into(), Stands::Asking));
    *KEPT.lock().unwrap() = Kept::default();
    let mut computer = computer(&world, cx);
    let mut phone = replica(&mut computer, true, cx);
    serve(&mut world, &mut computer, Some(&mut phone));
    let ws = phone.ws.clone();
    let cx = &mut phone.cx;
    assert_eq!(ws.read_with(cx, |ws, _| ws.route().clone()), Route::inbox());
    assert_eq!(ws.read_with(cx, |ws, _| ws.inbox_selected()), None);
    settle(cx);
    assert!(cx.debug_bounds("inbox-item:ask:asks").is_some());
    assert!(cx.debug_bounds("inbox-detail").is_none());
    ws.update(cx, |ws, cx| ws.select_inbox(0, cx));
    settle(cx);
    let opened = Route::Inbox {
        done: false,
        item: Some("ask:asks".into()),
    };
    assert_eq!(ws.read_with(cx, |ws, _| ws.route().clone()), opened);
    assert!(
        cx.debug_bounds("inbox-item:ask:asks").is_none(),
        "the item replaces the list with its detail"
    );
    // Into the run, and back to the item; back again, to the list.
    ws.update(cx, |ws, cx| {
        assert!(ws.open_inbox_item(cx));
        assert_eq!(ws.route(), &Route::Run(run_id("asks")));
        assert!(ws.came_from_inbox());
        ws.back(cx);
        assert_eq!(ws.route(), &opened);
        ws.back(cx);
        assert_eq!(ws.route(), &Route::inbox());
    });
}

/// Leaving a stopped run as it is removes only that stopped item; a
/// lower-rank waiting item for the same run (such as a proposed move)
/// still surfaces in Waiting instead of being dropped by deduplication.
#[gpui::test]
fn leaving_a_stopped_run_keeps_its_waiting_move(cx: &mut TestAppContext) {
    let mut world = base();
    world
        .runs
        .push((ALPHA.into(), "stopped".into(), Stands::Cancelled));
    *KEPT.lock().unwrap() = Kept {
        moves: vec![(
            ALPHA.into(),
            "mv".into(),
            "is-1".into(),
            Some("stopped".into()),
        )],
        ..Kept::default()
    };
    let mut computer = computer(&world, cx);
    let alpha = ProjectId::from(ALPHA);
    computer.ws.update(&mut computer.cx, |ws, cx| {
        assert_eq!(
            ids(&ws.waiting_in(&alpha)),
            BTreeSet::from(["stopped:stopped:0".to_owned()])
        );
        ws.leave_inbox_item(&alpha, "stopped:stopped:0", cx);
        assert_eq!(
            ids(&ws.waiting_in(&alpha)),
            BTreeSet::from(["move:mv".to_owned()])
        );
    });
}

/// A finished root run that still carries a non-empty `forecast` ships
/// through its pull request lifecycle rather than appearing as `land:{run}`:
/// before opening a PR it surfaces `pr-open:{run}`, while checks run it
/// leaves Waiting, and once checks pass and review is approved it surfaces
/// `pr-merge:{run}`.
#[gpui::test]
fn root_run_with_forecast_tracks_pr_lifecycle_instead_of_land(
    cx: &mut TestAppContext,
) {
    use heiko_ui_remote::pull_request::{Checks, PrState, PullRequest, Review};
    let world = base();
    *KEPT.lock().unwrap() = Kept::default();
    let mut computer = computer(&world, cx);
    let alpha = ProjectId::from(ALPHA);
    let run = run_id("root-pr");
    let mut root_view =
        RunView::new(run.clone(), "root-pr", "coder", "gpt-5.5")
            .in_project(ALPHA, ALPHA);
    root_view.status = RunStatus::Finished(StopReason::Stop);
    computer.ws.update(&mut computer.cx, |ws, cx| {
        ws.apply(HostUpdate::Run(Box::new(root_view)), cx);
        ws.apply(
            HostUpdate::Forecast {
                run: run.clone(),
                forecast: Some(Forecast {
                    changes: 3,
                    conflicts: Vec::new(),
                }),
            },
            cx,
        );
        assert_eq!(
            ids(&ws.waiting_in(&alpha)),
            BTreeSet::from(["pr-open:root-pr".to_owned()])
        );
        ws.apply(
            HostUpdate::PullRequest {
                run: run.clone(),
                pr: Box::new(PullRequest {
                    repo: "cfcosta/alpha".into(),
                    repo_name: ALPHA.into(),
                    head: "heiko/root-pr".into(),
                    base: "main".into(),
                    mergeable: true,
                    title: "Fix retry".into(),
                    state: PrState::Opened {
                        number: 99,
                        url: "https://github.com/cfcosta/alpha/pull/99".into(),
                        checks: Checks::Running,
                        review: Review::Pending,
                        mergeable: true,
                    },
                    ..PullRequest::default()
                }),
            },
            cx,
        );
        assert!(
            ws.waiting_in(&alpha).is_empty(),
            "while CI runs, the open PR waits on GitHub, not the person"
        );
        ws.apply(
            HostUpdate::PullRequestState {
                run: run.clone(),
                state: PrState::Opened {
                    number: 99,
                    url: "https://github.com/cfcosta/alpha/pull/99".into(),
                    checks: Checks::Passed,
                    review: Review::Approved,
                    mergeable: true,
                },
            },
            cx,
        );
        assert_eq!(
            ids(&ws.waiting_in(&alpha)),
            BTreeSet::from(["pr-merge:root-pr".to_owned()])
        );
    });
}

/// Across arbitrary forecast, PR-set, and ending transitions on a finished
/// `Origin::Root` run when `catalog.pull_requests` is enabled:
/// - `land:{run}` is never emitted (even with a non-empty `forecast`),
/// - Waiting matches the exact PR lifecycle oracle (`pr-open`, `pr-attention`,
///   `pr-merge`, or empty while checks run / draft / merged), and
/// - a phone replica and a freshly rehydrated window agree on Waiting.
#[hegel::test(test_cases = 60)]
fn root_run_pr_inbox_lifecycle_matches_oracle_across_devices(tc: TestCase) {
    use heiko_ui_remote::pull_request::{
        Checks,
        PrState,
        PullRequest,
        RepoPullRequest,
        Review,
    };

    let draw_checks = |tc: &TestCase| match tc
        .draw(gs::integers::<u8>().min_value(0).max_value(3))
    {
        0 => Checks::Running,
        1 => Checks::Passed,
        2 => Checks::Failed,
        _ => Checks::None,
    };
    let draw_review = |tc: &TestCase| match tc
        .draw(gs::integers::<u8>().min_value(0).max_value(3))
    {
        0 => Review::None,
        1 => Review::Pending,
        2 => Review::Approved,
        _ => Review::ChangesRequested,
    };
    let draw_state = |tc: &TestCase, number: u64| {
        let url = format!("https://github.com/cfcosta/alpha/pull/{number}");
        match tc.draw(gs::integers::<u8>().min_value(0).max_value(6)) {
            0 => PrState::Draft,
            1 => PrState::Creating,
            2 => PrState::Opened {
                number,
                url,
                checks: draw_checks(tc),
                review: draw_review(tc),
                mergeable: tc.draw(gs::booleans()),
            },
            3 => PrState::Merging { number, url },
            4 => PrState::Merged { number, url },
            5 => PrState::Closed { number, url },
            _ => PrState::Failed("failed".into()),
        }
    };

    let world = base();
    *KEPT.lock().unwrap() = Kept::default();
    let mut app = TestAppContext::single();
    let mut computer = computer(&world, &mut app);
    let mut phone = replica(&mut computer, true, &mut app);
    let alpha = ProjectId::from(ALPHA);
    let run = run_id("root-pr-prop");
    let mut root_view =
        RunView::new(run.clone(), "root-pr-prop", "coder", "gpt-5.5")
            .in_project(ALPHA, ALPHA);
    root_view.status = RunStatus::Finished(StopReason::Stop);

    let apply_both = |computer: &mut Device,
                      phone: &mut Device,
                      update: HostUpdate| {
        computer.ws.update(&mut computer.cx, |ws, cx| {
            ws.apply(update.clone(), cx);
        });
        phone.ws.update(&mut phone.cx, |ws, cx| {
            ws.apply(update, cx);
        });
    };

    apply_both(
        &mut computer,
        &mut phone,
        HostUpdate::Run(Box::new(root_view)),
    );

    let mut has_changes = false;
    let mut has_conflicts = false;
    let mut current_pr: Option<PullRequest> = None;
    let mut ended = false;
    let steps = tc.draw(gs::integers::<usize>().min_value(1).max_value(8));

    for _ in 0..steps {
        let action = tc.draw(gs::integers::<u8>().min_value(0).max_value(2));
        match action {
            0 => {
                // Forecast update (0..=5 changes, optional conflicts).
                let changes =
                    tc.draw(gs::integers::<usize>().min_value(0).max_value(5));
                let conflicts = if tc.draw(gs::booleans()) {
                    vec!["src/lib.rs".into()]
                } else {
                    Vec::new()
                };
                has_changes = changes > 0;
                has_conflicts = !conflicts.is_empty();
                let forecast = if changes == 0 && conflicts.is_empty() {
                    None
                } else {
                    Some(Forecast { changes, conflicts })
                };
                apply_both(
                    &mut computer,
                    &mut phone,
                    HostUpdate::Forecast {
                        run: run.clone(),
                        forecast,
                    },
                );
            }
            1 => {
                // Publish or update a multi-repo PullRequest set.
                let draft = tc.draw(gs::booleans());
                let sib_count =
                    tc.draw(gs::integers::<usize>().min_value(0).max_value(2));
                let siblings: Vec<RepoPullRequest> = (0..sib_count)
                    .map(|i| RepoPullRequest {
                        repo: format!("cfcosta/sib-{i}"),
                        repo_name: format!("sib-{i}"),
                        head: "heiko/root-pr-prop".into(),
                        base: "main".into(),
                        mergeable: true,
                        title: format!("Sib {i}"),
                        state: draw_state(&tc, 20 + i as u64),
                        ..RepoPullRequest::default()
                    })
                    .collect();
                let pr = PullRequest {
                    repo: "cfcosta/alpha".into(),
                    repo_name: ALPHA.into(),
                    head: "heiko/root-pr-prop".into(),
                    base: "main".into(),
                    mergeable: true,
                    title: "Ship feature".into(),
                    draft,
                    state: draw_state(&tc, 10),
                    siblings,
                    ..PullRequest::default()
                };
                current_pr = Some(pr.clone());
                apply_both(
                    &mut computer,
                    &mut phone,
                    HostUpdate::PullRequest {
                        run: run.clone(),
                        pr: Box::new(pr),
                    },
                );
            }
            _ => {
                // End the run (Merged or Dropped).
                let update = if tc.draw(gs::booleans()) {
                    HostUpdate::PullRequestMerged {
                        run: run.clone(),
                        prs: 1,
                    }
                } else {
                    HostUpdate::Dropped {
                        run: run.clone(),
                        result: Ok(()),
                    }
                };
                ended = true;
                apply_both(&mut computer, &mut phone, update);
            }
        }

        let expected: BTreeSet<String> = if ended {
            BTreeSet::new()
        } else if has_conflicts {
            BTreeSet::from(["stopped:root-pr-prop:0".to_owned()])
        } else if let Some(pr) = &current_pr {
            if pr.has_live_prs() {
                if pr.needs_attention().is_some() {
                    BTreeSet::from(["pr-attention:root-pr-prop:0".to_owned()])
                } else if pr.ready_to_merge() {
                    BTreeSet::from(["pr-merge:root-pr-prop".to_owned()])
                } else {
                    BTreeSet::new()
                }
            } else {
                BTreeSet::new()
            }
        } else if has_changes {
            BTreeSet::from(["pr-open:root-pr-prop".to_owned()])
        } else {
            BTreeSet::new()
        };

        let got_computer = computer
            .ws
            .read_with(&computer.cx, |ws, _| ids(&ws.waiting_in(&alpha)));
        let got_phone = phone
            .ws
            .read_with(&phone.cx, |ws, _| ids(&ws.waiting_in(&alpha)));
        assert!(
            !got_computer.iter().any(|id| id.starts_with("land:")),
            "root run must never emit land:* when pull_requests is on: {got_computer:?}"
        );
        assert_eq!(got_computer, expected, "computer inbox mismatch");
        assert_eq!(got_phone, expected, "phone inbox mismatch");
    }

    // Rehydrated window from computer snapshot matches too.
    let reopened = replica(&mut computer, false, &mut app);
    let got_computer = computer
        .ws
        .read_with(&computer.cx, |ws, _| ids(&ws.waiting_in(&alpha)));
    let got_reopened = reopened
        .ws
        .read_with(&reopened.cx, |ws, _| ids(&ws.waiting_in(&alpha)));
    assert_eq!(got_reopened, got_computer, "rehydrated inbox mismatch");
}

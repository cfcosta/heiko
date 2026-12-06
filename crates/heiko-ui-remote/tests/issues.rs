//! Issues own runs (ADR 0075). Core knows an issue as an id on a run,
//! and reads the rest from the book of the plugin that keeps the
//! project's (`points::ISSUES`): here a test plugin with any book, and
//! any runs. The laws: a run draws its issue's head and one tab per run
//! of the issue; an issue opens on its newest run, or on the new run's
//! composer; the board and the list draw the same issues, each once, in
//! its column and in the book's order; a filter hides exactly what it
//! should; a proposed move's answers are the plugin's actions; the
//! sidebar counts what is ready; a phone draws what the computer built;
//! a run with no issue opens as its own page and is on no card, and the
//! issue its agent opens makes its page that issue's, on the computer
//! and a phone; the main chat, which works on no issue, draws none; the
//! new run's sentence reads "no issue" until one is picked; and with no
//! book every screen still draws.

use std::{
    cell::RefCell,
    collections::BTreeSet,
    rc::Rc,
    sync::{Mutex, Once},
};

use gpui::{
    Bounds,
    Entity,
    Modifiers,
    Pixels,
    TestAppContext,
    VisualTestContext,
    px,
    size,
};
use hegel::{TestCase, generators as gs};
use heiko_agent::tool::RunId;
use heiko_ui_kit::{
    assets::Icon,
    probe::{self, ProbedElement},
};
use heiko_ui_plugin::{
    Link,
    Manifest,
    NavEntry,
    UiPlugin,
    ViewCx,
    points::{
        self,
        IssueBook,
        IssueColumn,
        IssueFilter,
        IssueHead,
        IssueMaker,
        IssueRef,
        MoveAnswer,
        ProposedMove,
    },
};
use heiko_ui_remote::{
    Workspace,
    catalog::{Catalog, Repo},
    plugins,
    route::{IssuesView, Route},
    update::HostUpdate,
    view::{Origin, RunView},
    workspace::WorkspaceEvent,
};
use serde_json::json;

const PROJECT: &str = "heiko-agent";
const TRACKER: &str = "tracker";
const COLUMNS: [(&str, &str); 5] = [
    ("ready", "Ready"),
    ("in_progress", "In progress"),
    ("in_review", "In review"),
    ("blocked", "Blocked"),
    ("done", "Done"),
];
const FILTERS: [&str; 3] = ["bugs", "p0", "old"];

/// The book [`Tracker`] keeps of [`PROJECT`]; none keeps no issues.
static BOOK: Mutex<Option<IssueBook>> = Mutex::new(None);

fn book() -> Option<IssueBook> {
    BOOK.lock().unwrap().clone()
}

/// Whether [`Tracker`] adds a group to a run's panel.
static PANEL_NOTE: Mutex<bool> = Mutex::new(false);

/// A plugin that keeps [`PROJECT`]'s issues, lists them in the sidebar
/// with how many are ready, and tells the host of every action asked
/// of it.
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
            .contribute(points::ISSUES, |at: &points::AtProject, _| {
                book().filter(|_| at.project == PROJECT)
            })
            .contribute(points::INSPECTOR, |_: &points::AtRun, _| {
                PANEL_NOTE.lock().unwrap().then(|| {
                    heiko_ui_plugin::tree::Node::text("The tracker's note")
                })
            })
            .contribute(points::SIDEBAR_PROJECT, |at: &points::AtProject, _| {
                let book = book().filter(|_| at.project == PROJECT)?;
                let ready = book
                    .columns
                    .first()
                    .map_or(0, |first| book.in_column(&first.id).count());
                Some(
                    NavEntry::new("Issues", Icon::Runs, Link::page("board"))
                        .detail(format!("{ready} ready")),
                )
            })
    }

    fn on_action(
        &self,
        action: &str,
        args: &serde_json::Value,
        view: &mut ViewCx<'_, Self>,
    ) {
        view.handle.act(json!({
            "action": action,
            "args": args,
            "project": view.params.get("project"),
        }));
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

fn id(name: &str) -> RunId {
    RunId(name.into())
}

/// A book and the runs core knows.
/// Pinned: a phone opens the board on Blocked, then Done, then Ready.
/// Blocked and Done start past the right edge of the row at 390 px;
/// each opened tab is scrolled fully into view, and Ready scrolls the
/// row back.
#[gpui::test]
fn a_phone_scrolls_the_open_column_into_view(cx: &mut TestAppContext) {
    let world = World {
        book: IssueBook {
            columns: columns(),
            ..IssueBook::default()
        },
        runs: Vec::new(),
    };
    let (ws, mut cx, _) = open(&world, 390., cx);
    for column in ["blocked", "done", "ready"] {
        ws.update(&mut cx, |ws, cx| {
            ws.show_issues(
                IssuesView::Board,
                Some(column.into()),
                BTreeSet::new(),
                cx,
            )
        });
        settle(&mut cx);
        let tab = at(&mut cx, format!("issue-column:{column}")).unwrap();
        assert!(
            left(tab) >= 0. && f32::from(tab.right()) <= 390.,
            "the tab of {column} at {tab:?}"
        );
    }
}

#[derive(Debug, Clone)]
struct World {
    book: IssueBook,
    /// Newest first, as the workspace keeps them.
    runs: Vec<RunView>,
}

impl World {
    /// Whether `run` works on `issue` as the issue's page lists it: its
    /// own record names the issue, and it is no sub-agent.
    fn names(run: &RunView, issue: &str) -> bool {
        run.issue.as_deref() == Some(issue)
            && !matches!(run.origin, Origin::SubAgent { .. })
    }

    /// The runs of `issue`, oldest first: in the book's order, then the
    /// ones it does not list.
    fn runs_of(&self, issue: &IssueHead) -> Vec<RunId> {
        let named: Vec<&RunView> = self
            .runs
            .iter()
            .filter(|run| Self::names(run, &issue.id))
            .collect();
        let mut listed: Vec<RunId> = issue
            .runs
            .iter()
            .filter(|id| named.iter().any(|run| run.id == **id))
            .cloned()
            .collect();
        let mut dedup = Vec::new();
        listed.retain(|id| {
            let new = !dedup.contains(id);
            dedup.push(id.clone());
            new
        });
        for run in named.iter().rev() {
            if !listed.contains(&run.id) {
                listed.push(run.id.clone());
            }
        }
        listed
    }

    /// Whether the board shows `issue` while `filters` are pressed.
    fn shows(issue: &IssueHead, filters: &BTreeSet<String>) -> bool {
        if let Some(by) = &issue.shown_by
            && !filters.contains(by.as_str())
        {
            return false;
        }
        filters.iter().all(|filter| {
            issue.shown_by.as_deref() == Some(filter.as_str())
                || issue.tags.iter().any(|tag| tag == filter)
        })
    }

    /// The issues of `column` the board shows, in the book's order.
    fn shown_in(
        &self,
        column: &str,
        filters: &BTreeSet<String>,
    ) -> Vec<&IssueHead> {
        self.book
            .issues
            .iter()
            .filter(|issue| issue.column == column)
            .filter(|issue| Self::shows(issue, filters))
            .collect()
    }
}

fn columns() -> Vec<IssueColumn> {
    COLUMNS
        .iter()
        .map(|(id, title)| IssueColumn {
            id: (*id).into(),
            title: (*title).into(),
        })
        .collect()
}

/// Any book and any runs: issues in any column, hidden or tagged, runs
/// on issues the book has, on ones it lacks and on none, sub-agents
/// among them, a book that lists runs in any order (and runs that name
/// another issue), and moves to any column.
fn world(tc: &TestCase) -> World {
    let issues = tc.draw(gs::integers::<usize>().max_value(7));
    let runs = tc.draw(gs::integers::<usize>().max_value(6));
    let issue_id = |n: usize| format!("is-{n}");
    let run_views: Vec<RunView> = (0..runs)
        .map(|n| {
            let on = tc.draw(gs::integers::<usize>().max_value(issues + 1));
            let mut run = RunView::new(
                id(&format!("run-{n}")),
                format!("run {n}"),
                "coder",
                "gpt-5.5",
            )
            .in_repo(PROJECT);
            // One past the book's issues is an issue it lacks; two past,
            // no issue at all.
            if on <= issues {
                run = run.on_issue(issue_id(on));
            }
            if n > 0 && tc.draw(gs::integers::<u8>().max_value(4)) == 0 {
                run = run.with_origin(Origin::SubAgent {
                    parent: id("run-0"),
                });
            }
            run
        })
        .collect();
    let heads: Vec<IssueHead> = (0..issues)
        .map(|n| {
            let column = tc.draw(gs::integers::<usize>().max_value(4));
            let mut listed: Vec<RunId> = run_views
                .iter()
                .filter(|_| tc.draw(gs::booleans()))
                .map(|run| run.id.clone())
                .collect();
            if tc.draw(gs::booleans()) {
                listed.reverse();
            }
            let tags = FILTERS[..2]
                .iter()
                .filter(|_| tc.draw(gs::booleans()))
                .map(|tag| (*tag).to_owned())
                .collect();
            let waits = tc.draw(gs::booleans()) && n > 0;
            IssueHead {
                id: issue_id(n),
                title: format!("Issue {n} {}", "word ".repeat(n)),
                description: if n % 2 == 0 {
                    "What it is about.".into()
                } else {
                    String::new()
                },
                column: COLUMNS[column].0.into(),
                priority: format!("P{}", n % 4),
                maker: if tc.draw(gs::booleans()) {
                    IssueMaker::Agent
                } else {
                    IssueMaker::Person
                },
                made_in: run_views.first().map(|run| run.id.clone()),
                created: Some(1_793_853_060 + n as i64 * 60),
                runs: listed,
                waits_on: waits
                    .then(|| IssueRef {
                        id: issue_id(n - 1),
                        title: "The one before".into(),
                    })
                    .into_iter()
                    .collect(),
                blocks: Vec::new(),
                tags,
                shown_by: (tc.draw(gs::integers::<u8>().max_value(4)) == 0)
                    .then(|| "old".to_owned()),
                ..IssueHead::default()
            }
        })
        .collect();
    let moves = if issues == 0 {
        0
    } else {
        tc.draw(gs::integers::<usize>().max_value(3))
    };
    let moves = (0..moves)
        .map(|n| {
            let issue = tc.draw(gs::integers::<usize>().max_value(issues - 1));
            let to = tc.draw(gs::integers::<usize>().max_value(4));
            let by = tc.draw(gs::integers::<usize>().max_value(runs));
            ProposedMove {
                id: format!("mv-{n}"),
                issue: issue_id(issue),
                run: run_views.get(by).map(|run| run.id.clone()),
                to: COLUMNS[to].0.into(),
                title: format!("Move {n} happened"),
                line: format!("Move it to {}?", COLUMNS[to].1),
                confirm: MoveAnswer {
                    label: format!("Move to {}", COLUMNS[to].1),
                    action: "confirm".into(),
                    args: json!({ "move": format!("mv-{n}") }),
                },
                refuse: MoveAnswer {
                    label: "Leave it".into(),
                    action: "refuse".into(),
                    args: json!({ "move": format!("mv-{n}") }),
                },
            }
        })
        .collect();
    World {
        book: IssueBook {
            columns: columns(),
            issues: heads,
            moves,
            filters: FILTERS
                .iter()
                .map(|filter| IssueFilter {
                    id: (*filter).into(),
                    label: filter.to_uppercase(),
                })
                .collect(),
            views: Vec::new(),
            save: Some("save".into()),
            link_github: None,
        },
        runs: run_views,
    }
}

fn catalog() -> Catalog {
    Catalog {
        repos: vec![Repo::new(PROJECT, "")],
        open_projects: vec![PROJECT.into()],
        ..Default::default()
    }
}

type Events = Rc<RefCell<Vec<WorkspaceEvent>>>;

/// A computer's window on `runs`, `width` wide, with what it asks of
/// the host.
fn open_with(
    runs: Vec<RunView>,
    width: f32,
    cx: &mut TestAppContext,
) -> (Entity<Workspace>, VisualTestContext, Events) {
    open_in(runs, catalog(), width, cx)
}

/// [`open_with`], with the catalog the host gave.
fn open_in(
    runs: Vec<RunView>,
    catalog: Catalog,
    width: f32,
    cx: &mut TestAppContext,
) -> (Entity<Workspace>, VisualTestContext, Events) {
    install(cx);
    let window = cx.add_window(|window, cx| {
        Workspace::new("heiko", runs, catalog, window, cx)
    });
    let workspace = window.root(cx).unwrap();
    let events = Events::default();
    let seen = events.clone();
    cx.update(|cx| {
        cx.subscribe(&workspace, move |_, event: &WorkspaceEvent, _| {
            seen.borrow_mut().push(event.clone())
        })
        .detach()
    });
    let cx = VisualTestContext::from_window(window.into(), cx);
    cx.simulate_resize(size(px(width), px(2400.)));
    cx.run_until_parked();
    (workspace, cx, events)
}

/// The window of `world`: its book is the tracker's from here on.
fn open(
    world: &World,
    width: f32,
    cx: &mut TestAppContext,
) -> (Entity<Workspace>, VisualTestContext, Events) {
    *BOOK.lock().unwrap() = Some(world.book.clone());
    open_with(world.runs.clone(), width, cx)
}

fn go(ws: &Entity<Workspace>, route: Route, cx: &mut VisualTestContext) {
    ws.update(cx, |ws, cx| ws.navigate(route, cx));
    settle(cx);
}

fn settle(cx: &mut VisualTestContext) {
    cx.run_until_parked();
    cx.update(|window, cx| window.draw(cx).clear(cx));
    cx.run_until_parked();
}

/// Where the element `selector` names was drawn, if it was.
fn at(cx: &mut VisualTestContext, selector: String) -> Option<Bounds<Pixels>> {
    cx.debug_bounds(selector.leak())
}

fn top(bounds: Bounds<Pixels>) -> f32 {
    bounds.origin.y.into()
}

fn left(bounds: Bounds<Pixels>) -> f32 {
    bounds.origin.x.into()
}

/// What was drawn last.
fn drawn(cx: &mut VisualTestContext) -> Vec<ProbedElement> {
    settle(cx);
    cx.update(|_, cx| probe::snapshot(cx))
}

/// What breaks the layout laws in what was drawn last: a piece of zero
/// size, or one outside the window.
fn problems(cx: &mut VisualTestContext, width: f32) -> Vec<String> {
    let all = drawn(cx);
    all.clone()
        .into_iter()
        .filter_map(|el| {
            let x: f32 = el.bounds.origin.x.into();
            let w: f32 = el.bounds.size.width.into();
            let h: f32 = el.bounds.size.height.into();
            let what = if w <= 0. || h <= 0. {
                format!("zero size ({w:.1}x{h:.1})")
            } else if probe::runs_out(&el, &all, width) {
                format!("outside 0..{width}: {x:.1}..{:.1}", x + w)
            } else {
                return None;
            };
            Some(format!("{} {:?}: {what}", el.kind, el.text))
        })
        .collect()
}

/// The title the board's card drawn at `card` says.
fn card_title(
    cx: &mut VisualTestContext,
    card: Bounds<Pixels>,
) -> Option<String> {
    drawn(cx)
        .into_iter()
        .find(|el| el.kind == "issue" && el.bounds.contains(&card.center()))
        .map(|el| el.text)
}

/// The title the head of the issue `id` says.
fn head_title(cx: &mut VisualTestContext, id: &str) -> Option<String> {
    let probe = format!("issue-title:{id}");
    drawn(cx)
        .into_iter()
        .find(|el| el.kind == "issue-title" && el.id == probe)
        .map(|el| el.text)
}

fn actions(events: &Events) -> Vec<serde_json::Value> {
    events
        .borrow()
        .iter()
        .filter_map(|event| match event {
            WorkspaceEvent::PluginAct { plugin, action, .. }
                if plugin == TRACKER =>
            {
                Some(action.clone())
            }
            _ => None,
        })
        .collect()
}

/// The law of a run's page: with its issue in the book, the issue's
/// head, the crumbs `project / Issues / id`, and a tab for exactly the
/// runs that name the issue; else its own title and no tab at all.
fn check_run_page(
    world: &World,
    ws: &Entity<Workspace>,
    run: &RunView,
    cx: &mut VisualTestContext,
) {
    go(ws, Route::Run(run.id.clone()), cx);
    let head = run
        .issue
        .as_deref()
        .and_then(|issue| world.book.issue(issue));
    let crumbs = ws.read_with(cx, |ws, _| ws.crumbs());
    match head {
        Some(head) => {
            assert!(
                at(cx, format!("issue-head:{}", head.id)).is_some(),
                "{} draws the head of {}",
                run.id,
                head.id
            );
            assert_eq!(
                head_title(cx, &head.id).as_deref(),
                Some(head.title.as_str()),
                "the title of {} on {}",
                head.id,
                run.id
            );
            assert_eq!(
                crumbs,
                vec![PROJECT.into(), "Issues".into(), head.id.clone().into()]
                    as Vec<gpui::SharedString>
            );
        }
        None => assert_eq!(
            crumbs.last().map(ToString::to_string),
            Some(run.title.clone()),
            "{} draws its own title",
            run.id
        ),
    }
    for issue in &world.book.issues {
        assert_eq!(
            at(cx, format!("issue-head:{}", issue.id)).is_some(),
            head.is_some_and(|head| head.id == issue.id),
            "the head of {} on {}",
            issue.id,
            run.id
        );
    }
    let tabs: Vec<RunId> =
        head.map(|head| world.runs_of(head)).unwrap_or_default();
    let mut last: Option<f32> = None;
    for other in &world.runs {
        let tab = at(cx, format!("issue-tab:{}", other.id));
        assert_eq!(
            tab.is_some(),
            tabs.contains(&other.id),
            "the tab of {} on {} ({:?})",
            other.id,
            run.id,
            run.issue
        );
    }
    // In the issue's order, oldest first.
    for tab in &tabs {
        let bounds = at(cx, format!("issue-tab:{tab}")).unwrap();
        let place = top(bounds) * 10_000. + left(bounds);
        assert!(last.is_none_or(|last| last < place), "{tab} in order");
        last = Some(place);
    }
}

#[hegel::test(test_cases = 30)]
fn a_run_draws_its_issues_head_and_a_tab_per_run_of_the_issue(tc: TestCase) {
    let world = world(&tc);
    let mut app = TestAppContext::single();
    let (ws, mut cx, _) = open(&world, 1440., &mut app);
    for run in &world.runs {
        check_run_page(&world, &ws, run, &mut cx);
    }
}

/// Pinned: a run whose book lists the issue's runs newest first, beside
/// a sub-agent on the same issue and a run on another. The tabs are the
/// two runs that name the issue, in the book's order.
#[gpui::test]
fn the_tabs_are_the_runs_that_name_the_issue_in_the_books_order(
    cx: &mut TestAppContext,
) {
    let run = |n: usize, issue: &str| {
        RunView::new(id(&format!("run-{n}")), format!("run {n}"), "coder", "m")
            .in_repo(PROJECT)
            .on_issue(issue)
    };
    let world = World {
        book: IssueBook {
            columns: columns(),
            issues: vec![
                IssueHead {
                    id: "is-0".into(),
                    title: "Honor Retry-After".into(),
                    column: "in_progress".into(),
                    // It lists a run that names another issue, too.
                    runs: vec![id("run-1"), id("run-3"), id("run-0")],
                    ..IssueHead::default()
                },
                IssueHead {
                    id: "is-1".into(),
                    column: "ready".into(),
                    ..IssueHead::default()
                },
            ],
            ..IssueBook::default()
        },
        runs: vec![
            run(0, "is-0"),
            run(1, "is-0"),
            run(2, "is-0").with_origin(Origin::SubAgent {
                parent: id("run-0"),
            }),
            run(3, "is-1"),
        ],
    };
    let (ws, mut cx, _) = open(&world, 1440., cx);
    assert_eq!(
        world.runs_of(&world.book.issues[0]),
        vec![id("run-1"), id("run-0")]
    );
    for run in &world.runs {
        check_run_page(&world, &ws, run, &mut cx);
    }
}

/// The law of an issue's page: with runs, the screen of its newest
/// one; with none, its head over the new run's composer, whose sentence
/// names it.
fn check_issue_page(
    world: &World,
    ws: &Entity<Workspace>,
    issue: &IssueHead,
    cx: &mut VisualTestContext,
) {
    go(ws, Route::issue(issue.id.clone()), cx);
    let route = ws.read_with(cx, |ws, _| ws.route().clone());
    match world.runs_of(issue).last() {
        Some(newest) => {
            assert_eq!(route, Route::Run(newest.clone()), "{}", issue.id);
        }
        None => {
            assert_eq!(route, Route::issue(issue.id.clone()));
            assert!(at(cx, format!("issue-head:{}", issue.id)).is_some());
            let word = at(cx, "new-run-issue".into())
                .expect("the sentence names the issue");
            let words: Vec<ProbedElement> = drawn(cx)
                .into_iter()
                .filter(|el| el.kind == "word")
                .collect();
            let first = words
                .iter()
                .min_by(|a, b| {
                    let place = |el: &ProbedElement| {
                        top(el.bounds) * 10_000. + left(el.bounds)
                    };
                    place(a).total_cmp(&place(b))
                })
                .expect("the sentence has words");
            assert_eq!(first.text, issue.id);
            assert!((left(first.bounds) - left(word)).abs() < 2.);
            assert_eq!(
                ws.read_with(cx, |ws, cx| ws
                    .composer_placeholder(cx)
                    .to_owned()),
                "Add anything the run should know"
            );
        }
    }
}

#[hegel::test(test_cases = 30)]
fn an_issue_opens_on_its_newest_run_or_on_its_composer(tc: TestCase) {
    let world = world(&tc);
    let mut app = TestAppContext::single();
    let (ws, mut cx, _) = open(&world, 1440., &mut app);
    for issue in &world.book.issues {
        check_issue_page(&world, &ws, issue, &mut cx);
    }
}

/// Start on the page of an issue with no run starts a run on that
/// issue, told to work on it when nothing is written.
#[gpui::test]
fn start_on_an_issue_with_no_run_starts_a_run_on_it(cx: &mut TestAppContext) {
    let world = World {
        book: IssueBook {
            columns: columns(),
            issues: vec![IssueHead {
                id: "is-ced7".into(),
                title: "Log malformed headers once per run".into(),
                column: "ready".into(),
                ..IssueHead::default()
            }],
            ..IssueBook::default()
        },
        runs: Vec::new(),
    };
    let (ws, mut cx, events) = open(&world, 1440., cx);
    check_issue_page(&world, &ws, &world.book.issues[0], &mut cx);
    let start = drawn(&mut cx)
        .into_iter()
        .find(|el| el.kind == "button" && el.text == "Start")
        .expect("Start");
    cx.simulate_click(start.bounds.center(), Modifiers::none());
    cx.run_until_parked();
    let started: Vec<(String, Option<String>)> = events
        .borrow()
        .iter()
        .filter_map(|event| match event {
            WorkspaceEvent::NewRun { prompt, issue, .. } => {
                Some((prompt.clone(), issue.clone()))
            }
            _ => None,
        })
        .collect();
    assert_eq!(
        started,
        vec![(
            "Work on is-ced7: Log malformed headers once per run.".to_owned(),
            Some("is-ced7".to_owned())
        )]
    );
}

/// The law of the board and the list under `filter`: every issue the
/// filter shows is drawn once, in its column, in the book's order, with
/// exactly the runs that name it; the list draws the same issues under
/// the row of their column, and no row for a column with none.
fn check_board_and_list(
    world: &World,
    ws: &Entity<Workspace>,
    filters: &BTreeSet<String>,
    cx: &mut VisualTestContext,
) {
    let route = |view| Route::Issues {
        view,
        column: None,
        filters: filters.clone(),
    };
    go(ws, route(IssuesView::Board), cx);
    for (column, _) in COLUMNS {
        let shown = world.shown_in(column, filters);
        let lane = at(cx, format!("issue-column:{column}"))
            .unwrap_or_else(|| panic!("the column {column}"));
        let mut above = top(lane);
        for issue in &shown {
            let card = at(cx, format!("issue-card:{}", issue.id))
                .unwrap_or_else(|| panic!("the card of {}", issue.id));
            assert!(
                lane.contains(&card.center()),
                "{} is in {column}",
                issue.id
            );
            assert!(above < top(card), "{} in the book's order", issue.id);
            above = top(card);
            assert_eq!(
                card_title(cx, card).as_deref(),
                Some(issue.title.as_str()),
                "the title on the card of {}",
                issue.id
            );
            let runs = world.runs_of(issue);
            for run in &world.runs {
                assert_eq!(
                    at(cx, format!("issue-run:{}:{}", issue.id, run.id))
                        .is_some(),
                    runs.contains(&run.id),
                    "{} on the card of {}",
                    run.id,
                    issue.id
                );
            }
            // With no run, a ready issue offers to start one.
            assert_eq!(
                at(cx, format!("issue-start:{}", issue.id)).is_some(),
                runs.is_empty() && column == COLUMNS[0].0,
                "Start a run on {}",
                issue.id
            );
        }
    }
    let hidden = world
        .book
        .issues
        .iter()
        .filter(|issue| !World::shows(issue, filters));
    for issue in hidden {
        assert!(
            at(cx, format!("issue-card:{}", issue.id)).is_none(),
            "{} is hidden under {filters:?}",
            issue.id
        );
    }
    go(ws, route(IssuesView::List), cx);
    let mut above = f32::MIN;
    for (column, _) in COLUMNS {
        let shown = world.shown_in(column, filters);
        let group = at(cx, format!("issue-group:{column}"));
        assert_eq!(group.is_some(), !shown.is_empty(), "the group {column}");
        let Some(group) = group else {
            continue;
        };
        assert!(above < top(group), "{column} after the column before");
        above = top(group);
        for issue in shown {
            let row = at(cx, format!("issue-row:{}", issue.id))
                .unwrap_or_else(|| panic!("the row of {}", issue.id));
            assert!(above < top(row), "{} in the book's order", issue.id);
            above = top(row);
        }
    }
    for issue in &world.book.issues {
        assert_eq!(
            at(cx, format!("issue-row:{}", issue.id)).is_some(),
            World::shows(issue, filters),
            "the row of {} under {filters:?}",
            issue.id
        );
    }
}

#[hegel::test(test_cases = 30)]
fn the_board_and_the_list_draw_every_shown_issue_once(tc: TestCase) {
    let world = world(&tc);
    let mut app = TestAppContext::single();
    let (ws, mut cx, _) = open(&world, 1440., &mut app);
    check_board_and_list(&world, &ws, &BTreeSet::new(), &mut cx);
}

#[hegel::test(test_cases = 30)]
fn a_filter_hides_what_lacks_its_tag_and_shows_what_it_alone_shows(
    tc: TestCase,
) {
    let world = world(&tc);
    let filters: BTreeSet<String> = FILTERS
        .iter()
        .filter(|_| tc.draw(gs::booleans()))
        .map(|f| (*f).to_owned())
        .collect();
    let mut app = TestAppContext::single();
    let (ws, mut cx, _) = open(&world, 1440., &mut app);
    check_board_and_list(&world, &ws, &filters, &mut cx);
}

/// Pinned: pressing filters combines them on desktop and phone,
/// pressing again removes each filter, and plugin pages (`Graph` /
/// `Beads`) hide inapplicable board filter pills.
#[gpui::test]
fn pressing_a_filter_narrows_the_board_and_pressing_it_again_widens_it(
    cx: &mut TestAppContext,
) {
    let issue = |n: usize, tags: &[&str], shown_by: Option<&str>| IssueHead {
        id: format!("is-{n}"),
        title: format!("Issue {n}"),
        column: "ready".into(),
        tags: tags.iter().map(|tag| (*tag).to_owned()).collect(),
        shown_by: shown_by.map(str::to_owned),
        ..IssueHead::default()
    };
    let world = World {
        book: IssueBook {
            columns: columns(),
            issues: vec![
                issue(0, &["bugs", "old"], None),
                issue(1, &["old"], None),
                issue(2, &["bugs", "old"], Some("old")),
            ],
            filters: vec![
                IssueFilter {
                    id: "bugs".into(),
                    label: "Bugs".into(),
                },
                IssueFilter {
                    id: "old".into(),
                    label: "All done".into(),
                },
            ],
            views: vec![heiko_ui_plugin::points::IssueView {
                label: "Graph".into(),
                link: Link::page("board"),
            }],
            ..IssueBook::default()
        },
        runs: Vec::new(),
    };
    let (ws, mut cx, _) = open(&world, 1440., cx);
    go(&ws, Route::board(), &mut cx);
    let cards = |cx: &mut VisualTestContext| -> Vec<bool> {
        (0..3)
            .map(|n| at(cx, format!("issue-card:is-{n}")).is_some())
            .collect()
    };
    assert_eq!(cards(&mut cx), [true, true, false]);
    let press = |filter: &str, cx: &mut VisualTestContext| {
        let pill =
            at(cx, format!("issue-filter:{filter}")).expect("the filter");
        cx.simulate_click(pill.center(), Modifiers::none());
        settle(cx);
    };
    press("bugs", &mut cx);
    assert_eq!(cards(&mut cx), [true, false, false]);
    // Combining `bugs` + `old` shows both open and old closed bugs,
    // while keeping non-bugs hidden.
    press("old", &mut cx);
    assert_eq!(cards(&mut cx), [true, false, true]);
    press("bugs", &mut cx);
    assert_eq!(cards(&mut cx), [true, true, true]);
    press("old", &mut cx);
    assert_eq!(cards(&mut cx), [true, true, false]);
    assert_eq!(
        ws.read_with(&cx, |ws, _| ws.route().clone()),
        Route::board()
    );

    // Plugin views (`Graph` / `Beads`) hide board filter pills.
    go(
        &ws,
        Route::Issues {
            view: IssuesView::Page(0),
            column: None,
            filters: BTreeSet::new(),
        },
        &mut cx,
    );
    assert!(at(&mut cx, "issue-filter:bugs".into()).is_none());

    // Phone board renders its own filter pill bar and combines filters.
    cx.simulate_resize(size(px(390.), px(844.)));
    go(&ws, Route::board(), &mut cx);
    assert_eq!(cards(&mut cx), [true, true, false]);
    press("bugs", &mut cx);
    assert_eq!(cards(&mut cx), [true, false, false]);
    press("old", &mut cx);
    assert_eq!(cards(&mut cx), [true, false, true]);
}

/// The moves the end of `run`'s chat shows: those of its issue that go
/// to another column, proposed by it, by no run, or by one not here.
fn moves_at<'a>(world: &'a World, run: &RunView) -> Vec<&'a ProposedMove> {
    let Some(head) = run
        .issue
        .as_deref()
        .and_then(|issue| world.book.issue(issue))
    else {
        return Vec::new();
    };
    world
        .book
        .moves
        .iter()
        .filter(|proposed| proposed.issue == head.id)
        .filter(|proposed| proposed.to != head.column)
        .filter(|proposed| match &proposed.run {
            Some(by) => {
                *by == run.id || !world.runs.iter().any(|run| run.id == *by)
            }
            None => true,
        })
        .collect()
}

#[hegel::test(test_cases = 30)]
fn a_proposed_move_is_answered_with_the_plugins_action_once(tc: TestCase) {
    let world = world(&tc);
    let mut app = TestAppContext::single();
    let (ws, mut cx, events) = open(&world, 1440., &mut app);
    for run in &world.runs {
        go(&ws, Route::Run(run.id.clone()), &mut cx);
        let shown = moves_at(&world, run);
        for proposed in &world.book.moves {
            assert_eq!(
                at(&mut cx, format!("move:{}", proposed.id)).is_some(),
                shown.iter().any(|shown| shown.id == proposed.id),
                "the move {} at the end of {}",
                proposed.id,
                run.id
            );
        }
        for proposed in shown {
            for (which, answer) in
                [("confirm", &proposed.confirm), ("refuse", &proposed.refuse)]
            {
                events.borrow_mut().clear();
                let button =
                    at(&mut cx, format!("move-{which}:{}", proposed.id))
                        .expect("the answer");
                cx.simulate_click(button.center(), Modifiers::none());
                settle(&mut cx);
                assert_eq!(
                    actions(&events),
                    vec![json!({
                        "action": answer.action,
                        "args": answer.args,
                        "project": PROJECT,
                    })],
                    "{which} of {}",
                    proposed.id
                );
            }
        }
    }
}

/// Pinned: a move to the column the issue is in already is not drawn,
/// and one to another column is, with its two answers.
#[gpui::test]
fn a_move_to_where_the_issue_is_draws_nothing(cx: &mut TestAppContext) {
    let proposed = |n: usize, to: &str| ProposedMove {
        id: format!("mv-{n}"),
        issue: "is-0".into(),
        run: Some(id("run-0")),
        to: to.into(),
        title: "Landed in heiko-agent".into(),
        confirm: MoveAnswer {
            label: "Move to Done".into(),
            action: "confirm".into(),
            args: json!({ "move": n }),
        },
        refuse: MoveAnswer {
            label: "Leave in In review".into(),
            action: "refuse".into(),
            args: json!({ "move": n }),
        },
        ..ProposedMove::default()
    };
    let world = World {
        book: IssueBook {
            columns: columns(),
            issues: vec![IssueHead {
                id: "is-0".into(),
                column: "in_review".into(),
                ..IssueHead::default()
            }],
            moves: vec![proposed(0, "in_review"), proposed(1, "done")],
            ..IssueBook::default()
        },
        runs: vec![
            RunView::new(id("run-0"), "run 0", "coder", "m")
                .in_repo(PROJECT)
                .on_issue("is-0"),
        ],
    };
    let (ws, mut cx, events) = open(&world, 1440., cx);
    go(&ws, Route::Run(id("run-0")), &mut cx);
    assert!(at(&mut cx, "move:mv-0".into()).is_none());
    assert!(at(&mut cx, "move:mv-1".into()).is_some());
    let confirm = at(&mut cx, "move-confirm:mv-1".into()).unwrap();
    cx.simulate_click(confirm.center(), Modifiers::none());
    settle(&mut cx);
    assert_eq!(
        actions(&events),
        vec![json!({
            "action": "confirm",
            "args": { "move": 1 },
            "project": PROJECT,
        })]
    );
}

/// The number beside Issues in the sidebar counts the issues that are
/// ready to pick up: those of the book's first column. The row opens
/// the board.
#[hegel::test(test_cases = 30)]
fn the_sidebar_counts_the_issues_that_are_ready(tc: TestCase) {
    let world = world(&tc);
    let mut app = TestAppContext::single();
    let (ws, mut cx, _) = open(&world, 1440., &mut app);
    let ready = world
        .book
        .issues
        .iter()
        .filter(|issue| issue.column == COLUMNS[0].0)
        .count();
    let row = at(&mut cx, "nav-issues".into()).expect("the Issues row");
    let counts: Vec<String> = drawn(&mut cx)
        .into_iter()
        .filter(|el| el.kind == "count" && row.contains(&el.bounds.center()))
        .map(|el| el.text)
        .collect();
    if ready == 0 {
        assert!(counts.is_empty(), "none ready is no count: {counts:?}");
    } else {
        assert_eq!(counts, vec![ready.to_string()]);
    }
    cx.simulate_click(row.center(), Modifiers::none());
    settle(&mut cx);
    assert_eq!(
        ws.read_with(&cx, |ws, _| ws.route().clone()),
        Route::board()
    );
}

/// With no plugin keeping issues, every screen still draws: a run shows
/// its own title and no tab, the new run's sentence names no issue, and
/// the issues' screens say there are none.
#[hegel::test(test_cases = 20)]
fn with_no_book_every_screen_still_draws(tc: TestCase) {
    let mut world = world(&tc);
    world.book = IssueBook::default();
    let width = tc.draw(gs::integers::<u16>().min_value(320).max_value(1440));
    let mut app = TestAppContext::single();
    *BOOK.lock().unwrap() = None;
    let (ws, mut cx, _) =
        open_with(world.runs.clone(), f32::from(width), &mut app);
    for run in &world.runs {
        check_run_page(&world, &ws, run, &mut cx);
        assert_eq!(problems(&mut cx, f32::from(width)), Vec::<String>::new());
    }
    for route in [
        Route::board(),
        Route::issue("is-0"),
        Route::NewRun,
        Route::inbox(),
    ] {
        // An issue some run names opens on that run, book or no book.
        go(&ws, route.clone(), &mut cx);
        assert!(at(&mut cx, "new-run-issue".into()).is_none());
        assert!(at(&mut cx, "nav-issues".into()).is_none());
        assert_eq!(
            problems(&mut cx, f32::from(width)),
            Vec::<String>::new(),
            "{route:?} at {width}"
        );
    }
}

/// A phone's window, drawing what the computer builds.
fn phone(
    computer: &Entity<Workspace>,
    cx: &mut TestAppContext,
) -> (Entity<Workspace>, VisualTestContext, Events) {
    let window = cx.add_window(|window, cx| {
        let mut ws =
            Workspace::new("phone", Vec::new(), Catalog::default(), window, cx);
        ws.draw_remote_views();
        ws
    });
    let workspace = window.root(cx).unwrap();
    let events = Events::default();
    let seen = events.clone();
    cx.update(|cx| {
        cx.subscribe(&workspace, move |_, event: &WorkspaceEvent, _| {
            seen.borrow_mut().push(event.clone())
        })
        .detach()
    });
    let synced = computer.read_with(cx, |ws, _| ws.synced());
    let mut cx = VisualTestContext::from_window(window.into(), cx);
    cx.simulate_resize(size(px(390.), px(2400.)));
    workspace.update(&mut cx, |ws, cx| {
        ws.apply(HostUpdate::Snapshot(Box::new(synced)), cx)
    });
    cx.run_until_parked();
    (workspace, cx, events)
}

/// Draws the phone until the computer has answered every view it asks
/// for.
fn answer(
    computer: &Entity<Workspace>,
    computer_cx: &mut VisualTestContext,
    phone: &Entity<Workspace>,
    cx: &mut VisualTestContext,
    events: &Events,
) {
    for _ in 0..8 {
        settle(cx);
        let asked: Vec<_> = events
            .borrow_mut()
            .drain(..)
            .filter_map(|event| match event {
                WorkspaceEvent::AskViews(keys) => Some(keys),
                _ => None,
            })
            .flatten()
            .collect();
        if asked.is_empty() {
            break;
        }
        let views =
            computer.update(computer_cx, |ws, _| ws.ask_views("phone", asked));
        phone.update(cx, |ws, cx| ws.apply(views, cx));
    }
    settle(cx);
}

/// A phone draws the board the computer built: a column at a time, the
/// same issues in each, and the same head and tabs on a run. Every
/// column, then any columns in any order: the open one's tab is in
/// view, though the row of five is wider than the phone.
#[hegel::test(test_cases = 20)]
fn a_phone_draws_the_board_and_the_head_the_computer_built(tc: TestCase) {
    let world = world(&tc);
    let mut app = TestAppContext::single();
    let (computer, mut computer_cx, _) = open(&world, 1440., &mut app);
    let (phone, mut cx, events) = phone(&computer, &mut app);
    let ids: Vec<&str> = COLUMNS.iter().map(|(id, _)| *id).collect();
    let more = tc.draw(gs::vecs(gs::sampled_from(ids.clone())).max_size(6));
    for column in ids.into_iter().chain(more) {
        phone.update(&mut cx, |ws, cx| {
            ws.show_issues(
                IssuesView::Board,
                Some(column.into()),
                BTreeSet::new(),
                cx,
            )
        });
        answer(&computer, &mut computer_cx, &phone, &mut cx, &events);
        let shown: Vec<&str> = world
            .shown_in(column, &BTreeSet::new())
            .into_iter()
            .map(|issue| issue.id.as_str())
            .collect();
        let mut above = f32::MIN;
        for issue in &world.book.issues {
            let card = at(&mut cx, format!("issue-card:{}", issue.id));
            assert_eq!(
                card.is_some(),
                shown.contains(&issue.id.as_str()),
                "{} in {column} on the phone",
                issue.id
            );
            if let Some(card) = card {
                assert!(above < top(card), "{} in order", issue.id);
                above = top(card);
            }
        }
        // Every column is a tab, with its count; the open one is in
        // view.
        for (other, _) in COLUMNS {
            assert!(at(&mut cx, format!("issue-column:{other}")).is_some());
        }
        let tab = at(&mut cx, format!("issue-column:{column}")).unwrap();
        assert!(
            left(tab) >= 0. && f32::from(tab.right()) <= 390.,
            "the tab of {column} at {tab:?}"
        );
        assert_eq!(problems(&mut cx, 390.), Vec::<String>::new());
    }
    for run in &world.runs {
        phone.update(&mut cx, |ws, cx| {
            ws.navigate(Route::Run(run.id.clone()), cx)
        });
        answer(&computer, &mut computer_cx, &phone, &mut cx, &events);
        check_run_page(&world, &phone, run, &mut cx);
        assert_eq!(problems(&mut cx, 390.), Vec::<String>::new());
    }
}

/// A new run is for the issue its sentence names: Start asks the host
/// for a run on it, or on none, the sentence reading "no issue"; "Save
/// for later" asks the plugin to keep what is written, and starts no
/// run.
#[hegel::test(test_cases = 30)]
fn start_names_the_picked_issue_and_save_for_later_starts_no_run(tc: TestCase) {
    let world = world(&tc);
    let ready: Vec<String> = world
        .shown_in(COLUMNS[0].0, &BTreeSet::new())
        .into_iter()
        .map(|issue| issue.id.clone())
        .collect();
    let picked = if ready.is_empty() {
        None
    } else {
        tc.draw(gs::optional(gs::sampled_from(ready.clone())))
    };
    let save = tc.draw(gs::booleans());
    let mut app = TestAppContext::single();
    let (ws, mut cx, events) = open(&world, 1440., &mut app);
    go(&ws, Route::NewRun, &mut cx);
    // The word opens the issues to pick up; one of them names it.
    let word = at(&mut cx, "new-run-issue".into()).expect("the issue's word");
    cx.simulate_click(word.center(), Modifiers::none());
    settle(&mut cx);
    for issue in &ready {
        assert!(at(&mut cx, format!("new-run-for:{issue}")).is_some());
    }
    let row = match &picked {
        Some(issue) => format!("new-run-for:{issue}"),
        None => "new-run-for-none".to_owned(),
    };
    let row = at(&mut cx, row).expect("the row to pick");
    cx.simulate_click(row.center(), Modifiers::none());
    settle(&mut cx);
    assert_eq!(ws.read_with(&cx, |ws, _| ws.new_run_issue()), picked);
    // The word says the issue picked, or that there is none: a new run
    // is no new issue (ADR 0075).
    let said = picked.clone().unwrap_or_else(|| "no issue".to_owned());
    assert!(
        drawn(&mut cx).iter().any(|el| el.text == said),
        "the sentence names {said}"
    );
    // The list under the composer is the ready issues, in order.
    let mut above = f32::MIN;
    for issue in &ready {
        let row = at(&mut cx, format!("ready-row:{issue}")).expect("its row");
        assert!(above < top(row));
        above = top(row);
    }
    ws.update(&mut cx, |ws, cx| ws.set_composer("Add jitter", cx));
    settle(&mut cx);
    events.borrow_mut().clear();
    let label = if save { "Save for later" } else { "Start" };
    let button = drawn(&mut cx)
        .into_iter()
        .find(|el| el.kind == "button" && el.text == label)
        .expect("the button");
    cx.simulate_click(button.bounds.center(), Modifiers::none());
    settle(&mut cx);
    let started: Vec<(String, Option<String>)> = events
        .borrow()
        .iter()
        .filter_map(|event| match event {
            WorkspaceEvent::NewRun { prompt, issue, .. } => {
                Some((prompt.clone(), issue.clone()))
            }
            _ => None,
        })
        .collect();
    if save {
        assert_eq!(started, Vec::new());
        assert_eq!(
            actions(&events),
            vec![json!({
                "action": "save",
                "args": { "text": "Add jitter" },
                "project": PROJECT,
            })]
        );
        assert_eq!(ws.read_with(&cx, |ws, cx| ws.composer_text(cx).len()), 0);
    } else {
        assert_eq!(started, vec![("Add jitter".to_owned(), picked)]);
        assert_eq!(actions(&events), Vec::<serde_json::Value>::new());
    }
}

/// The board, the list, an issue on a run, an issue with no run and the
/// new run's screen draw at any width, from a small phone's to a wide
/// desktop's, with no piece of zero size and none outside the window.
#[hegel::test(test_cases = 40)]
fn the_screens_of_issues_draw_at_any_width(tc: TestCase) {
    let world = world(&tc);
    let width = f32::from(
        tc.draw(gs::integers::<u16>().min_value(320).max_value(1440)),
    );
    let mut app = TestAppContext::single();
    let (ws, mut cx, _) = open(&world, width, &mut app);
    check_widths(&world, &ws, width, &mut cx);
}

fn check_widths(
    world: &World,
    ws: &Entity<Workspace>,
    width: f32,
    cx: &mut VisualTestContext,
) {
    let mut routes = vec![
        Route::board(),
        Route::Issues {
            view: IssuesView::List,
            column: None,
            filters: BTreeSet::new(),
        },
        Route::NewRun,
    ];
    routes.extend(COLUMNS.iter().map(|(column, _)| Route::Issues {
        view: IssuesView::Board,
        column: Some((*column).into()),
        filters: BTreeSet::new(),
    }));
    routes.extend(
        world
            .book
            .issues
            .iter()
            .map(|issue| Route::issue(issue.id.clone())),
    );
    routes.extend(world.runs.iter().map(|run| Route::Run(run.id.clone())));
    for route in routes {
        go(ws, route.clone(), cx);
        assert_eq!(
            problems(cx, width),
            Vec::<String>::new(),
            "{route:?} at {width}"
        );
    }
}

/// Pinned: the widths where the layout changes, with a title, an id and
/// a run's name too long for any of them, in every column.
#[gpui::test]
fn the_screens_of_issues_draw_where_the_layout_changes(
    cx: &mut TestAppContext,
) {
    let long = "A title that goes on and on, far past what a card holds ";
    let issues = COLUMNS
        .iter()
        .enumerate()
        .flat_map(|(n, (column, _))| {
            [
                IssueHead {
                    id: format!("is-{n}"),
                    title: long.repeat(3),
                    description: long.repeat(6),
                    column: (*column).into(),
                    priority: "P1".into(),
                    runs: vec![id(&format!("run-{n}"))],
                    waits_on: vec![IssueRef {
                        id: "is-0".into(),
                        title: long.into(),
                    }],
                    blocks: vec![IssueRef {
                        id: "is-1".into(),
                        title: long.into(),
                    }],
                    ..IssueHead::default()
                },
                IssueHead {
                    id: format!("is-a-very-long-identifier-{n}"),
                    title: "Short".into(),
                    column: (*column).into(),
                    maker: IssueMaker::Agent,
                    made_in: Some(id("run-0")),
                    waits_on: vec![IssueRef {
                        id: "is-0".into(),
                        title: long.into(),
                    }],
                    ..IssueHead::default()
                },
            ]
        })
        .collect();
    let world = World {
        book: IssueBook {
            columns: columns(),
            issues,
            moves: vec![ProposedMove {
                id: "mv-0".into(),
                issue: "is-1".into(),
                run: None,
                to: "done".into(),
                title: long.repeat(2),
                confirm: MoveAnswer {
                    label: "Move to Done".into(),
                    action: "confirm".into(),
                    args: json!({}),
                },
                refuse: MoveAnswer {
                    label: "Leave in In progress".into(),
                    action: "refuse".into(),
                    args: json!({}),
                },
                ..ProposedMove::default()
            }],
            filters: FILTERS
                .iter()
                .map(|filter| IssueFilter {
                    id: (*filter).into(),
                    label: format!("A long filter {filter}"),
                })
                .collect(),
            views: Vec::new(),
            save: Some("save".into()),
            link_github: None,
        },
        runs: (0..5)
            .flat_map(|n| {
                [
                    RunView::new(
                        id(&format!("run-{n}")),
                        format!("a-run-with-a-long-name-{n}"),
                        "coder",
                        "gpt-5.5",
                    )
                    .in_repo(PROJECT)
                    .on_issue(format!("is-{n}")),
                    RunView::new(
                        id(&format!("fork-{n}")),
                        format!("fork of a run with a long name {n}"),
                        "coder",
                        "gpt-5.5",
                    )
                    .in_repo(PROJECT)
                    .on_issue(format!("is-{n}")),
                ]
            })
            .collect(),
    };
    install(cx);
    for width in [320., 390., 719., 720., 900., 1099., 1100., 1440.] {
        let (ws, mut cx, _) = open(&world, width, cx);
        check_widths(&world, &ws, width, &mut cx);
    }
}

/// One issue the person made, in progress, with the run `run-0` on it:
/// turn 3 of 20, 21k of a 272k window, after one message of the
/// person's; and one issue the agent made, with no run.
fn one_issue() -> World {
    let mut run = RunView::new(id("run-0"), "retry-after", "coder", "gpt-5.5")
        .in_repo(PROJECT)
        .on_issue("is-0");
    run.turn = 3;
    run.limits.max_turns = Some(20);
    run.context.used = 21_000;
    run.context.window = Some(272_000);
    run.push_user("Honor it, and add tests.");
    World {
        book: IssueBook {
            columns: columns(),
            issues: vec![
                IssueHead {
                    id: "is-0".into(),
                    title: "Honor Retry-After".into(),
                    column: "in_progress".into(),
                    priority: "P1".into(),
                    maker: IssueMaker::Person,
                    created: Some(1_700_000_000),
                    runs: vec![id("run-0")],
                    ..IssueHead::default()
                },
                IssueHead {
                    id: "is-1".into(),
                    title: "Jitter".into(),
                    column: "in_progress".into(),
                    maker: IssueMaker::Agent,
                    ..IssueHead::default()
                },
            ],
            ..IssueBook::default()
        },
        runs: vec![run],
    }
}

/// A catalog of the project's one repository, signed in to the forge.
fn signed_in() -> Catalog {
    Catalog {
        repos: vec![Repo::new(PROJECT, "")],
        pull_requests: true,
        ..catalog()
    }
}

/// The labels of the buttons drawn last.
fn buttons(cx: &mut VisualTestContext) -> Vec<String> {
    drawn(cx)
        .into_iter()
        .filter(|el| el.kind == "button")
        .map(|el| el.text)
        .collect()
}

fn click(cx: &mut VisualTestContext, selector: &str) {
    let bounds = at(cx, selector.to_owned())
        .unwrap_or_else(|| panic!("{selector} is drawn"));
    cx.simulate_click(bounds.center(), Modifiers::none());
    settle(cx);
}

/// Which of `selectors` are drawn.
fn shown(
    cx: &mut VisualTestContext,
    selectors: &[&'static str],
) -> Vec<&'static str> {
    selectors
        .iter()
        .copied()
        .filter(|selector| at(cx, (*selector).to_owned()).is_some())
        .collect()
}

/// Every group and pinned row an issue's or a run's panel can draw.
const PANEL: [&str; 13] = [
    "panel-back",
    "panel-group:issue",
    "panel-group:standing",
    "panel-group:repositories",
    "panel-group:this-run",
    "panel-context",
    "panel-group:context",
    "panel-group:run",
    "panel-group:limits",
    "panel-group:plan",
    "panel-group:forks",
    "panel-details",
    "panel-events",
];

/// The person's initial is the first letter or digit of their name, in
/// upper case; with no name it is Y, for "you".
#[test]
fn the_persons_initial_is_their_names_first_letter() {
    for (person, letter) in [
        ("cfcosta", "C"),
        ("C", "C"),
        ("ada lovelace", "A"),
        ("_\u{e9}mile", "\u{c9}"),
        ("7of9", "7"),
        ("", "Y"),
        ("--", "Y"),
    ] {
        let catalog = Catalog {
            person: person.into(),
            ..Catalog::default()
        };
        assert_eq!(catalog.person_initial(), letter, "{person:?}");
    }
}

/// The catalog carries the person's name to a phone, and one that says
/// none still reads: its person has no name.
#[test]
fn the_catalog_travels_with_the_person_and_reads_without_one() {
    let catalog = Catalog {
        person: "cfcosta".into(),
        ..catalog()
    };
    let mut wire = serde_json::to_value(&catalog).unwrap();
    assert_eq!(wire["person"], json!("cfcosta"));
    let back: Catalog = serde_json::from_value(wire.clone()).unwrap();
    assert_eq!(back, catalog);
    wire.as_object_mut().unwrap().remove("person");
    let bare: Catalog = serde_json::from_value(wire).unwrap();
    assert_eq!(bare.person, "");
    assert_eq!(bare.person_initial(), "Y");
}

/// The mark of an issue the person made is the person's initial, on
/// the board, in the list and in the issue's panel, and so is their
/// avatar on what they wrote in the chat; the agent's issue has the
/// agent's mark whoever the person is.
#[gpui::test]
fn the_maker_mark_and_the_avatar_are_the_persons_initial(
    cx: &mut TestAppContext,
) {
    let world = one_issue();
    for (person, letter) in [("cfcosta", "C"), ("ada", "A"), ("", "Y")] {
        *BOOK.lock().unwrap() = Some(world.book.clone());
        let catalog = Catalog {
            person: person.into(),
            ..catalog()
        };
        let (ws, mut cx, _) = open_in(world.runs.clone(), catalog, 1440., cx);
        for view in [IssuesView::Board, IssuesView::List] {
            go(
                &ws,
                Route::Issues {
                    view,
                    column: None,
                    filters: BTreeSet::new(),
                },
                &mut cx,
            );
            assert!(
                at(&mut cx, format!("issue-maker:is-0:{letter}")).is_some(),
                "{person:?} on {view:?}"
            );
            assert!(
                at(&mut cx, "issue-maker:is-1:agent".into()).is_some(),
                "the agent's on {view:?}"
            );
        }
        go(&ws, Route::Run(id("run-0")), &mut cx);
        assert!(
            at(&mut cx, format!("issue-made-by:{letter}")).is_some(),
            "{person:?} in the panel"
        );
        assert!(
            at(&mut cx, format!("you:{letter}")).is_some(),
            "{person:?} in the chat"
        );
    }
}

/// An issue's panel shows what the `issue` board shows, in its order:
/// the issue, the run's repositories, and "This run" with how full its
/// context is. Its top bar has no Details. The rest of the run is the
/// panel's second view, behind its Details row, with the event log's
/// row; the way back returns to the first.
#[gpui::test]
fn an_issues_panel_shows_what_the_board_does_and_details_hold_the_rest(
    cx: &mut TestAppContext,
) {
    let world = one_issue();
    *BOOK.lock().unwrap() = Some(world.book.clone());
    let (ws, mut cx, _) = open_in(world.runs.clone(), signed_in(), 1440., cx);
    go(&ws, Route::Run(id("run-0")), &mut cx);
    let first = [
        "panel-group:issue",
        "panel-group:repositories",
        "panel-group:this-run",
        "panel-context",
        "panel-details",
    ];
    assert_eq!(shown(&mut cx, &PANEL), first);
    let tops: Vec<f32> = first[..3]
        .iter()
        .map(|selector| top(at(&mut cx, (*selector).to_owned()).unwrap()))
        .collect();
    assert!(tops[0] < tops[1] && tops[1] < tops[2], "{tops:?}");
    // How full the context is closes "This run".
    let this_run = at(&mut cx, "panel-group:this-run".into()).unwrap();
    let context = at(&mut cx, "panel-context".into()).unwrap();
    assert_eq!(this_run.bottom(), context.bottom());
    let bar = buttons(&mut cx);
    assert!(!bar.iter().any(|label| label == "Details"), "{bar:?}");
    assert!(
        !bar.iter().any(|label| label.starts_with("Push")),
        "{bar:?}"
    );
    assert!(
        bar.iter().any(|label| label == "New run on this issue"),
        "{bar:?}"
    );

    click(&mut cx, "panel-details");
    assert_eq!(
        shown(&mut cx, &PANEL),
        [
            "panel-back",
            "panel-group:context",
            "panel-group:run",
            "panel-group:limits",
            "panel-events",
        ]
    );
    assert_eq!(problems(&mut cx, 1440.), Vec::<String>::new());

    click(&mut cx, "panel-back");
    assert_eq!(shown(&mut cx, &PANEL), first);
    assert_eq!(problems(&mut cx, 1440.), Vec::<String>::new());
}

/// A run whose issue no plugin keeps has its panel in one, as the
/// `tool-states` board draws it: where it stands, its repositories, its
/// context and its limits, over Details (what plugins add) and the
/// event log's row, with Details in its top bar.
#[gpui::test]
fn a_run_with_no_kept_issue_keeps_its_one_panel_and_its_bar(
    cx: &mut TestAppContext,
) {
    let world = one_issue();
    *BOOK.lock().unwrap() = None;
    let (ws, mut cx, _) = open_in(world.runs.clone(), signed_in(), 1440., cx);
    go(&ws, Route::Run(id("run-0")), &mut cx);
    assert_eq!(
        shown(&mut cx, &PANEL),
        [
            "panel-group:standing",
            "panel-group:repositories",
            "panel-context",
            "panel-group:context",
            "panel-group:limits",
            "panel-details",
            "panel-events",
        ]
    );
    let bar = buttons(&mut cx);
    assert!(bar.iter().any(|label| label == "Details"), "{bar:?}");
    assert!(
        !bar.iter().any(|label| label.starts_with("Push")),
        "{bar:?}"
    );
}

/// The groups plugins add to a run's panel, and its plugins, as the
/// panel can draw them: by their place among the drawn.
const ADDED: [&str; 9] = [
    "panel-group:plugin:0",
    "panel-group:plugin:1",
    "panel-group:plugin:2",
    "panel-group:plugin:3",
    "panel-group:plugin:4",
    "panel-group:plugin:5",
    "panel-group:plugin:6",
    "panel-group:plugin:7",
    "panel-group:plugins",
];

/// A run's panel (the `tool-states` board): for any run with no
/// kept issue, whether a plugin adds to it or not, at a desktop's
/// width or a narrow one, after any taps on Details and back. Its
/// first view holds the run's own groups and nothing plugins add;
/// Details is there when plugins add something, and its second view
/// holds all they add (the tracker's note too), under the way back and
/// over the event log's row. Nothing is lost: what the second view
/// holds is all a plugin adds, and back returns to the first view.
#[hegel::test(test_cases = 30)]
fn a_runs_panel_keeps_what_plugins_add_behind_details(tc: TestCase) {
    let world = one_issue();
    *BOOK.lock().unwrap() = None;
    let note = tc.draw(gs::booleans());
    *PANEL_NOTE.lock().unwrap() = note;
    let width = tc.draw(gs::sampled_from(vec![1440., 1100.]));
    let mut app = TestAppContext::single();
    let (ws, mut cx, _) =
        open_in(world.runs.clone(), signed_in(), width, &mut app);
    go(&ws, Route::Run(id("run-0")), &mut cx);
    let first = shown(&mut cx, &PANEL);
    let added_first = shown(&mut cx, &ADDED);
    assert!(added_first.is_empty(), "{added_first:?} in the first view");
    assert!(first.contains(&"panel-group:standing"), "{first:?}");
    assert!(!first.contains(&"panel-back"), "{first:?}");
    let details = first.contains(&"panel-details");
    if note {
        assert!(details, "{first:?}");
    }
    let taps = tc.draw(gs::integers::<usize>().max_value(4));
    let mut seen: Option<Vec<&str>> = None;
    for _ in 0..taps {
        if !details {
            break;
        }
        let back = at(&mut cx, "panel-back".into()).is_some();
        click(&mut cx, if back { "panel-back" } else { "panel-details" });
        let panel = shown(&mut cx, &PANEL);
        let added = shown(&mut cx, &ADDED);
        if back {
            assert_eq!(panel, first);
            assert!(added.is_empty(), "{added:?}");
        } else {
            assert_eq!(panel, ["panel-back", "panel-events"]);
            assert!(!added.is_empty());
            if note {
                assert!(added.contains(&"panel-group:plugin:0"), "{added:?}");
            }
            // The second view holds the same each time.
            if let Some(seen) = &seen {
                assert_eq!(&added, seen);
            }
            seen = Some(added);
        }
        assert_eq!(problems(&mut cx, width), Vec::<String>::new());
    }
}

/// On a phone the five columns are one row of tabs that scrolls
/// sideways (`.ptabs`): all on one line, the last past the phone's
/// side, and no layout law broken.
#[gpui::test]
fn a_phones_column_tabs_are_one_row_that_scrolls_sideways(
    cx: &mut TestAppContext,
) {
    let world = one_issue();
    let (ws, mut cx, _) = open(&world, 390., cx);
    go(&ws, Route::board(), &mut cx);
    let tabs: Vec<Bounds<Pixels>> = COLUMNS
        .iter()
        .map(|(column, _)| {
            at(&mut cx, format!("issue-column:{column}"))
                .unwrap_or_else(|| panic!("the tab of {column}"))
        })
        .collect();
    for pair in tabs.windows(2) {
        assert_eq!(top(pair[0]), top(pair[1]), "one row: {tabs:?}");
        assert!(left(pair[1]) >= left(pair[0]) + 1., "in order: {tabs:?}");
    }
    let end: f32 = tabs[4].right().into();
    assert!(end > 390., "five tabs fit a phone: {tabs:?}");
    assert_eq!(problems(&mut cx, 390.), Vec::<String>::new());
}

/// A run that only investigates, `run-0`, on no issue, beside `run-1`
/// on `is-0`. The main chat of the project, `main`, works on no issue.
fn investigating() -> World {
    let asked = "Hey, I want you to do an audit of the last 24h of changes.";
    let mut run =
        RunView::new(id("run-0"), "last-day-audit", "coder", "gpt-5.5")
            .in_repo(PROJECT);
    run.push_user(asked);
    let on = RunView::new(id("run-1"), "retry-after", "coder", "gpt-5.5")
        .in_repo(PROJECT)
        .on_issue("is-0");
    let mut main =
        RunView::new(id("main"), "main", "coder", "gpt-5.5").in_repo(PROJECT);
    main.push_user(asked);
    World {
        book: IssueBook {
            columns: columns(),
            issues: vec![IssueHead {
                id: "is-0".into(),
                title: "Honor Retry-After".into(),
                column: "in_progress".into(),
                priority: "P2".into(),
                runs: vec![id("run-1")],
                ..IssueHead::default()
            }],
            ..IssueBook::default()
        },
        runs: vec![run, on, main],
    }
}

/// A catalog whose repository has `main` for its main chat.
fn with_main() -> Catalog {
    Catalog {
        repos: vec![Repo {
            ..Repo::new(PROJECT, "")
        }],
        ..catalog()
    }
}

/// A run that only investigates has no issue (ADR 0075): it opens as
/// its own page, under no issue's head and with no tab, and is on no
/// card, at the desktop's size and a phone's.
#[gpui::test]
fn a_run_with_no_issue_opens_as_its_own_page_and_is_on_no_card(
    cx: &mut TestAppContext,
) {
    let world = investigating();
    for width in [1440., 390.] {
        *BOOK.lock().unwrap() = Some(world.book.clone());
        let (ws, mut cx, _) =
            open_in(world.runs.clone(), with_main(), width, cx);
        check_run_page(&world, &ws, &world.runs[0], &mut cx);
        assert_eq!(
            ws.read_with(&cx, |ws, _| ws.route().clone()),
            Route::Run(id("run-0"))
        );
        assert!(at(&mut cx, "issue-tab:run-0".into()).is_none());
        assert_eq!(problems(&mut cx, width), Vec::<String>::new());
        go(&ws, Route::board(), &mut cx);
        assert!(at(&mut cx, "issue-card:is-0".into()).is_some());
        assert!(at(&mut cx, "issue-run:is-0:run-0".into()).is_none());
        assert_eq!(problems(&mut cx, width), Vec::<String>::new());
    }
}

/// The run `run` says its issue, `issue`, as the run reports it once
/// its agent opened it ([`heiko_ui_plugin::IssueRecord`]).
fn issue_said(run: &RunId, issue: &str) -> HostUpdate {
    HostUpdate::Event(heiko_agent::event::RunEvent::PluginReport {
        run: run.clone(),
        plugin: heiko_ui_plugin::HOST_RECORD.into(),
        body: json!({ "issue": issue }),
    })
}

/// A run on no issue whose agent opens one, or joins one the book has,
/// mid-run (ADR 0075): before, it is its own page and on no card; once
/// the run says its issue and the book lists it there, its page is that
/// issue's, on that run's tab, on the computer and on a phone that
/// draws what the computer built.
#[hegel::test(test_cases = 20)]
fn an_issue_a_run_opens_makes_its_page_the_issues_on_the_computer_and_a_phone(
    tc: TestCase,
) {
    let mut world = world(&tc);
    let run = id("run-open");
    world.runs.insert(
        0,
        RunView::new(run.clone(), "investigating", "coder", "gpt-5.5")
            .in_repo(PROJECT),
    );
    let mut app = TestAppContext::single();
    let (computer, mut computer_cx, _) = open(&world, 1440., &mut app);
    let (phone, mut cx, events) = phone(&computer, &mut app);
    check_run_page(&world, &computer, &world.runs[0], &mut computer_cx);
    phone.update(&mut cx, |ws, cx| ws.navigate(Route::Run(run.clone()), cx));
    answer(&computer, &mut computer_cx, &phone, &mut cx, &events);
    check_run_page(&world, &phone, &world.runs[0], &mut cx);
    // Its agent opens a new issue, or joins one the book lists.
    let joins = !world.book.issues.is_empty() && tc.draw(gs::booleans());
    let issue = if joins {
        let at = tc.draw(
            gs::integers::<usize>().max_value(world.book.issues.len() - 1),
        );
        let head = &mut world.book.issues[at];
        head.runs.push(run.clone());
        head.id.clone()
    } else {
        world.book.issues.push(IssueHead {
            id: "is-opened".into(),
            title: "What the run found".into(),
            column: "in_progress".into(),
            priority: "P2".into(),
            maker: IssueMaker::Agent,
            made_in: Some(run.clone()),
            runs: vec![run.clone()],
            ..IssueHead::default()
        });
        "is-opened".to_owned()
    };
    world.runs[0].issue = Some(issue.clone());
    *BOOK.lock().unwrap() = Some(world.book.clone());
    for (ws, cx) in [(&computer, &mut computer_cx), (&phone, &mut cx)] {
        ws.update(cx, |ws, cx| {
            ws.apply(issue_said(&run, &issue), cx);
            ws.apply(HostUpdate::catalog(catalog()), cx);
        });
    }
    check_run_page(&world, &computer, &world.runs[0], &mut computer_cx);
    phone.update(&mut cx, |ws, cx| ws.navigate(Route::Run(run.clone()), cx));
    answer(&computer, &mut computer_cx, &phone, &mut cx, &events);
    check_run_page(&world, &phone, &world.runs[0], &mut cx);
    for (ws, cx) in [(&computer, &mut computer_cx), (&phone, &mut cx)] {
        let said =
            ws.read_with(cx, |ws, _| ws.run(&run).map(|r| r.issue.clone()));
        assert_eq!(said, Some(Some(issue.clone())), "the run's issue");
    }
}

/// The main chat works on no issue (ADR 0075): its page has its own
/// title and no issue's head, and no issue's page has a tab for it, on
/// the computer and on a phone that draws what the computer built.
#[gpui::test]
fn the_main_chat_draws_no_issue_on_the_computer_or_a_phone(
    cx: &mut TestAppContext,
) {
    let world = investigating();
    *BOOK.lock().unwrap() = Some(world.book.clone());
    let (computer, mut computer_cx, _) =
        open_in(world.runs.clone(), with_main(), 1440., cx);
    for run in &world.runs {
        check_run_page(&world, &computer, run, &mut computer_cx);
    }
    go(&computer, Route::Run(id("main")), &mut computer_cx);
    assert!(at(&mut computer_cx, "issue-head:is-0".into()).is_none());
    assert!(at(&mut computer_cx, "issue-tab:main".into()).is_none());
    go(&computer, Route::board(), &mut computer_cx);
    assert!(at(&mut computer_cx, "issue-run:is-0:main".into()).is_none());
    let (phone, mut cx, events) = phone(&computer, cx);
    for run in &world.runs {
        phone.update(&mut cx, |ws, cx| {
            ws.navigate(Route::Run(run.id.clone()), cx)
        });
        answer(&computer, &mut computer_cx, &phone, &mut cx, &events);
        check_run_page(&world, &phone, run, &mut cx);
    }
    let main = phone.read_with(&cx, |ws, _| {
        ws.run(&id("main")).map(|view| view.issue.clone())
    });
    assert_eq!(main, Some(None), "the phone's main chat has no issue");
}

/// Multi-repo pull request badges render on board cards and issue side
/// panels, and external GitHub issues (`owner/repo#N`) can be linked and
/// unlinked from the issue page (ADR 0077).
#[gpui::test]
fn multi_repo_pull_requests_and_github_issues_render_and_link_from_issue_page(
    cx: &mut TestAppContext,
) {
    use heiko_ui_plugin::points::{GithubIssueLink, IssuePr};

    let world = World {
        book: IssueBook {
            columns: columns(),
            issues: vec![IssueHead {
                id: "is-42".into(),
                title: "Ship multi-repo auth".into(),
                column: "in_review".into(),
                priority: "P1".into(),
                prs: vec![
                    IssuePr {
                        repo: "cfcosta/api".into(),
                        number: 7,
                        url: "https://github.com/cfcosta/api/pull/7".into(),
                        state: "open".into(),
                        checks: "passed".into(),
                        review: "approved".into(),
                    },
                    IssuePr {
                        repo: "cfcosta/web".into(),
                        number: 8,
                        url: "https://github.com/cfcosta/web/pull/8".into(),
                        state: "open".into(),
                        checks: "failed".into(),
                        review: "changes_requested".into(),
                    },
                ],
                github_issues: vec![GithubIssueLink {
                    repo: "cfcosta/api".into(),
                    number: 19,
                    title: "Auth token race".into(),
                    url: "https://github.com/cfcosta/api/issues/19".into(),
                }],
                ..IssueHead::default()
            }],
            link_github: Some("link_github".into()),
            ..IssueBook::default()
        },
        runs: Vec::new(),
    };
    let (ws, mut cx, events) = open(&world, 1440., cx);
    go(&ws, Route::board(), &mut cx);
    assert!(at(&mut cx, "issue-pr:is-42:cfcosta/api#7".into()).is_some());
    assert!(at(&mut cx, "issue-pr:is-42:cfcosta/web#8".into()).is_some());
    assert_eq!(problems(&mut cx, 1440.), Vec::<String>::new());

    go(&ws, Route::issue("is-42"), &mut cx);
    assert!(at(&mut cx, "issue-pr-row:is-42:cfcosta/api#7".into()).is_some());
    assert!(at(&mut cx, "issue-pr-row:is-42:cfcosta/web#8".into()).is_some());
    assert!(at(&mut cx, "github-issue:is-42:cfcosta/api#19".into()).is_some());
    assert_eq!(problems(&mut cx, 1440.), Vec::<String>::new());

    // Link a second GitHub issue from the issue page.
    events.borrow_mut().clear();
    ws.update(&mut cx, |ws, cx| {
        ws.set_github_issue_ref("cfcosta/web#25", cx);
    });
    settle(&mut cx);
    let link_btn =
        at(&mut cx, "link-github:is-42".into()).expect("link button");
    cx.simulate_click(link_btn.center(), Modifiers::none());
    cx.run_until_parked();
    assert_eq!(
        actions(&events),
        vec![json!({
            "action": "link_github",
            "args": {
                "id": "is-42",
                "repo": "cfcosta/web",
                "number": 25,
                "url": "https://github.com/cfcosta/web/issues/25",
            },
            "project": PROJECT,
        })]
    );

    // Unlink the first GitHub issue.
    events.borrow_mut().clear();
    let unlink_btn = at(&mut cx, "unlink-github:is-42:cfcosta/api#19".into())
        .expect("unlink button");
    cx.simulate_click(unlink_btn.center(), Modifiers::none());
    cx.run_until_parked();
    assert_eq!(
        actions(&events),
        vec![json!({
            "action": "link_github",
            "args": {
                "id": "is-42",
                "repo": "cfcosta/api",
                "number": 19,
                "unlink": true,
            },
            "project": PROJECT,
        })]
    );
}

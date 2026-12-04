//! The shell of ADR 0075, drawn from real state: the sidebar's order and
//! what it holds, the Inbox's count, the crumbs of each screen, the
//! composer's sentence, and, for any tree of runs at any width, a layout
//! with no control of zero size and none outside the window.

use gpui::{Entity, TestAppContext, VisualTestContext, px, size};
use hegel::generators::{self as gs, Generator as _};
use heiko_agent::{
    event::{LimitKind, StopReason},
    tool::RunId,
};
use heiko_ui_kit::probe::{self, ProbedElement};
use heiko_ui_remote::{
    Workspace,
    attention::Forecast,
    catalog::{Catalog, Repo},
    route::Route,
    view::{Ending, Origin, RunView},
};

const REPO: &str = "heiko-agent";
const OTHER: &str = "docbert";

fn id(name: &str) -> RunId {
    RunId(name.into())
}

fn install(cx: &mut TestAppContext) {
    static ONCE: std::sync::Once = std::sync::Once::new();
    ONCE.call_once(|| {
        heiko_ui_remote::plugins::install(heiko_plugins::plugins())
    });
    cx.update(|cx| {
        heiko_ui_remote::init(cx);
        probe::install(cx);
    });
}

fn catalog() -> Catalog {
    Catalog {
        repos: vec![
            Repo {
                main: Some(id("main")),
                ..Repo::new(REPO, "")
            },
            Repo {
                ..Repo::new(OTHER, "")
            },
        ],
        open_projects: vec![REPO.into()],
        ..Default::default()
    }
}

fn main_chat() -> RunView {
    let mut main =
        RunView::new(id("main"), "main", "coder", "gpt-5.5").in_repo(REPO);
    main.finish_stored(StopReason::Stop, 0.0, 0.0);
    main
}

/// A chat forked from main, live until `stop` says otherwise.
fn fork(name: &str, stop: Option<StopReason>) -> RunView {
    let mut view = RunView::new(id(name), name, "coder", "gpt-5.5")
        .in_repo(REPO)
        .with_origin(Origin::Fork {
            from: id("main"),
            turn: 0,
        });
    if let Some(stop) = stop {
        view.finish_stored(stop, 0.0, 0.0);
    }
    view
}

/// Main, a chat at work, one ready to land, one that would conflict.
fn runs() -> Vec<RunView> {
    let mut ready = fork("ready", Some(StopReason::Stop));
    ready.forecast = Some(Forecast {
        changes: 2,
        conflicts: Vec::new(),
    });
    let mut conflict = fork("conflict", Some(StopReason::Stop));
    conflict.forecast = Some(Forecast {
        changes: 1,
        conflicts: vec!["a.rs".into()],
    });
    vec![main_chat(), fork("working", None), ready, conflict]
}

fn open(
    runs: Vec<RunView>,
    catalog: Catalog,
    width: f32,
    cx: &mut TestAppContext,
) -> (Entity<Workspace>, VisualTestContext) {
    let window = cx.add_window(|window, cx| {
        Workspace::new("heiko", runs, catalog, window, cx)
    });
    let workspace = window.root(cx).unwrap();
    let mut cx = VisualTestContext::from_window(window.into(), cx);
    resize(width, &mut cx);
    (workspace, cx)
}

fn resize(width: f32, cx: &mut VisualTestContext) {
    cx.simulate_resize(size(px(width), px(900.)));
    cx.run_until_parked();
    cx.update(|window, cx| window.draw(cx).clear(cx));
}

/// What was drawn last, top to bottom.
fn drawn(cx: &mut VisualTestContext) -> Vec<ProbedElement> {
    cx.run_until_parked();
    cx.update(|window, cx| window.draw(cx).clear(cx));
    let mut elements = cx.update(|_, cx| probe::snapshot(cx));
    elements.sort_by(|a, b| {
        let (ay, by): (f32, f32) =
            (a.bounds.origin.y.into(), b.bounds.origin.y.into());
        ay.total_cmp(&by)
    });
    elements
}

/// The names of the sidebar's parts, top to bottom: its brand, the
/// switcher, its rows and its section labels.
fn sidebar(cx: &mut VisualTestContext) -> Vec<String> {
    drawn(cx)
        .into_iter()
        .filter(|el| {
            let x: f32 = el.bounds.origin.x.into();
            x < 244.
                && matches!(el.kind, "brand" | "switcher" | "row" | "section")
        })
        .map(|el| el.text)
        .collect()
}

/// What breaks the layout laws in what was drawn last.
fn problems(cx: &mut VisualTestContext, width: f32) -> Vec<String> {
    drawn(cx)
        .into_iter()
        .filter_map(|el| {
            let x: f32 = el.bounds.origin.x.into();
            let w: f32 = el.bounds.size.width.into();
            let h: f32 = el.bounds.size.height.into();
            let what = if w <= 0. || h <= 0. {
                format!("zero size ({w:.1}x{h:.1})")
            } else if x < -1. || x + w > width + 1. {
                format!("outside 0..{width}: {x:.1}..{:.1}", x + w)
            } else {
                return None;
            };
            Some(format!("{} {:?}: {what}", el.kind, el.text))
        })
        .collect()
}

/// The sidebar reads top to bottom as the boards draw it: the brand, the
/// switcher, New run, Search, Inbox, the open repository's runs as a
/// tree, the project's rows, and at the foot what is the same
/// everywhere. A run's row is its title alone: its icon says the rest.
#[gpui::test]
fn the_sidebar_reads_top_to_bottom(cx: &mut TestAppContext) {
    install(cx);
    let (_, mut cx) = open(runs(), catalog(), 1280., cx);
    let parts = sidebar(&mut cx);
    let at = |name: &str| {
        parts
            .iter()
            .position(|part| part == name)
            .unwrap_or_else(|| panic!("{name} is in the sidebar: {parts:?}"))
    };
    assert_eq!(
        &parts[..at("Project") + 2],
        [
            "heiko",
            REPO,
            "New run",
            "Search",
            "Inbox",
            "Runs",
            "main",
            "working",
            "ready",
            "conflict",
            "Project",
            "Repositories",
        ]
    );
    // The foot: plugins and history, what plugins list everywhere
    // between them and the last, models and accounts.
    assert!(at("Plugins") > at("Repositories"));
    assert_eq!(at("History"), at("Plugins") + 1);
    assert_eq!(
        parts.last().map(String::as_str),
        Some("Models and accounts")
    );
    // No row says a state in words.
    for word in ["done", "landed", "running", "stopped", "need you"] {
        assert!(
            !parts.iter().any(|part| part.to_lowercase().contains(word)),
            "{word} in {parts:?}"
        );
    }
    let found = problems(&mut cx, 1280.);
    assert!(found.is_empty(), "{}", found.join("\n"));
}

/// Inbox counts what waits on the person in the open project: the chat
/// ready to land and the one that would conflict. Its row opens the
/// inbox.
#[gpui::test]
fn the_inbox_counts_what_needs_the_person(cx: &mut TestAppContext) {
    install(cx);
    let (workspace, mut cx) = open(runs(), catalog(), 1280., cx);
    workspace.update(&mut cx, |ws, cx| {
        assert_eq!(ws.inbox_count(), 2);
        assert_eq!(ws.inbox_count(), ws.waiting_count(&REPO.into()));
        // Another project's count is its own.
        ws.choose_project(&OTHER.into(), cx);
        assert_eq!(ws.open_project(), Some(OTHER.into()));
        assert_eq!(ws.inbox_count(), 0);
        ws.choose_project(&REPO.into(), cx);
        ws.navigate(Route::Run(id("ready")), cx);
    });
    let row = drawn(&mut cx)
        .into_iter()
        .find(|el| el.kind == "row" && el.text == "Inbox")
        .expect("the Inbox row is drawn");
    cx.simulate_click(row.bounds.center(), gpui::Modifiers::none());
    cx.run_until_parked();
    workspace.update(&mut cx, |ws, _| assert_eq!(ws.route(), &Route::inbox()));
}

/// The top bar says where the open screen is: the repository, then the
/// screen or the run, then what of the run.
#[gpui::test]
fn the_crumbs_say_where_each_screen_is(cx: &mut TestAppContext) {
    install(cx);
    let (workspace, mut cx) = open(runs(), catalog(), 1280., cx);
    let mut crumbs = |route: Route| {
        workspace.update(&mut cx, |ws, cx| {
            ws.navigate(route, cx);
            ws.crumbs()
                .into_iter()
                .map(|part| part.to_string())
                .collect::<Vec<_>>()
        })
    };
    assert_eq!(crumbs(Route::inbox()), [REPO, "Inbox"]);
    assert_eq!(crumbs(Route::NewRun), [REPO, "New run"]);
    assert_eq!(crumbs(Route::Run(id("working"))), [REPO, "working"]);
    assert_eq!(
        crumbs(Route::Compare {
            main: id("main"),
            fork: id("ready"),
        }),
        [REPO, "main", "Compare"]
    );
    assert_eq!(crumbs(Route::Plan(id("ready"))), [REPO, "ready", "Plan"]);
    assert_eq!(
        crumbs(Route::PullRequest(id("ready"))),
        [REPO, "ready", "Pull request"]
    );
    // A run nobody knows still has a place.
    assert_eq!(crumbs(Route::Run(id("gone"))), [REPO, "Run"]);
    assert_eq!(crumbs(Route::History), ["History"]);
    assert_eq!(crumbs(Route::Plugins), ["Plugins"]);
    assert_eq!(crumbs(Route::Models), ["Models and accounts"]);
    assert_eq!(crumbs(Route::Repositories), [REPO, "Repositories"]);
}

/// The words the composer's sentence lets the person change, as drawn.
fn words(cx: &mut VisualTestContext) -> Vec<String> {
    drawn(cx)
        .into_iter()
        .filter(|el| el.kind == "word")
        .map(|el| el.text)
        .collect()
}

/// The composer reads as a sentence whose words can change: under a
/// run, the model and its effort; for a new run, the repository first,
/// then its branch.
#[gpui::test]
fn the_composer_is_a_sentence_of_words(cx: &mut TestAppContext) {
    install(cx);
    let (workspace, mut cx) = open(runs(), catalog(), 1280., cx);
    workspace
        .update(&mut cx, |ws, cx| ws.navigate(Route::Run(id("working")), cx));
    let under_a_run = words(&mut cx);
    assert_eq!(under_a_run.len(), 2, "{under_a_run:?}");
    assert_eq!(under_a_run[0], "gpt-5.5");
    workspace.update(&mut cx, |ws, cx| ws.navigate(Route::NewRun, cx));
    let new_run = words(&mut cx);
    // With no model chosen yet for the next run, the word says so: a
    // word is never empty, so there is always something to press.
    // Under ADR 0076 there is no repository/branch picker in the new-run
    // sentence; only model and effort (plus optional issue).
    assert_eq!(new_run[0], "a model", "{new_run:?}");
    assert_eq!(new_run.len(), 2, "{new_run:?}");
    assert!(new_run.iter().all(|word| !word.is_empty()));
    // A word that can change opens what changes it: the model's opens
    // the picker.
    let model = drawn(&mut cx)
        .into_iter()
        .find(|el| el.kind == "word" && el.text == new_run[0])
        .unwrap();
    cx.simulate_click(model.bounds.center(), gpui::Modifiers::none());
    cx.run_until_parked();
    workspace.update(&mut cx, |ws, _| {
        assert_eq!(
            ws.picker(),
            Some(&heiko_ui_remote::workspace::PickerTarget::Next)
        );
    });
}

/// A chat of any standing, for the property.
#[hegel::composite]
fn any_chat(tc: &hegel::TestCase, n: usize, parents: usize) -> RunView {
    let title = tc.draw(gs::sampled_from(vec![
        String::new(),
        "retry-after".to_owned(),
        "a".repeat(120),
        "Honor Retry-After on 429 and 503, and cap it".to_owned(),
        "日本語のタイトル とても長い名前 🚀".to_owned(),
    ]));
    let name = format!("chat-{n}");
    let parent = tc.draw(gs::integers::<usize>().max_value(parents));
    let from = if parent == 0 {
        id("main")
    } else {
        id(&format!("chat-{}", parent - 1))
    };
    let origin = if tc.draw(gs::booleans()) {
        Origin::Fork { from, turn: 0 }
    } else {
        Origin::SubAgent { parent: from }
    };
    let mut view = RunView::new(id(&name), title, "coder", "gpt-5.5")
        .in_repo(REPO)
        .with_origin(origin);
    view.turn = tc.draw(gs::integers::<u32>().max_value(400));
    match tc.draw(gs::integers::<u8>().max_value(5)) {
        0 => {}
        1 => view.finish_stored(StopReason::Stop, 0.0, 0.0),
        2 => view.finish_stored(StopReason::Cancelled, 0.0, 0.0),
        3 => view.finish_stored(StopReason::Error("boom".into()), 0.0, 0.0),
        4 => view.finish_stored(StopReason::Limit(LimitKind::Turns), 0.0, 0.0),
        _ => view.interrupted_stored(0.0, 0.0),
    }
    if tc.draw(gs::booleans()) {
        let files = tc.draw(gs::integers::<usize>().max_value(3));
        view.forecast = Some(Forecast {
            changes: tc.draw(gs::integers::<usize>().max_value(4)),
            conflicts: (0..files).map(|n| format!("src/{n}.rs")).collect(),
        });
    }
    view.ending = match tc.draw(gs::integers::<u8>().max_value(5)) {
        0 => Some(Ending::Landed {
            on: id("main"),
            changes: 1,
        }),
        1 => Some(Ending::Dropped),
        _ => None,
    };
    view
}

/// Draws a tree of runs at a width and holds it to the layout laws.
fn holds(runs: Vec<RunView>, width: f32, cx: &mut TestAppContext) {
    let (workspace, mut cx) = open(runs, catalog(), width, cx);
    let found = problems(&mut cx, width);
    assert!(found.is_empty(), "at {width}: {}", found.join("\n"));
    // The open run's screen too, under the same sidebar.
    workspace.update(&mut cx, |ws, cx| ws.navigate(Route::Run(id("main")), cx));
    let found = problems(&mut cx, width);
    assert!(found.is_empty(), "main at {width}: {}", found.join("\n"));
    cx.update(|window, _| window.remove_window());
}

/// For any tree of runs, whatever each needs of the person, the shell
/// draws at any width from a small phone's to a wide desktop's with no
/// control of zero size and none outside the window.
#[test]
fn the_shell_draws_any_tree_of_runs_at_any_width() {
    let mut cx = TestAppContext::single();
    install(&mut cx);
    hegel::hegel(|tc| {
        let count = tc.draw(gs::integers::<usize>().max_value(7));
        let mut runs = vec![main_chat()];
        for n in 0..count {
            runs.push(tc.draw(any_chat(n, n).print_as_debug()));
        }
        let width =
            tc.draw(gs::integers::<u16>().min_value(320).max_value(1440));
        holds(runs, f32::from(width), &mut cx);
    });
}

/// Pinned: the widths where the layout changes (a phone, the narrowest
/// desktop, one just wide enough for the run's panel), with a title too
/// long for any of them.
#[gpui::test]
fn the_shell_draws_at_the_widths_where_the_layout_changes(
    cx: &mut TestAppContext,
) {
    install(cx);
    let mut long = fork("long", None);
    long.title = "a".repeat(120);
    for width in [320., 390., 719., 720., 1099., 1100., 1440.] {
        let mut runs = runs();
        runs.push(long.clone());
        holds(runs, width, cx);
    }
}

/// A run that stopped with an error or cancellation (not only one cut
/// off by heiko closing) draws its stopped end card in the transcript.
#[gpui::test]
fn a_stopped_run_draws_its_end_card_in_the_transcript(cx: &mut TestAppContext) {
    install(cx);
    let mut failed = fork("failed", None);
    failed.finish_stored(StopReason::Error("boom".into()), 0.0, 0.0);
    let (workspace, mut cx) =
        open(vec![main_chat(), failed], catalog(), 1200., cx);
    workspace
        .update(&mut cx, |ws, cx| ws.navigate(Route::Run(id("failed")), cx));
    cx.run_until_parked();
    let drawn = cx.update(|_, cx| probe::snapshot(cx));
    for label in ["Continue", "Close run"] {
        assert!(
            drawn.iter().any(|el| el.text == label),
            "stopped card action `{label}` must render in the run transcript"
        );
    }
}

/// A phone's Runs and More (ADR 0075), at any width: for any width and
/// any taps on the phone's places, the place tapped opens, and draws
/// within the window: a phone's with its tabs, a desktop's in the
/// reading column beside the sidebar.
#[test]
fn the_phones_places_open_and_fit_at_any_width() {
    use heiko_ui_remote::route::Tab;
    let mut cx = TestAppContext::single();
    install(&mut cx);
    hegel::hegel(|tc| {
        let width = f32::from(
            tc.draw(gs::integers::<u16>().min_value(320).max_value(1440)),
        );
        let taps = tc.draw(
            gs::vecs(
                gs::sampled_from(vec![Tab::Inbox, Tab::Runs, Tab::More])
                    .print_as_debug(),
            )
            .min_size(1)
            .max_size(5),
        );
        let (workspace, mut cx) = open(runs(), catalog(), width, &mut cx);
        for tab in taps {
            workspace.update(&mut cx, |ws, cx| ws.switch_tab(tab, cx));
            let found = problems(&mut cx, width);
            assert!(
                found.is_empty(),
                "{tab:?} at {width}: {}",
                found.join("\n")
            );
            let route = workspace.read_with(&cx, |ws, _| ws.route().clone());
            assert_eq!(route, tab.route(), "at {width}");
        }
        cx.update(|window, _| window.remove_window());
    });
}

/// Pinned: a desktop asked for the phone's Runs and More, as the demo's
/// `runs` and `more` screens ask, draws them in the reading column, not
/// across the whole panel.
#[gpui::test]
fn a_desktop_draws_runs_and_more_in_the_reading_column(
    cx: &mut TestAppContext,
) {
    install(cx);
    let (workspace, mut cx) = open(runs(), catalog(), 1440., cx);
    for route in [Route::Runs, Route::More] {
        workspace.update(&mut cx, |ws, cx| ws.navigate(route.clone(), cx));
        assert_eq!(problems(&mut cx, 1440.), Vec::<String>::new());
        let shown = workspace.read_with(&cx, |ws, _| ws.route().clone());
        assert_eq!(shown, route);
        // Right of the sidebar, every row and item is in a column at
        // most the thread's 720 px wide.
        for el in drawn(&mut cx) {
            let x: f32 = el.bounds.origin.x.into();
            let w: f32 = el.bounds.size.width.into();
            if x > 244. && matches!(el.kind, "row" | "item") {
                assert!(
                    w <= 721.,
                    "{route:?}: {} {:?} is {w:.1} wide",
                    el.kind,
                    el.text
                );
            }
        }
    }
}

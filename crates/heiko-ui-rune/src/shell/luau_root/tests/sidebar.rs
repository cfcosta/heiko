use heiko_ui_client::sidebar::Action;
use heiko_ui_state::view::Item;

use super::{harness::*, *};

const CANARY: &str = "sidebar-only-native-transcript-1939";
const SCROLLER: &str = "client-list-desktop-sidebar";
const ROOT: &str = r#"
local ui = require("heiko").ui
local sidebar = require("sidebar")
return ui.root { id = "window", render = function(window, nav, _, children)
    if window.sidebar then
        local rail = sidebar.render(window.sidebar, window.virtual_lists["desktop-sidebar"], nav, children)
        return ui.split(rail, ui.text("Test body"))
    end
    return ui.text("Compact body")
end }
"#;

fn run(id: &str, title: &str, project: &str) -> RunView {
    let mut run = RunView::new(RunId(id.into()), title, "coder", "model")
        .in_project(project, project);
    run.items.push(Item::Text(CANARY.into()));
    run
}

fn fixture(count: usize) -> RuneScreenRunner {
    let mut state = workspace(720.);
    let history = (0..count)
        .map(|index| {
            run(&format!("run-{index}"), &format!("Topic {index}"), "work")
        })
        .collect();
    state.apply_host_update(&HostUpdate::History(history), 0);
    state.take_workspace_events();
    install_package_root_with(
        &mut state,
        "sidebar-fixture",
        ROOT,
        &["sidebar"],
    );
    RuneScreenRunner::new(state, (720., 600.))
}

#[test]
fn client_sidebar_retains_scrolled_row_when_new_run_arrives_above_it() {
    let mut runner = fixture(201);
    let first = 180;
    runner.scroll_to_y(SCROLLER, ((first + 6) * 36 + 13) as f32);
    let label = format!("Topic {first}");
    let relative = |runner: &RuneScreenRunner, phase: &str| {
        let scroll = runner
            .elements()
            .into_iter()
            .find(|element| element.key.as_deref() == Some(SCROLLER))
            .expect("sidebar scroll box");
        let elements = runner.elements();
        let row = elements
            .iter()
            .find(|element| {
                !element.exiting
                    && element.role == "button"
                    && element.label.as_deref() == Some(label.as_str())
            })
            .unwrap_or_else(|| {
                let live = live_root(runner);
                let live = live.lock().unwrap();
                panic!(
                    "missing {label:?} at {phase}, viewport {:?}",
                    live.viewports
                );
            });
        row.rect[1] - scroll.rect[1]
    };
    let top = relative(&runner, "initial scroll");
    assert!(top < 0.0, "{top}");
    let key = button(&runner, &label).key.unwrap();
    runner.state_mut().apply_host_update(
        &HostUpdate::Run(Box::new(run("insert", "Inserted", "work"))),
        0,
    );
    runner.invalidate();
    runner.settle();
    assert!((relative(&runner, "insert") - top).abs() < 1.0);
    runner.resize(1100., 600.);
    assert!((relative(&runner, "wide resize") - top).abs() < 1.0);
    runner.resize(719., 600.);
    assert!(runner.elements().iter().all(|element| {
        element.exiting || element.key.as_deref() != Some(SCROLLER)
    }));
    runner.resize(720., 600.);
    assert!((relative(&runner, "compact round trip") - top).abs() < 1.0);
    assert_eq!(button(&runner, &label).key, Some(key));
    let selected = format!("Topic {}", first + 1);
    let key = button(&runner, &selected).key.unwrap();
    runner.click(&key).unwrap();
    assert_eq!(
        runner.state().route_debug(),
        format!("Run(RunId(\"run-{}\"))", first + 1)
    );
    assert!(button(&runner, &selected).item_selected);
    assert!(!button(&runner, &label).item_selected);
    assert!(runner.state_mut().take_workspace_events().is_empty());
}

#[test]
fn client_sidebar_rejects_stale_local_actions_and_excludes_transcript_and_unselected_project()
 {
    let mut runner = fixture(5);
    let live = live_root(&runner);
    let removed = "run-0";
    let capture = |live: &Live| {
        let frame = live.rendered.as_ref().unwrap();
        let view = live.input.as_ref().unwrap().sidebar.as_ref().unwrap();
        let removed =
            view.rows.iter().find(|row| row.label == "Topic 0").unwrap();
        let key = frame.frame.base_controls.iter().find(|key| {
            matches!(
                &frame.frame.targets[*key],
                Effect::Dispatch(value)
                    if value.get("kind").and_then(serde_json::Value::as_str)
                        == Some("sidebar_open")
                        && value.get("row").and_then(serde_json::Value::as_str)
                            == Some(removed.id.as_str())
            )
        }).unwrap();
        let handle = live.registry.handle(frame.mount, key).unwrap();
        let props = live.input.as_ref().unwrap().props().to_string();
        assert!(!props.contains(CANARY));
        assert!(!props.contains("Open beta"));
        handle
    };
    let handle = capture(&live.lock().unwrap());
    assert!(!runner.accessibility_json().to_string().contains(CANARY));
    runner.state_mut().update_workspace(|workspace| {
        workspace
            .synced
            .runs
            .retain(|run| run.id.0.as_ref() != removed);
        ((), Vec::new())
    });
    live.lock()
        .unwrap()
        .activate(runner.state_mut(), handle, Source::Pointer);
    assert_eq!(
        runner.state().route_debug(),
        "Inbox { done: false, item: None }"
    );
    assert!(runner.state_mut().take_workspace_events().is_empty());
    let replacement = run(removed, "Replacement in other project", "home");
    runner
        .state_mut()
        .apply_host_update(&HostUpdate::Run(Box::new(replacement)), 0);
    runner.state_mut().select_workspace_project(&"home".into());
    runner.state_mut().take_workspace_events();
    live.lock()
        .unwrap()
        .activate(runner.state_mut(), handle, Source::Keyboard);
    assert!(!runner.state().route_debug().starts_with("Run("));
    assert!(runner.state_mut().take_workspace_events().is_empty());
}

#[test]
fn client_sidebar_pins_footer_rows_below_scrollable_list_and_binds_footer_actions()
 {
    let mut runner = fixture(201);
    let live = live_root(&runner);
    let (footer_labels, history_id) = {
        let live = live.lock().unwrap();
        let view = live.input.as_ref().unwrap().sidebar.as_ref().unwrap();
        let row_labels: Vec<&str> =
            view.rows.iter().map(|row| row.label.as_str()).collect();
        let footer_labels: Vec<String> = view
            .footer_rows
            .iter()
            .map(|row| row.label.clone())
            .collect();
        for expected in ["Plugins", "History", "Phones", "Models and accounts"]
        {
            assert!(
                footer_labels.iter().any(|label| label == expected),
                "expected {expected} in footer_rows: {footer_labels:?}"
            );
            assert!(
                !row_labels.contains(&expected),
                "expected {expected} not in scrollable rows"
            );
        }
        let history = view
            .footer_rows
            .iter()
            .find(|row| row.label == "History")
            .unwrap();
        assert!(
            view.bind(Action::Open {
                row: history.id.clone(),
            })
            .is_some(),
            "Sidebar::bind must accept footer row ids"
        );
        (footer_labels, history.id.clone())
    };
    assert!(!history_id.is_empty());
    assert!(footer_labels.len() >= 4);

    let scroll = runner
        .elements()
        .into_iter()
        .find(|element| element.key.as_deref() == Some(SCROLLER))
        .expect("sidebar scroll box");
    for expected in ["Plugins", "History", "Phones", "Models and accounts"] {
        let btn = button(&runner, expected);
        assert!(
            btn.rect[1] >= scroll.rect[1] + scroll.rect[3] - 1.0,
            "expected footer button {expected:?} (y={}) below scroller bottom ({})",
            btn.rect[1],
            scroll.rect[1] + scroll.rect[3]
        );
    }

    let history_key = button(&runner, "History").key.unwrap();
    runner.click(&history_key).unwrap();
    assert_eq!(runner.state().route_debug(), "History");

    let plugins_key = button(&runner, "Plugins").key.unwrap();
    runner.click(&plugins_key).unwrap();
    assert_eq!(runner.state().route_debug(), "Plugins");

    let models_key = button(&runner, "Models and accounts").key.unwrap();
    runner.click(&models_key).unwrap();
    assert_eq!(runner.state().route_debug(), "Models");
}

#[test]
fn client_inbox_list_projects_and_renders_row_marks_and_timestamps() {
    use heiko_agent::event::StopReason;
    use heiko_ui_state::view::RunStatus as ViewRunStatus;

    const INBOX_ROOT: &str = r#"
local ui = require("heiko").ui
local inbox_list = require("inbox-list")
return ui.root { id = "window", render = function(window, nav, _, children)
    if window.inbox then
        return inbox_list.render(window.inbox, window, nav, children)
    end
    return ui.text("No inbox")
end }
"#;

    let mut state = workspace(1120.);
    let mut failed_run = RunView::new(
        RunId("run-failed".into()),
        "lane-audit",
        "coder",
        "model",
    )
    .in_project("work", "work")
    .started("11:47");
    failed_run.status = ViewRunStatus::Finished(StopReason::Stop);
    failed_run.main_conflicts = Some(heiko_ui_state::queue::MainConflicts {
        files: vec!["fixture.txt".into()],
        ..Default::default()
    });
    let mut done_run = RunView::new(
        RunId("run-done".into()),
        "mutants-triage",
        "coder",
        "model",
    )
    .in_project("work", "work")
    .started("19:02");
    done_run.status = ViewRunStatus::Finished(StopReason::Stop);

    state.apply_host_update(&HostUpdate::History(vec![done_run]), 0);
    state.apply_host_update(&HostUpdate::Run(Box::new(failed_run)), 1);
    state.navigate_workspace(Route::inbox());
    state.take_workspace_events();
    install_package_root_with(
        &mut state,
        "inbox-list-fixture",
        INBOX_ROOT,
        &["inbox-list"],
    );
    let mut runner = RuneScreenRunner::new(state, (1120., 680.));
    let live = live_root(&runner);

    {
        let live = live.lock().unwrap();
        let page = live.input.as_ref().unwrap().inbox.as_ref().unwrap();
        let failed = page
            .view
            .rows
            .iter()
            .find(|row| row.title == "lane-audit")
            .expect("failed inbox row");
        assert_eq!(failed.mark.as_deref(), Some("failed"));
        assert_eq!(failed.timestamp.as_deref(), Some("11:47"));
    }

    let title_btn = button(&runner, "lane-audit");
    let ts_el = runner
        .elements()
        .into_iter()
        .find(|el| !el.exiting && el.text.as_deref() == Some("11:47"))
        .expect("timestamp text 11:47 rendered in inbox row");
    assert!(
        ts_el.rect[0] > title_btn.rect[0],
        "expected timestamp (x={}) right of title (x={})",
        ts_el.rect[0],
        title_btn.rect[0]
    );

    let done_tab = button(&runner, "Done").key.unwrap();
    runner.click(&done_tab).unwrap();
    {
        let live = live.lock().unwrap();
        let page = live.input.as_ref().unwrap().inbox.as_ref().unwrap();
        let done_row = page
            .view
            .rows
            .iter()
            .find(|row| row.title == "mutants-triage")
            .expect("done inbox row");
        assert_eq!(done_row.mark.as_deref(), Some("done"));
        assert_eq!(done_row.timestamp.as_deref(), Some("19:02"));
    }
}

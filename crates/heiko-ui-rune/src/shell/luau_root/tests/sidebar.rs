use heiko_ui_client::sidebar::Action;
use heiko_ui_state::view::Item;

use super::*;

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
    let root = Root::load(
        heiko_ui_client_luau::Program::v1(
            PackageId::new("sidebar-fixture"),
            [
                ("client".into(), ROOT.into()),
                (
                    "sidebar".into(),
                    include_str!(
                        "../../../../../../client/default/src/sidebar.luau"
                    )
                    .into(),
                ),
            ]
            .into(),
        ),
        "client".into(),
    )
    .unwrap();
    state.install_local_root(root).unwrap();
    RuneScreenRunner::new(state, (720., 600.))
}

fn current(runner: &RuneScreenRunner) -> Arc<Mutex<Live>> {
    let ActiveRoot::Installed {
        client: Some(live), ..
    } = &runner.state().window_root
    else {
        panic!("installed sidebar root");
    };
    Arc::clone(live)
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
                let live = current(runner);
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
    let live = current(&runner);
    let removed = "run-0";
    let capture = |live: &Live| {
        let frame = live.rendered.as_ref().unwrap();
        let view = live.input.as_ref().unwrap().sidebar.as_ref().unwrap();
        let removed =
            view.rows.iter().find(|row| row.label == "Topic 0").unwrap();
        let key = frame.frame.base_controls.iter().find(|key| {
            matches!(&frame.frame.targets[*key], Effect::Sidebar(binding) if matches!(&binding.action, Action::Open { row } if row == &removed.id))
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

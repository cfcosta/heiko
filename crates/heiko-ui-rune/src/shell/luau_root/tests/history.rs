use heiko_ui_client::history::Action;
use heiko_ui_state::view::Item;

use super::*;
use crate::{ShellRoute, shell::luau_root::history};

const CANARY: &str = "history-only-native-transcript-canary-329";
const REPEATED_TITLE: &str = "Repeated run title";

const HISTORY_ROOT: &str = r#"
local ui = require("heiko").ui
local sidebar = require("sidebar")
local phone = require("phone-navigation")
local phone_lists = require("phone-lists")
local history = require("history")

return ui.root { id = "window", render = function(window, nav, body, children)
    local main = body
    if window.history then
        main = history.render(window.history, window, nav)
    elseif window.phone_list then
        main = phone_lists.render(window, nav)
    end
    if window.phone_navigation then
        local content, drawer = phone.render(window, nav, main, nil)
        return ui.window(content, { drawer })
    end
    if window.sidebar then
        local rail = sidebar.render(
            window.sidebar,
            window.virtual_lists["desktop-sidebar"],
            nav,
            children
        )
        return ui.split(rail, main)
    end
    return main
end }
"#;

fn make_run(id: &str, title: &str, project: &str) -> RunView {
    let mut run = RunView::new(RunId(id.into()), title, "coder", "gpt-6.2-sol")
        .in_project(project, "heiko");
    run.items.push(Item::Text(CANARY.into()));
    run
}

fn seeded_runs(count: usize) -> Vec<RunView> {
    let mut runs = Vec::with_capacity(count + 1);
    for index in 0..count {
        let title = if index == 0 || index == 120 || index + 1 == count {
            REPEATED_TITLE.to_owned()
        } else {
            format!("History run {index}")
        };
        runs.push(make_run(&format!("hist-{index}"), &title, "work"));
    }
    runs.push(make_run("home-only-0", "Home project run", "home"));
    runs
}

fn install_history_root(state: &mut RuneShellState) {
    let root = Root::load(
        heiko_ui_client_luau::Program::v1(
            PackageId::new("heiko-default-root"),
            [
                ("client".into(), HISTORY_ROOT.into()),
                (
                    "history".into(),
                    include_str!(
                        "../../../../../../client/default/src/history.luau"
                    )
                    .into(),
                ),
                (
                    "sidebar".into(),
                    include_str!(
                        "../../../../../../client/default/src/sidebar.luau"
                    )
                    .into(),
                ),
                (
                    "phone-navigation".into(),
                    include_str!(
                        "../../../../../../client/default/src/phone-navigation.luau"
                    )
                    .into(),
                ),
                (
                    "phone-lists".into(),
                    include_str!(
                        "../../../../../../client/default/src/phone-lists.luau"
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
}

fn fixture(width: f32, height: f32, count: usize) -> RuneScreenRunner {
    let mut state = workspace(width);
    state.window_size = (width, height);
    state.apply_host_update(&HostUpdate::History(seeded_runs(count)), 0);
    state.select_workspace_project(&"work".into());
    state.take_workspace_events();
    install_history_root(&mut state);
    RuneScreenRunner::new(state, (width, height))
}

fn current(runner: &RuneScreenRunner) -> Arc<Mutex<Live>> {
    let ActiveRoot::Installed {
        client: Some(live), ..
    } = &runner.state().window_root
    else {
        panic!("installed history root");
    };
    Arc::clone(live)
}

fn history_row_button(
    runner: &RuneScreenRunner,
    label: &str,
) -> Option<ElementInfo> {
    runner.elements().into_iter().find(|el| {
        !el.exiting
            && el.role == "button"
            && el.path.contains("client-list-rows-history-runs")
            && el.label.as_deref() == Some(label)
    })
}

fn assert_no_legacy_body(runner: &RuneScreenRunner) {
    assert!(
        runner
            .elements()
            .iter()
            .all(|el| el.exiting
                || el.key.as_deref() != Some("legacy-root-body")),
        "History must not fall back to legacy-root-body"
    );
}

#[test]
fn client_history_supports_over_200_rows_and_preserves_exact_selected_run_through_back_and_refresh()
 {
    let mut runner = fixture(1200., 700., 240);

    // Enter History from the desktop sidebar (scroll sidebar past 240 runs).
    runner.scroll_to_y("client-list-desktop-sidebar", 100_000.0);
    click(&mut runner, "History");
    assert_eq!(runner.state().route_debug(), "History");
    assert_no_legacy_body(&runner);
    assert!(runner.state_mut().take_workspace_events().is_empty());

    let live = current(&runner);
    {
        let guard = live.lock().unwrap();
        let rendered = guard.rendered.as_ref().unwrap();
        assert_eq!(rendered.owner.package.as_str(), "heiko-default-root");
        let input = guard.input.as_ref().unwrap();
        let view = input.history.as_ref().expect("history view");
        assert_eq!(view.count, 241);
        assert!(view.rows.len() < view.count);
        let props = input.props().to_string();
        assert!(
            !props.contains(CANARY),
            "transcript must not leak into props"
        );
        assert!(
            !props.contains("Home project run"),
            "other project runs must be excluded"
        );
    }
    assert!(
        !runner.accessibility_json().to_string().contains(CANARY),
        "transcript canary must not appear in History accessibility tree"
    );

    // Scroll to the bottom (>200 rows) so the final repeated-title row hist-239 is reachable.
    runner.scroll_to_y(history::SCROLLER, 240.0 * history::ROW_HEIGHT);
    {
        let guard = live.lock().unwrap();
        let view = guard.input.as_ref().unwrap().history.as_ref().unwrap();
        assert_eq!(view.count, 241);
        assert!(view.rows.len() < view.count);
        assert!(
            view.rows.iter().any(|row| row.id == "hist-239"),
            "last row hist-239 must be materialized in the bottom window"
        );
    }

    let last_btn = history_row_button(&runner, REPEATED_TITLE)
        .expect("bottom repeated-title row hist-239");
    assert!(last_btn.visible[3] > 0.0);
    let last_key = last_btn.key.expect("last row button key");
    runner.click(&last_key).unwrap();
    assert_eq!(
        runner.state().route_debug(),
        "Run(RunId(\"hist-239\"))",
        "clicking bottom repeated-title row must open hist-239, not hist-0"
    );
    assert!(runner.state_mut().take_workspace_events().is_empty());

    // Prepend new runs while away on the Run screen, changing revision and shifting indices.
    let mut updated = vec![
        make_run("hist-new-0", "Fresh prepended run 0", "work"),
        make_run("hist-new-1", "Fresh prepended run 1", "work"),
    ];
    updated.extend(seeded_runs(240));
    runner
        .state_mut()
        .apply_host_update(&HostUpdate::History(updated), 0);
    runner.invalidate();
    runner.settle();

    // Navigate Back to History: exact selected run hist-239 and scroll anchor must survive.
    runner.state_mut().apply(ShellAction::GoBack);
    runner.invalidate();
    runner.settle();

    assert_eq!(runner.state().route_debug(), "History");
    assert_no_legacy_body(&runner);
    {
        let guard = live.lock().unwrap();
        let view = guard.input.as_ref().unwrap().history.as_ref().unwrap();
        assert_eq!(view.count, 243);
        assert_eq!(view.selected_run.as_deref(), Some("hist-239"));
        let selected_row = view
            .rows
            .iter()
            .find(|row| row.id == "hist-239")
            .expect("hist-239 must remain in the visible slice after Back");
        assert!(selected_row.selected);
    }
    let back_btn = history_row_button(&runner, REPEATED_TITLE)
        .expect("hist-239 button visible after Back");
    assert!(back_btn.visible[3] > 0.0);
    assert!(back_btn.item_selected);
    assert!(runner.state_mut().take_workspace_events().is_empty());
}

#[test]
fn client_history_phone_more_to_history_preserves_selected_run_through_back() {
    let mut runner = fixture(390., 844., 225);

    // Open More -> History on phone layout.
    click(&mut runner, "More");
    click(&mut runner, "More options");
    click(&mut runner, "History");
    assert_eq!(runner.state().route_debug(), "History");
    assert_no_legacy_body(&runner);

    runner.scroll_to_y(history::SCROLLER, 225.0 * history::ROW_HEIGHT);
    let last_btn = history_row_button(&runner, REPEATED_TITLE)
        .expect("phone bottom repeated-title row hist-224");
    let last_key = last_btn.key.expect("phone row button key");
    runner.click(&last_key).unwrap();
    assert_eq!(runner.state().route_debug(), "Run(RunId(\"hist-224\"))");

    // Prepend a run while on Run screen, then press phone Back.
    let mut updated =
        vec![make_run("hist-phone-new", "Phone prepended", "work")];
    updated.extend(seeded_runs(225));
    runner
        .state_mut()
        .apply_host_update(&HostUpdate::History(updated), 0);
    runner.invalidate();
    runner.settle();

    click(&mut runner, "Back");
    assert_eq!(runner.state().route_debug(), "History");
    let live = current(&runner);
    {
        let guard = live.lock().unwrap();
        let view = guard.input.as_ref().unwrap().history.as_ref().unwrap();
        assert_eq!(view.count, 227);
        assert_eq!(view.selected_run.as_deref(), Some("hist-224"));
        let selected_row = view
            .rows
            .iter()
            .find(|row| row.id == "hist-224")
            .expect("hist-224 visible after phone Back");
        assert!(selected_row.selected);
    }
    let back_btn = history_row_button(&runner, REPEATED_TITLE)
        .expect("hist-224 button visible on phone after Back");
    assert!(back_btn.item_selected);
    assert!(runner.state_mut().take_workspace_events().is_empty());
}

#[test]
fn client_history_rejects_stale_binding_after_row_replacement_or_project_switch()
 {
    let mut runner = fixture(1200., 700., 240);
    runner.scroll_to_y("client-list-desktop-sidebar", 100_000.0);
    click(&mut runner, "History");
    runner.scroll_to_y(history::SCROLLER, 240.0 * history::ROW_HEIGHT);

    let live = current(&runner);
    let handle = {
        let guard = live.lock().unwrap();
        let current = guard.rendered.as_ref().unwrap();
        let key = current
            .frame
            .base_controls
            .iter()
            .find(|key| {
                matches!(
                    &current.frame.targets[*key],
                    Effect::History(binding)
                        if matches!(
                            &binding.action,
                            Action::Open { run } if run == "hist-239"
                        )
                )
            })
            .expect("live handle for hist-239");
        guard.registry.handle(current.mount, key).unwrap()
    };

    // (a) Remove hist-239 and replace it at the same slot with a same-titled run.
    let mut replaced = seeded_runs(239);
    replaced.push(make_run("hist-replacement", REPEATED_TITLE, "work"));
    runner
        .state_mut()
        .apply_host_update(&HostUpdate::History(replaced), 0);
    runner.state_mut().take_workspace_events();

    live.lock()
        .unwrap()
        .activate(runner.state_mut(), handle, Source::Pointer);
    assert_eq!(
        runner.state().route_debug(),
        "History",
        "stale handle must not open replacement run with same title"
    );
    assert!(runner.state_mut().take_workspace_events().is_empty());

    // (b) Switch to another project containing a same-titled run and re-try stale handle.
    let mut other_project = seeded_runs(240);
    other_project.push(make_run("home-repeated", REPEATED_TITLE, "home"));
    runner
        .state_mut()
        .apply_host_update(&HostUpdate::History(other_project), 0);
    runner.state_mut().select_workspace_project(&"home".into());
    runner
        .state_mut()
        .apply(ShellAction::Navigate(ShellRoute::History));
    runner.state_mut().take_workspace_events();

    live.lock()
        .unwrap()
        .activate(runner.state_mut(), handle, Source::Keyboard);
    assert_eq!(
        runner.state().route_debug(),
        "History",
        "stale handle from previous project must be rejected"
    );
    assert!(runner.state_mut().take_workspace_events().is_empty());
}

#[test]
fn client_history_preserves_legacy_bundled_root_opt_in_boundary() {
    let mut state = workspace(1200.);
    state.apply_host_update(&HostUpdate::History(seeded_runs(3)), 0);
    state.select_workspace_project(&"work".into());
    state.apply(ShellAction::Navigate(ShellRoute::History));
    state.take_workspace_events();

    // Without opting into the installed Luau root, legacy bundled history_screen renders.
    let runner = RuneScreenRunner::new(state, (1200., 700.));
    assert_eq!(runner.state().route_debug(), "History");
    assert!(
        runner
            .elements()
            .iter()
            .any(|el| !el.exiting
                && el.key.as_deref() == Some("history-run-hist-0")),
        "legacy bundled root must continue rendering history-run-* rows"
    );
}

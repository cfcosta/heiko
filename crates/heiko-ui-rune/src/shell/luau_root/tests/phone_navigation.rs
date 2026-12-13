use heiko_ui_client::sidebar::Action;
use rune::{Env, Runtime};

use super::*;

const ROOT: &str = r#"
local ui = require("heiko").ui
local phone = require("phone-navigation")
return ui.root { id = "window", render = function(window, nav)
    local body = ui.text("Native route fixture")
    if not window.phone_navigation then return body end
    local content, drawer = phone.render(window, nav, body, nil)
    return ui.window(content, {drawer})
end }
"#;

const DRAWER_ROW: &str = "Cached run that disappears";

fn state() -> RuneShellState {
    let mut state = workspace(390.);
    state.window_size = (390., 844.);
    state.switch_workspace_tab(heiko_ui_state::route::Tab::Inbox);
    state.use_remote_legacy_pages();
    state.apply_host_update(
        &HostUpdate::Run(Box::new(
            RunView::new(
                RunId("removed-drawer-row".into()),
                DRAWER_ROW,
                "coder",
                "model",
            )
            .in_project("work", "work"),
        )),
        0,
    );
    let root = Root::load(
        heiko_ui_client_luau::Program::v1(
            PackageId::new("phone-navigation-fixture"),
            [
                ("client".into(), ROOT.into()),
                (
                    "phone-navigation".into(),
                    include_str!("../../../../../../client/default/src/phone-navigation.luau").into(),
                ),
                (
                    "sidebar".into(),
                    include_str!("../../../../../../client/default/src/sidebar.luau").into(),
                ),
            ].into(),
        ),
        "client".into(),
    ).unwrap();
    state.install_local_root(root).unwrap();
    state.take_workspace_events();
    state
}

#[test]
fn client_phone_navigation_retires_removed_drawer_rows_and_restores_the_exact_opener()
 {
    let mut runner = RuneScreenRunner::new(state(), (390., 844.));
    let menu = button(&runner, "Menu").key.unwrap();
    let inbox_tab = button(&runner, "Inbox").key.unwrap();
    let inbox_selected = |runner: &RuneScreenRunner| {
        runner
            .elements()
            .into_iter()
            .find(|element| {
                element.key.as_deref() == Some(inbox_tab.as_str())
                    && !element.exiting
            })
            .expect("original Inbox tab")
            .item_selected
    };
    assert!(runner.accessibility_action(
        &menu,
        rune::accesskit::Action::Focus,
        None
    ));
    runner.click(&menu).unwrap();
    assert!(button(&runner, "More").item_selected);
    assert!(!inbox_selected(&runner));
    let ActiveRoot::Installed {
        client: Some(live), ..
    } = &runner.state().window_root
    else {
        panic!("installed compact root");
    };
    let live = Arc::clone(live);
    let handle = {
        let live = live.lock().unwrap();
        let current = live.rendered.as_ref().unwrap();
        assert_eq!(current.owner.package.as_str(), "phone-navigation-fixture");
        let view = live.input.as_ref().unwrap().phone_drawer.as_ref().unwrap();
        let row = view
            .rows
            .iter()
            .find(|row| row.label == DRAWER_ROW)
            .unwrap();
        let key = current.frame.overlays[&NodeKey(DRAWER.into())].controls.iter().find(|key| {
            matches!(&current.frame.targets[*key], Effect::Sidebar(binding)
                if matches!(&binding.action, Action::Open { row: id } if id == &row.id))
        }).unwrap();
        live.registry.handle(current.mount, key).unwrap()
    };
    runner.state_mut().update_workspace(|ws| {
        ws.synced
            .runs
            .retain(|run| run.id.0.as_ref() != "removed-drawer-row");
        ((), Vec::new())
    });
    live.lock()
        .unwrap()
        .activate(runner.state_mut(), handle, Source::Pointer);
    assert_eq!(
        runner.state().route_debug(),
        "Inbox { done: false, item: None }"
    );
    runner.invalidate();
    runner.settle();
    assert!(
        runner
            .elements()
            .iter()
            .all(|el| el.label.as_deref() != Some(DRAWER_ROW))
    );

    runner.state_mut().apply(ShellAction::GoBack);
    runner.invalidate();
    runner.settle();
    assert!(button(&runner, "Menu").focused);
    assert!(inbox_selected(&runner));
    assert!(!button(&runner, "More").item_selected);
    assert!(runner.state_mut().take_workspace_events().is_empty());
}

#[test]
fn client_phone_navigation_stays_inside_native_safe_insets() {
    let mut rt = Runtime::new(
        state(),
        crate::shell::view,
        (390., 844.),
        Env::new(true, 1.),
    );
    rt.set_safe_area([32., 12., 21., 8.]);
    rt.set_keyboard_inset(64.);
    rt.frame(0.);
    let by_label = |runtime: &Runtime<RuneShellState>, label: &str| {
        runtime
            .elements()
            .into_iter()
            .find(|element| {
                !element.exiting
                    && element.role == "button"
                    && element.label.as_deref() == Some(label)
            })
            .unwrap_or_else(|| panic!("missing {label:?}"))
    };
    let [x, y, _, _] = by_label(&rt, "Menu").rect;
    assert!(x >= 8. && y >= 32., "menu outside safe area at {x}, {y}");
    let more = by_label(&rt, "More");
    assert!(more.rect[1] + more.rect[3] <= 844. - 64.);
    let key = more.key.unwrap();
    rt.try_click(&key).unwrap();
    rt.frame(0.);
    let panel = rt
        .elements()
        .into_iter()
        .find(|element| {
            element.key.as_deref() == Some("client-overlay-phone-drawer")
        })
        .expect("drawer mounted by the alternate anchor");
    let [x, y, w, h] = panel.rect;
    assert!(
        x >= 8. && y >= 32. && x + w <= 390. - 12. && y + h <= 844. - 64.,
        "{:?}",
        panel.rect
    );
}

#[test]
fn client_phone_navigation_header_dispatches_the_existing_local_and_run_actions()
 {
    use heiko_ui_state::{
        pairing::{PairStep, PairingUpdate, Waiting},
        view::RunStatus,
    };
    let mut runner = RuneScreenRunner::new(state(), (390., 844.));
    let back = |runner: &mut RuneScreenRunner| {
        runner.state_mut().apply(ShellAction::GoBack);
        runner.invalidate();
        runner.settle();
    };

    click(&mut runner, "Search");
    assert!(runner.state().overlay.is_search());
    back(&mut runner);
    assert!(!runner.state().overlay.is_search());
    click(&mut runner, "New run");
    assert_eq!(runner.state().route_debug(), "NewRun");
    click(&mut runner, "Back");
    assert_eq!(
        runner.state().route_debug(),
        "Inbox { done: false, item: None }"
    );

    let run = RunId("removed-drawer-row".into());
    runner.state_mut().update_workspace(|workspace| {
        workspace
            .synced
            .runs
            .iter_mut()
            .find(|view| view.id == run)
            .unwrap()
            .status = RunStatus::Running;
        ((), workspace.navigate(Route::Run(run.clone())))
    });
    runner.invalidate();
    runner.settle();
    click(&mut runner, "Details");
    assert!(runner.state().overlay.is_inspector());
    back(&mut runner);
    assert!(!runner.state().overlay.is_inspector());
    assert!(
        runner
            .state()
            .with_workspace(|ws| ws.route() == &Route::Run(run.clone()))
    );
    assert!(runner.state_mut().take_workspace_events().is_empty());

    click(&mut runner, "Cancel");
    assert_eq!(
        runner.state_mut().take_workspace_events(),
        [WorkspaceEvent::Cancel { run: run.clone() }]
    );
    assert!(runner.state().is_cancelling_active_run());

    runner.state_mut().update_workspace(|workspace| {
        (
            (),
            workspace.apply_pairing(PairingUpdate::Unsent(vec![Waiting {
                id: 1,
                what: "Cancel this run".into(),
                run: Some(run),
                sends: 0,
            }])),
        )
    });
    runner.invalidate();
    runner.settle();
    click(&mut runner, "1 unsent");
    assert!(
        runner
            .state()
            .with_workspace(|ws| ws.route() == &Route::Pair(PairStep::Paired))
    );
    assert!(runner.state_mut().take_workspace_events().is_empty());
}

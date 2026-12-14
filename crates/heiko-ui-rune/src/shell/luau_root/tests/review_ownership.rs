use super::{harness::*, *};
use crate::shell::root::{Catalog as Roots, Choice};

fn seeded_review_state(width: f32, height: f32, phone: bool) -> RuneShellState {
    let mut state = workspace(width);
    state.window_size = (width, height);
    state.phone_preview = phone;
    let main_run =
        RunView::new(RunId("run-main".into()), "Main branch", "coder", "m")
            .in_project("work", "heiko");
    let fork_run =
        RunView::new(RunId("run-fork".into()), "Fork branch", "coder", "m")
            .in_project("work", "heiko");
    state.apply_host_update(&HostUpdate::History(vec![main_run, fork_run]), 0);
    state.select_workspace_project(&"work".into());
    state.take_workspace_events();
    state
}

#[test]
fn client_review_ownership_dual_root_plan_compare_ship_lifecycle_matches() {
    let mut roots = Roots::default();
    let installed = register_default_root(&mut roots);
    let body_fault =
        register_body_fallback_root(&mut roots, "faulted-review-root");

    let routes = [
        Route::Plan(RunId("run-main".into())),
        Route::Compare {
            main: RunId("run-main".into()),
            fork: RunId("run-fork".into()),
        },
        Route::PullRequest(RunId("run-main".into())),
    ];

    for (width, height, phone) in [(1280.0, 800.0, false), (390.0, 844.0, true)]
    {
        for route in &routes {
            let mut bundled_state = seeded_review_state(width, height, phone);
            bundled_state.navigate_workspace(route.clone());
            bundled_state.take_workspace_events();
            let mut bundled = RuneScreenRunner::with_root(
                bundled_state,
                (width, height),
                &roots,
                &Choice::Bundled,
            )
            .expect("mount bundled review route");
            bundled.settle();

            let mut luau_state = seeded_review_state(width, height, phone);
            luau_state.navigate_workspace(route.clone());
            luau_state.take_workspace_events();
            let mut luau = RuneScreenRunner::with_root(
                luau_state,
                (width, height),
                &roots,
                &Choice::Installed(installed.clone()),
            )
            .expect("mount luau review route");
            luau.settle();

            assert_luau_owned(&luau);
            assert_eq!(
                bundled.state().with_workspace(|ws| ws.route().clone()),
                luau.state().with_workspace(|ws| ws.route().clone()),
            );

            let mut fault_state = seeded_review_state(width, height, phone);
            fault_state.navigate_workspace(route.clone());
            let Err(err) = RuneScreenRunner::with_root(
                fault_state,
                (width, height),
                &roots,
                &Choice::Installed(body_fault.clone()),
            ) else {
                panic!("faulted review root must be rejected on {route:?}");
            };
            let summary = format!("{err:?}");
            assert!(
                summary.contains(
                    "plan, compare, and pull request routes cannot fall back to the legacy body"
                ),
                "unexpected rejection on {route:?}: {summary}"
            );
        }
    }
}

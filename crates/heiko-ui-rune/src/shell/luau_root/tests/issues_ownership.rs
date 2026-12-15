use std::collections::BTreeSet;

use heiko_ui_state::route::IssuesView;

use super::{harness::*, *};
use crate::shell::root::{Catalog as Roots, Choice};

#[test]
fn client_issues_ownership_dual_root_views_and_fault_rejection() {
    let mut roots = Roots::default();
    let installed = register_default_root(&mut roots);
    let body_fault =
        register_body_fallback_root(&mut roots, "faulted-issues-root");

    let routes = [
        Route::Issues {
            view: IssuesView::Board,
            column: None,
            filters: BTreeSet::new(),
        },
        Route::Issues {
            view: IssuesView::List,
            column: None,
            filters: BTreeSet::new(),
        },
        Route::Issues {
            view: IssuesView::Page(0),
            column: None,
            filters: BTreeSet::new(),
        },
        Route::Issue {
            issue: "issue-1".to_owned(),
        },
    ];

    for (width, height, phone) in [(1280.0, 800.0, false), (390.0, 844.0, true)]
    {
        for route in &routes {
            let mut bundled_state = workspace(width);
            bundled_state.window_size = (width, height);
            bundled_state.phone_preview = phone;
            bundled_state.navigate_workspace(route.clone());
            bundled_state.take_workspace_events();
            let mut bundled = RuneScreenRunner::with_root(
                bundled_state,
                (width, height),
                &roots,
                &Choice::Bundled,
            )
            .expect("mount bundled issues route");
            bundled.settle();

            let mut luau_state = workspace(width);
            luau_state.window_size = (width, height);
            luau_state.phone_preview = phone;
            luau_state.navigate_workspace(route.clone());
            luau_state.take_workspace_events();
            let mut luau = RuneScreenRunner::with_root(
                luau_state,
                (width, height),
                &roots,
                &Choice::Installed(installed.clone()),
            )
            .expect("mount luau issues route");
            luau.settle();

            let keys: BTreeSet<String> = luau
                .elements()
                .into_iter()
                .filter_map(|el| el.key)
                .collect();
            assert!(
                keys.contains("luau-window-root"),
                "{route:?} must mount luau-window-root"
            );
            assert!(
                !keys.contains("legacy-root-body"),
                "{route:?} must never mount legacy-root-body"
            );
            assert_eq!(
                bundled.state().with_workspace(|ws| ws.route().clone()),
                luau.state().with_workspace(|ws| ws.route().clone()),
            );

            let mut fault_state = workspace(width);
            fault_state.window_size = (width, height);
            fault_state.phone_preview = phone;
            fault_state.navigate_workspace(route.clone());
            let Err(err) = RuneScreenRunner::with_root(
                fault_state,
                (width, height),
                &roots,
                &Choice::Installed(body_fault.clone()),
            ) else {
                panic!("faulted root must be rejected on {route:?}");
            };
            let summary = format!("{err:?}");
            assert!(
                summary.contains(
                    "issues routes cannot fall back to the legacy body"
                ),
                "unexpected rejection on {route:?}: {summary}"
            );
        }
    }
}

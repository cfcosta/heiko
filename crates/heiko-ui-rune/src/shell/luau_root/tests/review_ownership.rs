use std::collections::{BTreeMap, BTreeSet};

use heiko_ui_client::{ApiVersion, ClientContribution, ContributionId};

use super::*;
use crate::shell::root::{Catalog as Roots, Choice};

fn load_default_root(roots: &mut Roots) -> ClientContribution {
    let manifest_dir = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR"));
    let src_dir = manifest_dir.join("../../client/default/src");
    let mut modules = BTreeMap::new();
    for entry in std::fs::read_dir(&src_dir).expect("read client/default/src") {
        let entry = entry.expect("dir entry");
        let path = entry.path();
        if path.extension().and_then(|e| e.to_str()) == Some("luau") {
            let name = path
                .file_stem()
                .and_then(|s| s.to_str())
                .expect("module stem")
                .to_owned();
            let source = std::fs::read_to_string(&path).expect("read luau");
            modules.insert(name, source);
        }
    }
    let id = ClientContribution {
        api: ApiVersion::V1,
        package: PackageId::new("heiko-default-root"),
        contribution: ContributionId::new("window"),
    };
    roots
        .register_luau(id.clone(), 1, modules, "client".to_owned())
        .expect("register heiko-default-root");
    id
}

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
    let installed = load_default_root(&mut roots);
    let body_fault = ClientContribution {
        api: ApiVersion::V1,
        package: PackageId::new("faulted-review-root"),
        contribution: ContributionId::new("window"),
    };
    roots
        .register_luau(
            body_fault.clone(),
            1,
            [(
                "client".to_owned(),
                r#"
local ui = require("heiko").ui
return ui.root { id = "window", render = function(_, _, body)
    return ui.stack({ body })
end }
"#
                .to_owned(),
            )]
            .into(),
            "client".to_owned(),
        )
        .expect("register faulted review root");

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

            let keys: BTreeSet<String> =
                luau.elements().into_iter().filter_map(|e| e.key).collect();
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

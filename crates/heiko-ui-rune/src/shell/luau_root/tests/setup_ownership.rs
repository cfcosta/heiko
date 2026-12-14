use std::collections::BTreeMap;

use heiko_ui_client::{ApiVersion, ClientContribution, ContributionId};
use heiko_ui_state::{pairing::PairStep, setup::SetupStep};

use super::{harness::*, *};
use crate::shell::root::{Catalog as Roots, Choice};

#[derive(Debug, PartialEq, Eq)]
struct StepSnapshot {
    route: Route,
    events: Vec<String>,
}

fn snapshot(runner: &mut RuneScreenRunner, is_luau: bool) -> StepSnapshot {
    if is_luau {
        assert_luau_owned(runner);
    }
    let route = runner.state().with_workspace(|ws| ws.route().clone());
    let events = runner
        .state_mut()
        .take_workspace_events()
        .into_iter()
        .map(|e| format!("{e:?}"))
        .collect();
    StepSnapshot { route, events }
}

fn run_setup_and_pairing_journey(
    choice: Choice,
    roots: &Roots,
) -> Vec<StepSnapshot> {
    let is_luau = matches!(choice, Choice::Installed(_));
    let mut steps = Vec::new();

    // 1. Setup Ready -> Skip to app + Models + Repositories on desktop.
    for route in [
        Route::Setup(SetupStep::Welcome),
        Route::Setup(SetupStep::Repos),
        Route::Setup(SetupStep::Ready),
        Route::Models,
        Route::Repositories,
    ] {
        let mut state = workspace(1280.0);
        state.window_size = (1280.0, 800.0);
        state.navigate_workspace(route);
        state.take_workspace_events();
        let mut runner =
            RuneScreenRunner::with_root(state, (1280.0, 800.0), roots, &choice)
                .expect("mount desktop setup route");
        runner.settle();
        steps.push(snapshot(&mut runner, is_luau));
    }

    // 2. Unpaired phone pairing flow: Welcome -> Scan -> Address -> Paired.
    for pair_step in [
        PairStep::Welcome,
        PairStep::Scan,
        PairStep::Address,
        PairStep::Paired,
    ] {
        let mut state = workspace(390.0);
        state.window_size = (390.0, 844.0);
        state.phone_preview = true;
        state.navigate_workspace(Route::Pair(pair_step));
        state.take_workspace_events();
        let mut runner =
            RuneScreenRunner::with_root(state, (390.0, 844.0), roots, &choice)
                .expect("mount phone pairing route");
        runner.settle();
        steps.push(snapshot(&mut runner, is_luau));
    }

    steps
}

#[test]
fn client_setup_ownership_dual_root_bootstrap_and_pairing_match() {
    let mut roots = Roots::default();
    let installed = register_default_root(&mut roots);

    let bundled = run_setup_and_pairing_journey(Choice::Bundled, &roots);
    let luau =
        run_setup_and_pairing_journey(Choice::Installed(installed), &roots);

    assert_eq!(bundled.len(), 9);
    assert_eq!(
        bundled, luau,
        "native bundled root and installed Luau root must match across setup, models, repos, and pairing"
    );
}

#[test]
fn client_setup_ownership_rejects_body_fallback_and_empty_pair_stack() {
    let mut roots = Roots::default();
    let body_fault =
        register_body_fallback_root(&mut roots, "faulted-setup-body-root");

    let empty_fault = ClientContribution {
        api: ApiVersion::V1,
        package: PackageId::new("faulted-pair-empty-root"),
        contribution: ContributionId::new("window"),
    };
    roots
        .register_luau(
            empty_fault.clone(),
            1,
            [(
                "client".to_owned(),
                r#"
local ui = require("heiko").ui
return ui.root { id = "window", render = function(_, _, _)
    return ui.stack({})
end }
"#
                .to_owned(),
            )]
            .into(),
            "client".to_owned(),
        )
        .expect("register empty fault root");

    for (width, height, phone) in [(1280.0, 800.0, false), (390.0, 844.0, true)]
    {
        for route in [
            Route::Setup(SetupStep::Welcome),
            Route::Pair(PairStep::Welcome),
            Route::Models,
            Route::Repositories,
        ] {
            let mut state = workspace(width);
            state.window_size = (width, height);
            state.phone_preview = phone;
            state.navigate_workspace(route.clone());
            let Err(err) = RuneScreenRunner::with_root(
                state,
                (width, height),
                &roots,
                &Choice::Installed(body_fault.clone()),
            ) else {
                panic!("body-fault root must be rejected on {route:?}");
            };
            let summary = format!("{err:?}");
            assert!(
                summary.contains(
                    "setup, pairing, models, and repository routes cannot fall back to the legacy body"
                ),
                "unexpected rejection on {route:?}: {summary}"
            );
        }

        let mut pair_state = workspace(width);
        pair_state.window_size = (width, height);
        pair_state.phone_preview = phone;
        pair_state.navigate_workspace(Route::Pair(PairStep::Address));
        let Err(err) = RuneScreenRunner::with_root(
            pair_state,
            (width, height),
            &roots,
            &Choice::Installed(empty_fault.clone()),
        ) else {
            panic!("empty-stack root must be rejected on Route::Pair");
        };
        let summary = format!("{err:?}");
        assert!(
            summary.contains(
                "setup, pairing, models, and repository routes cannot fall back to the legacy body"
            ),
            "unexpected empty-stack rejection on Route::Pair: {summary}"
        );
    }

    // Desktop heiko-phones/phones plugin page also rejects legacy body.
    let mut phones_state = workspace(1280.0);
    phones_state.window_size = (1280.0, 800.0);
    phones_state.navigate_workspace(Route::Plugin {
        plugin: "heiko-phones".to_owned(),
        page: "phones".to_owned(),
        params: BTreeMap::new(),
    });
    let Err(err) = RuneScreenRunner::with_root(
        phones_state,
        (1280.0, 800.0),
        &roots,
        &Choice::Installed(body_fault),
    ) else {
        panic!(
            "body-fault root must be rejected on desktop heiko-phones/phones"
        );
    };
    let summary = format!("{err:?}");
    assert!(
        summary.contains(
            "setup, pairing, models, and repository routes cannot fall back to the legacy body"
        ),
        "unexpected rejection on desktop heiko-phones/phones: {summary}"
    );
}

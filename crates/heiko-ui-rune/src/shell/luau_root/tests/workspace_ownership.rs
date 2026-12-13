use std::collections::{BTreeMap, BTreeSet};

use heiko_ui_client::{ApiVersion, ClientContribution, ContributionId};
use heiko_ui_state::project_workspace::{
    ConflictResolutionState,
    ProjectWorkspaceConflict,
    ProjectWorkspaceRun,
    ProjectWorkspaceSnapshot,
    WorkspaceRunStatus,
};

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

#[derive(Debug, PartialEq, Eq)]
struct WorkspaceStep {
    route: Route,
    revision: u64,
    events: Vec<String>,
}

fn run_workspace_modes(choice: Choice, roots: &Roots) -> Vec<WorkspaceStep> {
    let is_luau = matches!(choice, Choice::Installed(_));
    let mut state = workspace(1280.0);
    state.window_size = (1280.0, 800.0);
    state.select_workspace_project(&"work".into());
    state.navigate_workspace(Route::Workspace);
    state.take_workspace_events();

    let mut runner =
        RuneScreenRunner::with_root(state, (1280.0, 800.0), roots, &choice)
            .expect("mount workspace");
    runner.settle();

    let mut steps = Vec::new();
    let snapshots = [
        // 1. Empty no-repos mode.
        ProjectWorkspaceSnapshot {
            project: "work".into(),
            revision: 10,
            ..Default::default()
        },
        // 2. Clean / combined diff mode with runs.
        ProjectWorkspaceSnapshot {
            project: "work".into(),
            revision: 11,
            repo_names: vec!["heiko".to_owned()],
            runs: vec![ProjectWorkspaceRun {
                run: RunId("run-ws-1".into()),
                title: "Workspace parity run".to_owned(),
                status: WorkspaceRunStatus::InProgress,
                running: true,
                excluded: false,
                touched_repos: vec!["heiko".to_owned()],
                conflicted: false,
            }],
            ..Default::default()
        },
        // 3. Conflicts mode.
        ProjectWorkspaceSnapshot {
            project: "work".into(),
            revision: 12,
            repo_names: vec!["heiko".to_owned()],
            conflicts: vec![ProjectWorkspaceConflict {
                repo: "heiko".to_owned(),
                path: "src/lib.rs".to_owned(),
                colliding_runs: vec![RunId("run-ws-1".into())],
                resolution_state: ConflictResolutionState::ReadyToApply,
                diff: None,
            }],
            ..Default::default()
        },
    ];

    for view in snapshots {
        let rev = view.revision;
        runner.state_mut().apply_host_update(
            &HostUpdate::ProjectWorkspace(Box::new(view)),
            0,
        );
        runner.invalidate();
        runner.settle();
        if is_luau {
            let keys: BTreeSet<String> = runner
                .elements()
                .into_iter()
                .filter_map(|e| e.key)
                .collect();
            assert!(
                keys.contains("luau-window-root"),
                "workspace revision {rev} must mount luau-window-root"
            );
            assert!(
                !keys.contains("legacy-root-body"),
                "workspace revision {rev} must never mount legacy-root-body"
            );
        }
        let route = runner.state().with_workspace(|ws| ws.route().clone());
        let events = runner
            .state_mut()
            .take_workspace_events()
            .into_iter()
            .map(|e| format!("{e:?}"))
            .collect();
        steps.push(WorkspaceStep {
            route,
            revision: rev,
            events,
        });
    }

    steps
}

#[test]
fn client_workspace_ownership_dual_root_modes_and_failure_schedules_match() {
    let mut roots = Roots::default();
    let installed = load_default_root(&mut roots);

    let bundled = run_workspace_modes(Choice::Bundled, &roots);
    let luau = run_workspace_modes(Choice::Installed(installed), &roots);

    assert_eq!(bundled.len(), 3);
    assert_eq!(
        bundled, luau,
        "native bundled root and installed Luau root must match across all workspace modes"
    );

    // Faulted Luau root returning `body` is rejected on Route::Workspace across Desktop and Phone.
    let body_fault = ClientContribution {
        api: ApiVersion::V1,
        package: PackageId::new("faulted-workspace-root"),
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
        .expect("register faulted workspace root");

    for (width, height, phone) in [(1280.0, 800.0, false), (390.0, 844.0, true)]
    {
        let mut state = workspace(width);
        state.window_size = (width, height);
        state.phone_preview = phone;
        state.navigate_workspace(Route::Workspace);
        let Err(err) = RuneScreenRunner::with_root(
            state,
            (width, height),
            &roots,
            &Choice::Installed(body_fault.clone()),
        ) else {
            panic!("faulted workspace root must be rejected");
        };
        let summary = format!("{err:?}");
        assert!(
            summary.contains(
                "workspace route cannot fall back to the legacy body"
            ),
            "unexpected rejection on Route::Workspace: {summary}"
        );
    }
}

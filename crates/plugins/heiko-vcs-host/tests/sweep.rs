//! A sweep on a real checkout (`docs/reference/vcs.md`, "Sweeping at
//! start"): what a kept run has stays, what a landed run left goes with
//! its commits kept, a discarded run's commits go with its workspace and
//! head, and a workspace or head no run owns goes. Sweeping again finds
//! nothing.

#![allow(
    clippy::disallowed_methods,
    reason = "a test is a synchronous entry point (ADR 0028)"
)]

use heiko_agent::tool::RunId;
use heiko_testing::block_on_io as block_on;
use heiko_ui_plugin::vcs::{Keep, Owner, Standing};
use heiko_vcs_host::{CheckoutRepo, Head, MAIN_WORKSPACE, Vcs};
use jj_lib::{
    backend::ChangeId,
    default_backend_factories::{
        default_backend_factories,
        default_working_copy_factories,
    },
    repo::Repo as _,
};

use crate::common;

/// A run's workspace `name` on trunk, with `file` committed under the
/// run's head. Returns the commit's change id.
fn run_with_commit(
    checkout: &CheckoutRepo,
    run: &str,
    name: &str,
    file: &str,
) -> (Vcs, String) {
    let vcs = checkout
        .add_workspace(name, &checkout.trunk().unwrap())
        .unwrap();
    std::fs::write(checkout.workspace_dir(name).join(file), "x\n").unwrap();
    let committed =
        block_on(vcs.commit_all(format!("feat: {file}"), head(run))).unwrap();
    (vcs, committed.change_id)
}

fn head(run: &str) -> Head {
    Head::Run(RunId(run.into()))
}

/// Whether a visible commit holds the change `change` (reverse hex).
fn visible(checkout: &CheckoutRepo, change: &str) -> bool {
    let settings = jj_lib::settings::UserSettings::from_config_and_home_dir(
        jj_lib::config::StackedConfig::with_defaults(),
        None,
    )
    .unwrap();
    let workspace = jj_lib::workspace::WorkspaceLoaderFactory::create(
        &jj_lib::workspace::DefaultWorkspaceLoaderFactory,
        checkout.main_dir(),
    )
    .unwrap()
    .load(
        &settings,
        &default_backend_factories(),
        &default_working_copy_factories(),
    )
    .unwrap();
    let repo = block_on(workspace.repo_loader().load_at_head(None)).unwrap();
    let change = ChangeId::try_from_reverse_hex(change).unwrap();
    block_on(repo.resolve_change_id(&change))
        .unwrap()
        .is_some_and(|targets| targets.visible_with_offsets().next().is_some())
}

#[test]
fn a_sweep_takes_what_no_kept_run_has() {
    let home = tempfile::tempdir().unwrap();
    let checkout = common::checkout(home.path());
    let (_kept, kept_change) = run_with_commit(&checkout, "k", "wk", "k.txt");
    let (_landed, landed_change) =
        run_with_commit(&checkout, "l", "wl", "l.txt");
    let (_dropped, dropped_change) =
        run_with_commit(&checkout, "d", "wd", "d.txt");
    // The dropped run left work in `@` too, and a workspace and head
    // belong to a run the store no longer has.
    std::fs::write(checkout.workspace_dir("wd").join("more.txt"), "y\n")
        .unwrap();
    let (_stray, stray_change) =
        run_with_commit(&checkout, "gone", "stray", "s.txt");

    let main = Keep::Workspace(MAIN_WORKSPACE.to_owned());
    let owner = |run: &str, standing, workspace: &str| Owner {
        run: run.to_owned(),
        standing,
        workspaces: vec![workspace.to_owned()],
        keep: main.clone(),
    };
    let owners = [
        owner("k", Standing::Kept, "wk"),
        owner("l", Standing::Landed, "wl"),
        owner("d", Standing::Discarded, "wd"),
    ];
    let sweep = checkout.plan_sweep(&owners).unwrap();
    assert_eq!(sweep.forget, ["stray", "wd", "wl"]);
    let names = |runs: &[&str]| -> Vec<String> {
        runs.iter().map(|run| head(run).to_string()).collect()
    };
    assert_eq!(sweep.remove, names(&["d", "gone", "l"]));
    assert_eq!(sweep.abandon.len(), 1);
    checkout.sweep(&sweep).unwrap();

    assert_eq!(checkout.workspaces().unwrap(), ["wk"]);
    assert_eq!(checkout.run_heads().unwrap(), names(&["k"]));
    assert!(checkout.head(&head("k")).unwrap().is_some());
    for gone in ["d", "gone", "l"] {
        assert_eq!(checkout.head(&head(gone)).unwrap(), None, "{gone}");
    }
    for gone in ["wd", "wl", "stray"] {
        assert!(!checkout.workspace_dir(gone).exists(), "{gone}");
    }
    assert!(checkout.main_dir().to_owned().exists());
    // Only the discarded run's commits went.
    assert!(visible(&checkout, &kept_change));
    assert!(visible(&checkout, &landed_change));
    assert!(
        visible(&checkout, &stray_change),
        "a gone run's are not known"
    );
    assert!(!visible(&checkout, &dropped_change));
    // Done once, there is nothing left to do.
    assert!(checkout.plan_sweep(&owners).unwrap().is_empty());
    // Every operation, the sweep's included, is heiko's.
    let mut log = common::ops::OpLog::open(
        &checkout.main_dir().to_owned().join(".jj/repo"),
    );
    common::ops::assert_all_heikos(&mut log, "the sweep");
}

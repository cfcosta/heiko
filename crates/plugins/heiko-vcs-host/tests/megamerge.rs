//! Deterministic integration tests for the project megamerge workspace engine
//! (`docs/decisions/0078-always-on-project-megamerge-workspace.md`).

#![allow(
    clippy::disallowed_methods,
    reason = "a test is a synchronous entry point (ADR 0028)"
)]

use std::{
    collections::BTreeSet,
    os::unix::fs::MetadataExt as _,
    path::{Path, PathBuf},
    sync::{Arc, OnceLock},
};

use heiko_agent::{
    plugin::Plugin as _,
    tool::{AgentTool, RunId, ToolCtx},
};
use heiko_testing::{block_on, block_on_io, git::git};
use heiko_ui_plugin::{
    ProjectId,
    vcs::{ChangeKind, FileChange, Keep, Owner, Standing},
};
use heiko_vcs_host::{
    AttributedFileChange,
    Checkout,
    CheckoutRepo,
    ExtractToRunOutcome,
    Head,
    Identity,
    MEGAMERGE_HEAD_PREFIX,
    MegamergeConflict,
    MoveToRunOutcome,
    MoveToRunPreflight,
    UpdateFrom,
    Vcs,
    VcsPlugin,
    megamerge_workspace_name,
};
use serde_json::json;

use crate::common;

fn run_id(name: &str) -> RunId {
    RunId(name.into())
}

fn project_id(name: &str) -> ProjectId {
    ProjectId(name.to_owned())
}

fn seeded_checkout(
    home: &Path,
    files: &'static [(&'static str, &'static str)],
) -> CheckoutRepo {
    // Use a fast shared seed for the default 3-file base, or build directly
    // when a test asks for a custom initial tree.
    static DEFAULT_FILES: [(&str, &str); 3] = [
        ("auth.rs", "main\n"),
        ("ui.rs", "main\n"),
        ("readme.md", "main\n"),
    ];
    static TEMPLATE: OnceLock<tempfile::TempDir> = OnceLock::new();
    if files == DEFAULT_FILES {
        let template = TEMPLATE
            .get_or_init(|| {
                let root = tempfile::tempdir().unwrap();
                let _ = common::checkout_with(root.path(), &DEFAULT_FILES);
                root
            })
            .path();
        return common::open_seeded_checkout(template, home);
    }
    common::checkout_with(home, files)
}

fn megamerge_dir(home: &Path, project: &ProjectId) -> PathBuf {
    home.join("projects")
        .join(&project.0)
        .join("workspace")
        .join("repo")
}

fn start_run(checkout: &CheckoutRepo, name: &str) -> (RunId, PathBuf, Vcs) {
    let trunk = checkout.trunk().unwrap();
    let vcs = checkout.add_workspace(name, &trunk).unwrap();
    let dir = checkout.workspace_dir(name);
    (run_id(name), dir, vcs)
}

fn commit_in_run(
    vcs: &Vcs,
    run: &RunId,
    dir: &Path,
    edits: &[(&str, Option<&str>)],
    message: &str,
) -> String {
    for (path, content) in edits {
        let file = dir.join(path);
        match content {
            Some(text) => {
                std::fs::create_dir_all(file.parent().unwrap()).unwrap();
                std::fs::write(&file, text).unwrap();
            }
            None => {
                let _ = std::fs::remove_file(&file);
            }
        }
    }
    block_on(vcs.commit_all(message.to_owned(), Head::Run(run.clone())))
        .unwrap()
        .commit_id
}

fn gix_dirty_paths(workdir: &Path) -> BTreeSet<String> {
    let repo = gix::open(workdir).unwrap();
    let items = repo
        .status(gix::progress::Discard)
        .unwrap()
        .untracked_files(gix::status::UntrackedFiles::Files)
        .index_worktree_rewrites(None)
        .tree_index_track_renames(
            gix::status::tree_index::TrackRenames::Disabled,
        )
        .into_iter(Vec::new())
        .unwrap();
    let mut paths = BTreeSet::new();
    for item in items {
        match item.unwrap() {
            gix::status::Item::TreeIndex(change) => {
                paths.insert(
                    String::from_utf8_lossy(change.location().as_ref())
                        .into_owned(),
                );
            }
            gix::status::Item::IndexWorktree(item) => {
                if item.summary().is_some() {
                    paths.insert(
                        String::from_utf8_lossy(item.rela_path().as_ref())
                            .into_owned(),
                    );
                }
            }
        }
    }
    paths
}

#[test]
fn parallel_runs_integrate_and_ignore_uncommitted_run_wip() {
    let home = tempfile::tempdir().unwrap();
    let checkout = seeded_checkout(
        home.path(),
        &[
            ("auth.rs", "main\n"),
            ("ui.rs", "main\n"),
            ("readme.md", "main\n"),
        ],
    );
    let project = project_id("proj-1");
    let mm_dir = megamerge_dir(home.path(), &project);

    let (run_a, dir_a, vcs_a) = start_run(&checkout, "run-a");
    let (run_b, dir_b, vcs_b) = start_run(&checkout, "run-b");

    let head_a = commit_in_run(
        &vcs_a,
        &run_a,
        &dir_a,
        &[("auth.rs", Some("auth from run-a\n"))],
        "feat(auth): update auth",
    );
    // Write uncommitted WIP into `run-a`'s `@` and even snapshot the turn:
    // `M` merges committed heads (`Head::Run`) only and must ignore `run-a@`.
    std::fs::write(dir_a.join("wip.rs"), "half-written turn wip\n").unwrap();
    std::fs::write(dir_a.join("auth.rs"), "uncommitted auth rewrite\n")
        .unwrap();
    let snap =
        block_on(vcs_a.end_turn(Head::Run(run_a.clone()), None)).unwrap();
    assert_eq!(snap.head, head_a);

    let head_b = commit_in_run(
        &vcs_b,
        &run_b,
        &dir_b,
        &[("ui.rs", Some("ui from run-b\n"))],
        "feat(ui): update ui",
    );

    let status = checkout
        .refresh_megamerge(&project, &mm_dir, &[run_a.clone(), run_b.clone()])
        .unwrap();

    assert_eq!(
        std::fs::read_to_string(mm_dir.join("auth.rs")).unwrap(),
        "auth from run-a\n"
    );
    assert_eq!(
        std::fs::read_to_string(mm_dir.join("ui.rs")).unwrap(),
        "ui from run-b\n"
    );
    assert_eq!(
        std::fs::read_to_string(mm_dir.join("readme.md")).unwrap(),
        "main\n"
    );
    assert!(!mm_dir.join("wip.rs").exists());

    assert_eq!(
        status.included_parents,
        vec![(run_a.clone(), head_a.clone()), (run_b.clone(), head_b)]
    );
    assert!(status.conflicts.is_empty());
    assert!(status.dirty_changes.is_empty());
    assert_eq!(status.user_commits_above_m, 0);
    assert_eq!(
        status.combined_changes,
        vec![
            AttributedFileChange {
                change: FileChange {
                    path: "auth.rs".to_owned(),
                    kind: ChangeKind::Modified,
                },
                touched_by: vec![run_a.clone()],
            },
            AttributedFileChange {
                change: FileChange {
                    path: "ui.rs".to_owned(),
                    kind: ChangeKind::Modified,
                },
                touched_by: vec![run_b.clone()],
            },
        ]
    );
    assert!(
        !checkout
            .is_ancestor(&status.megamerge_commit_id, &head_a)
            .unwrap()
    );

    // Once `run-a` commits its WIP, the next refresh brings it into `M`.
    block_on(
        vcs_a.commit_all("feat(auth): finish wip", Head::Run(run_a.clone())),
    )
    .unwrap();
    let status2 = checkout
        .refresh_megamerge(&project, &mm_dir, &[run_a.clone(), run_b.clone()])
        .unwrap();
    assert_eq!(
        std::fs::read_to_string(mm_dir.join("auth.rs")).unwrap(),
        "uncommitted auth rewrite\n"
    );
    assert_eq!(
        std::fs::read_to_string(mm_dir.join("wip.rs")).unwrap(),
        "half-written turn wip\n"
    );
    assert_eq!(status2.megamerge_change_id, status.megamerge_change_id);
}

#[test]
fn refresh_is_idempotent_and_preserves_untouched_file_mtimes_and_inodes() {
    let home = tempfile::tempdir().unwrap();
    let checkout =
        seeded_checkout(home.path(), &[("a.txt", "a0\n"), ("b.txt", "b0\n")]);
    let project = project_id("proj-idem");
    let mm_dir = megamerge_dir(home.path(), &project);

    let (run_a, dir_a, vcs_a) = start_run(&checkout, "run-a");
    let (run_b, dir_b, vcs_b) = start_run(&checkout, "run-b");
    commit_in_run(&vcs_a, &run_a, &dir_a, &[("a.txt", Some("a1\n"))], "a1");
    commit_in_run(&vcs_b, &run_b, &dir_b, &[("b.txt", Some("b1\n"))], "b1");

    let included = vec![run_a.clone(), run_b.clone()];
    let first = checkout
        .refresh_megamerge(&project, &mm_dir, &included)
        .unwrap();

    let mut log =
        common::ops::OpLog::open(&checkout.main_dir().join(".jj/repo"));
    common::ops::assert_all_heikos(&mut log, "initial megamerge setup");

    let b_meta_before = std::fs::metadata(mm_dir.join("b.txt")).unwrap();
    let b_mtime_before = b_meta_before.modified().unwrap();
    let b_ino_before = b_meta_before.ino();

    // Repeat refresh with no parent or disk changes must write ZERO jj ops
    // and touch ZERO files on disk.
    let second = checkout
        .refresh_megamerge(&project, &mm_dir, &included)
        .unwrap();
    assert_eq!(second, first);
    assert!(
        log.new_ops().is_empty(),
        "idempotent refresh must write zero jj operations"
    );
    let b_meta_repeat = std::fs::metadata(mm_dir.join("b.txt")).unwrap();
    assert_eq!(b_meta_repeat.modified().unwrap(), b_mtime_before);
    assert_eq!(b_meta_repeat.ino(), b_ino_before);

    // When `run-a` commits `a.txt = a2`, incremental checkout updates `a.txt`
    // while preserving `b.txt`'s exact `mtime` and inode.
    commit_in_run(&vcs_a, &run_a, &dir_a, &[("a.txt", Some("a2\n"))], "a2");
    let third = checkout
        .refresh_megamerge(&project, &mm_dir, &included)
        .unwrap();
    assert_eq!(
        std::fs::read_to_string(mm_dir.join("a.txt")).unwrap(),
        "a2\n"
    );
    assert_ne!(third.megamerge_commit_id, first.megamerge_commit_id);
    assert_eq!(third.megamerge_change_id, first.megamerge_change_id);

    let b_meta_after = std::fs::metadata(mm_dir.join("b.txt")).unwrap();
    assert_eq!(b_meta_after.modified().unwrap(), b_mtime_before);
    assert_eq!(b_meta_after.ino(), b_ino_before);
    common::ops::assert_all_heikos(&mut log, "incremental refresh");
}

#[test]
fn colocated_git_worktree_shows_only_user_changes_above_megamerge() {
    let home = tempfile::tempdir().unwrap();
    let checkout = seeded_checkout(
        home.path(),
        &[
            ("auth.rs", "main\n"),
            ("ui.rs", "main\n"),
            ("readme.md", "main\n"),
        ],
    );
    let project = project_id("proj-git");
    let mm_dir = megamerge_dir(home.path(), &project);

    let (run_a, dir_a, vcs_a) = start_run(&checkout, "run-a");
    let (run_b, dir_b, vcs_b) = start_run(&checkout, "run-b");
    let (run_c, dir_c, vcs_c) = start_run(&checkout, "run-c");

    commit_in_run(
        &vcs_a,
        &run_a,
        &dir_a,
        &[("auth.rs", Some("octopus arm a\n"))],
        "arm a",
    );
    commit_in_run(
        &vcs_b,
        &run_b,
        &dir_b,
        &[("ui.rs", Some("octopus arm b\n"))],
        "arm b",
    );
    commit_in_run(
        &vcs_c,
        &run_c,
        &dir_c,
        &[("readme.md", Some("octopus arm c\n"))],
        "arm c",
    );

    let included = vec![run_a, run_b, run_c];
    let status = checkout
        .refresh_megamerge(&project, &mm_dir, &included)
        .unwrap();
    assert_eq!(status.included_parents.len(), 3);

    // Git `HEAD` in the colocated worktree points at `M`, and both `gix` and
    // `git status` report a completely clean tree across the 3-parent octopus merge.
    let git_repo = gix::open(&mm_dir).unwrap();
    assert_eq!(
        git_repo.head_id().unwrap().to_string(),
        status.megamerge_commit_id
    );
    assert!(gix_dirty_paths(&mm_dir).is_empty());
    let porcelain_clean =
        git(&mm_dir, &["status", "--porcelain", "--untracked-files=all"]);
    assert!(
        porcelain_clean.is_empty(),
        "expected clean git status, got: {porcelain_clean}"
    );

    // Edit `x.txt` (new) and `auth.rs` (modified) in `megamerge@`: Git shows
    // ONLY those user edits, never the underlying octopus parent diffs or `.jj/`.
    std::fs::write(mm_dir.join("x.txt"), "user scratch file\n").unwrap();
    std::fs::write(
        mm_dir.join("auth.rs"),
        "octopus arm a + user quick tweak\n",
    )
    .unwrap();

    let expected = BTreeSet::from(["auth.rs".to_owned(), "x.txt".to_owned()]);
    assert_eq!(gix_dirty_paths(&mm_dir), expected);

    let snapped = checkout
        .snapshot_megamerge(&project, &mm_dir, &included)
        .unwrap();
    assert_eq!(
        snapped
            .dirty_changes
            .iter()
            .map(|c| c.path.clone())
            .collect::<BTreeSet<_>>(),
        expected
    );
    assert_eq!(gix_dirty_paths(&mm_dir), expected);
}

#[test]
fn external_jj_commit_stack_above_megamerge_survives_refresh_and_routes_whole()
{
    let home = tempfile::tempdir().unwrap();
    let checkout = seeded_checkout(
        home.path(),
        &[
            ("auth.rs", "main\n"),
            ("ui.rs", "main\n"),
            ("readme.md", "main\n"),
        ],
    );
    let project = project_id("proj-stack");
    let mm_dir = megamerge_dir(home.path(), &project);

    let (run_a, dir_a, vcs_a) = start_run(&checkout, "run-a");
    let (run_b, dir_b, vcs_b) = start_run(&checkout, "run-b");
    commit_in_run(
        &vcs_a,
        &run_a,
        &dir_a,
        &[("auth.rs", Some("auth v1\n"))],
        "auth v1",
    );
    commit_in_run(
        &vcs_b,
        &run_b,
        &dir_b,
        &[("ui.rs", Some("ui v1\n"))],
        "ui v1",
    );
    let included = vec![run_a.clone(), run_b.clone()];
    let initial = checkout
        .refresh_megamerge(&project, &mm_dir, &included)
        .unwrap();

    // User creates a committed `wip` change inside the megamerge workspace
    // (`M -> wip -> @`) and also leaves uncommitted work in `@`.
    std::fs::write(mm_dir.join("step1.txt"), "committed in workspace\n")
        .unwrap();
    let mm_vcs = block_on_io(Vcs::open(&mm_dir, Identity::default())).unwrap();
    let commit_tool: Arc<dyn AgentTool> = VcsPlugin::new(mm_vcs)
        .tools()
        .into_iter()
        .find(|tool| tool.name() == "vcs_commit")
        .unwrap();
    block_on_io(commit_tool.call(
        json!({ "message": "local wip commit" }),
        ToolCtx::detached(),
    ))
    .unwrap();
    std::fs::write(mm_dir.join("step2.txt"), "uncommitted in @\n").unwrap();

    // `Head::Megamerge` must still point at `M`, not `wip` (`@-`).
    assert_eq!(
        checkout.head(&Head::Megamerge(project.clone())).unwrap(),
        Some(initial.megamerge_commit_id.clone())
    );
    let snapped = checkout
        .snapshot_megamerge(&project, &mm_dir, &included)
        .unwrap();
    assert_eq!(snapped.user_commits_above_m, 1);
    assert_eq!(snapped.dirty_changes.len(), 2);

    // `run-a` advances -> `refresh_megamerge` rewrites `M` and rebases `wip -> @` intact!
    commit_in_run(
        &vcs_a,
        &run_a,
        &dir_a,
        &[("auth.rs", Some("auth v2\n"))],
        "auth v2",
    );
    let refreshed = checkout
        .refresh_megamerge(&project, &mm_dir, &included)
        .unwrap();
    assert_eq!(refreshed.user_commits_above_m, 1);
    assert_eq!(
        std::fs::read_to_string(mm_dir.join("auth.rs")).unwrap(),
        "auth v2\n"
    );
    assert_eq!(
        std::fs::read_to_string(mm_dir.join("step1.txt")).unwrap(),
        "committed in workspace\n"
    );
    assert_eq!(
        std::fs::read_to_string(mm_dir.join("step2.txt")).unwrap(),
        "uncommitted in @\n"
    );

    // `move_megamerge_to_run` folds the entire `M..=@` stack (`wip` + `@`)
    // into one clean minted commit on `run-b` and resets `megamerge@` to empty.
    let outcome = checkout
        .move_megamerge_to_run(
            &project,
            &mm_dir,
            &run_b,
            Some(&dir_b),
            "feat: route whole stack to run-b",
            &included,
            None,
        )
        .unwrap();
    let MoveToRunOutcome::Moved {
        commit_id,
        paths,
        status,
        ..
    } = outcome
    else {
        panic!("expected Moved, got {outcome:?}");
    };
    assert_eq!(paths, vec!["step1.txt".to_owned(), "step2.txt".to_owned()]);
    assert_eq!(status.user_commits_above_m, 0);
    assert!(status.dirty_changes.is_empty());
    assert_eq!(checkout.head(&Head::Run(run_b)).unwrap(), Some(commit_id));
    assert_eq!(
        std::fs::read_to_string(dir_b.join("step1.txt")).unwrap(),
        "committed in workspace\n"
    );
    assert_eq!(
        std::fs::read_to_string(dir_b.join("step2.txt")).unwrap(),
        "uncommitted in @\n"
    );
    assert_eq!(
        std::fs::read_to_string(mm_dir.join("step1.txt")).unwrap(),
        "committed in workspace\n"
    );
    assert_eq!(
        std::fs::read_to_string(mm_dir.join("step2.txt")).unwrap(),
        "uncommitted in @\n"
    );
}

#[test]
fn three_run_conflict_resolution_survives_parent_commit_and_prunes_on_exclude()
{
    let home = tempfile::tempdir().unwrap();
    let checkout = seeded_checkout(
        home.path(),
        &[
            ("auth.rs", "main\n"),
            ("ui.rs", "main\n"),
            ("readme.md", "main\n"),
        ],
    );
    let project = project_id("proj-3run");
    let mm_dir = megamerge_dir(home.path(), &project);

    let (run_a, dir_a, vcs_a) = start_run(&checkout, "run-a");
    let (run_b, dir_b, vcs_b) = start_run(&checkout, "run-b");
    let (run_c, dir_c, vcs_c) = start_run(&checkout, "run-c");

    let head_a1 = commit_in_run(
        &vcs_a,
        &run_a,
        &dir_a,
        &[("auth.rs", Some("run-a\n"))],
        "a: auth",
    );
    let head_b1 = commit_in_run(
        &vcs_b,
        &run_b,
        &dir_b,
        &[("auth.rs", Some("run-b\n")), ("ui.rs", Some("run-b\n"))],
        "b: auth + ui",
    );
    commit_in_run(
        &vcs_c,
        &run_c,
        &dir_c,
        &[("ui.rs", Some("run-c\n"))],
        "c: ui",
    );

    let all_three = vec![run_a.clone(), run_b.clone(), run_c.clone()];
    let initial = checkout
        .refresh_megamerge(&project, &mm_dir, &all_three)
        .unwrap();
    assert_eq!(
        initial.conflicts,
        vec![
            MegamergeConflict {
                path: "auth.rs".to_owned(),
                colliding_runs: vec![run_a.clone(), run_b.clone()],
                resolution_state:
                    heiko_vcs_host::megamerge::ConflictResolutionState::Unresolved,
            },
            MegamergeConflict {
                path: "ui.rs".to_owned(),
                colliding_runs: vec![run_b.clone(), run_c.clone()],
                resolution_state:
                    heiko_vcs_host::megamerge::ConflictResolutionState::Unresolved,
            },
        ]
    );

    // Resolve `auth.rs` (`A × B`) in `M`, leaving `ui.rs` (`B × C`) unresolved.
    std::fs::write(mm_dir.join("auth.rs"), "resolved a+b\n").unwrap();
    let resolved = checkout
        .resolve_megamerge_from_working_copy(
            &project,
            &mm_dir,
            &all_three,
            &["auth.rs".to_owned()],
            None,
        )
        .unwrap();
    assert!(resolved.dirty_changes.is_empty());
    assert_eq!(
        resolved.conflicts,
        vec![MegamergeConflict {
            path: "ui.rs".to_owned(),
            colliding_runs: vec![run_b.clone(), run_c.clone()],
            resolution_state:
                heiko_vcs_host::megamerge::ConflictResolutionState::Unresolved,
        }]
    );
    // Resolution lives strictly in `M` and never leaks into `run-a` or `run-b`.
    assert!(
        !checkout
            .is_ancestor(&resolved.megamerge_commit_id, &head_a1)
            .unwrap()
    );
    assert!(
        !checkout
            .is_ancestor(&resolved.megamerge_commit_id, &head_b1)
            .unwrap()
    );

    // `run-a` commits to `readme.md`: `auth.rs` resolution must survive!
    commit_in_run(
        &vcs_a,
        &run_a,
        &dir_a,
        &[("readme.md", Some("readme from a\n"))],
        "a: readme",
    );
    let after_a_commit = checkout
        .refresh_megamerge(&project, &mm_dir, &all_three)
        .unwrap();
    assert_eq!(
        std::fs::read_to_string(mm_dir.join("auth.rs")).unwrap(),
        "resolved a+b\n"
    );
    assert_eq!(
        std::fs::read_to_string(mm_dir.join("readme.md")).unwrap(),
        "readme from a\n"
    );
    assert_eq!(
        after_a_commit.conflicts,
        vec![MegamergeConflict {
            path: "ui.rs".to_owned(),
            colliding_runs: vec![run_b.clone(), run_c.clone()],
            resolution_state:
                heiko_vcs_host::megamerge::ConflictResolutionState::Unresolved,
        }]
    );

    // Exclude `run-a`: `auth.rs` snaps cleanly to `run-b`'s `"run-b\n"` with
    // zero phantom conflict and zero trace of `run-a`, while `ui.rs` still
    // reports `B × C`!
    let without_a = vec![run_b.clone(), run_c.clone()];
    let after_exclude = checkout
        .refresh_megamerge(&project, &mm_dir, &without_a)
        .unwrap();
    assert_eq!(
        std::fs::read_to_string(mm_dir.join("auth.rs")).unwrap(),
        "run-b\n"
    );
    assert_eq!(
        std::fs::read_to_string(mm_dir.join("readme.md")).unwrap(),
        "main\n"
    );
    assert_eq!(
        after_exclude.conflicts,
        vec![MegamergeConflict {
            path: "ui.rs".to_owned(),
            colliding_runs: vec![run_b.clone(), run_c.clone()],
            resolution_state:
                heiko_vcs_host::megamerge::ConflictResolutionState::Unresolved,
        }]
    );

    // Path-scoped resolution (#9): resolving `ui.rs` folds ONLY `ui.rs` into
    // `M`, leaving unrelated dirty edits (`readme.md`) in `Your changes` so
    // excluding `C` snaps `ui.rs` back to `B` without dropping `readme.md`.
    std::fs::write(mm_dir.join("ui.rs"), "resolved b+c\n").unwrap();
    std::fs::write(mm_dir.join("readme.md"), "unrelated local edit\n").unwrap();
    let resolved_ui = checkout
        .resolve_megamerge_from_working_copy(
            &project,
            &mm_dir,
            &without_a,
            &["ui.rs".to_owned()],
            None,
        )
        .unwrap();
    assert!(resolved_ui.conflicts.is_empty());
    assert_eq!(
        resolved_ui
            .dirty_changes
            .iter()
            .map(|c| c.path.as_str())
            .collect::<Vec<_>>(),
        vec!["readme.md"]
    );
    assert_eq!(
        std::fs::read_to_string(mm_dir.join("readme.md")).unwrap(),
        "unrelated local edit\n"
    );

    // `run-b` commits an unrelated file -> `readme.md` stays in `Your changes`.
    commit_in_run(
        &vcs_b,
        &run_b,
        &dir_b,
        &[("extra.rs", Some("from b\n"))],
        "b: extra",
    );
    let survives = checkout
        .refresh_megamerge(&project, &mm_dir, &without_a)
        .unwrap();
    assert!(survives.conflicts.is_empty());
    assert_eq!(
        std::fs::read_to_string(mm_dir.join("readme.md")).unwrap(),
        "unrelated local edit\n"
    );

    // Excluding `C` snaps `ui.rs` back to `B` while preserving `readme.md` in
    // `Your changes`.
    let only_b = checkout
        .refresh_megamerge(&project, &mm_dir, std::slice::from_ref(&run_b))
        .unwrap();
    assert!(only_b.conflicts.is_empty());
    assert_eq!(
        std::fs::read_to_string(mm_dir.join("ui.rs")).unwrap(),
        "run-b\n"
    );
    assert_eq!(
        std::fs::read_to_string(mm_dir.join("readme.md")).unwrap(),
        "unrelated local edit\n"
    );
    assert_eq!(
        only_b
            .dirty_changes
            .iter()
            .map(|c| c.path.as_str())
            .collect::<Vec<_>>(),
        vec!["readme.md"]
    );
}

#[test]
fn move_to_run_mints_commit_on_zero_commit_and_multi_commit_runs_and_refuses_sibling_collision()
 {
    let home = tempfile::tempdir().unwrap();
    let checkout = seeded_checkout(
        home.path(),
        &[
            ("auth.rs", "main\n"),
            ("ui.rs", "main\n"),
            ("readme.md", "main\n"),
        ],
    );
    let trunk_before = checkout.trunk().unwrap();
    let project = project_id("proj-move");
    let mm_dir = megamerge_dir(home.path(), &project);

    // `run-zero` has a workspace on `trunk` and 0 commits of its own.
    let (run_zero, dir_zero, _vcs_zero) = start_run(&checkout, "run-zero");
    // `run-multi` has 2 distinct commits on its stack.
    let (run_multi, dir_multi, vcs_multi) = start_run(&checkout, "run-multi");
    let c1 = commit_in_run(
        &vcs_multi,
        &run_multi,
        &dir_multi,
        &[("auth.rs", Some("multi step 1\n"))],
        "feat(auth): step 1",
    );
    let c2 = commit_in_run(
        &vcs_multi,
        &run_multi,
        &dir_multi,
        &[("ui.rs", Some("multi step 2\n"))],
        "feat(ui): step 2",
    );

    let included = vec![run_zero.clone(), run_multi.clone()];
    checkout
        .refresh_megamerge(&project, &mm_dir, &included)
        .unwrap();

    // 1. Route an independent edit onto 0-commit `run-zero`: mints a new commit
    // on `trunk` without ever mutating `main`!
    std::fs::write(mm_dir.join("zero.txt"), "minted on zero-commit run\n")
        .unwrap();
    let preflight = checkout
        .preflight_move_to_run(&project, &mm_dir, &run_zero, &included, None)
        .unwrap();
    assert!(matches!(
        preflight,
        MoveToRunPreflight::Clean { ref paths, .. } if paths == &["zero.txt"]
    ));

    let moved_zero = checkout
        .move_megamerge_to_run(
            &project,
            &mm_dir,
            &run_zero,
            Some(&dir_zero),
            "fix: seed zero-commit run",
            &included,
            None,
        )
        .unwrap();
    let MoveToRunOutcome::Moved {
        commit_id: zero_head,
        ..
    } = moved_zero
    else {
        panic!("expected Moved onto run-zero, got {moved_zero:?}");
    };
    assert_eq!(
        checkout.trunk().unwrap(),
        trunk_before,
        "local main must stay strictly read-only"
    );
    assert_eq!(
        checkout.parent_of(&zero_head).unwrap(),
        Some(trunk_before.clone())
    );
    assert_eq!(
        std::fs::read_to_string(dir_zero.join("zero.txt")).unwrap(),
        "minted on zero-commit run\n"
    );

    // 2. Route an edit onto 2-commit `run-multi`: mints commit #3 while
    // preserving commits #1 and #2 (same IDs and descriptions).
    std::fs::write(mm_dir.join("readme.md"), "updated docs for multi\n")
        .unwrap();
    let moved_multi = checkout
        .move_megamerge_to_run(
            &project,
            &mm_dir,
            &run_multi,
            Some(&dir_multi),
            "docs: document multi feature",
            &included,
            None,
        )
        .unwrap();
    let MoveToRunOutcome::Moved {
        commit_id: multi_head,
        ..
    } = moved_multi
    else {
        panic!("expected Moved onto run-multi, got {moved_multi:?}");
    };
    let stack = checkout.stack(&multi_head).unwrap();
    assert_eq!(stack.len(), 3);
    assert_eq!(stack[0].commit_id, c1);
    assert_eq!(stack[0].description, "feat(auth): step 1\n");
    assert_eq!(stack[1].commit_id, c2);
    assert_eq!(stack[1].description, "feat(ui): step 2\n");
    assert_eq!(stack[2].commit_id, multi_head);
    assert_eq!(stack[2].description, "docs: document multi feature\n");
    assert_eq!(
        std::fs::read_to_string(dir_multi.join("readme.md")).unwrap(),
        "updated docs for multi\n"
    );

    // 3. Edit `auth.rs` (owned by `run-multi`, absent in `run-zero`) and try
    // to route it to `run-zero`: preflight and apply both return `Conflicted`
    // naming `run-multi` with zero mutation!
    std::fs::write(mm_dir.join("auth.rs"), "multi step 1 + sibling edit\n")
        .unwrap();
    let preflight_conflict = checkout
        .preflight_move_to_run(&project, &mm_dir, &run_zero, &included, None)
        .unwrap();
    assert_eq!(
        preflight_conflict,
        MoveToRunPreflight::Conflicted {
            paths: vec!["auth.rs".to_owned()],
            blocking_runs: vec![run_multi.clone()],
        }
    );

    let zero_head_before = checkout.head(&Head::Run(run_zero.clone())).unwrap();
    let move_conflict = checkout
        .move_megamerge_to_run(
            &project,
            &mm_dir,
            &run_zero,
            Some(&dir_zero),
            "fix: wrong target run",
            &included,
            None,
        )
        .unwrap();
    assert_eq!(
        move_conflict,
        MoveToRunOutcome::Conflicted {
            paths: vec!["auth.rs".to_owned()],
            blocking_runs: vec![run_multi],
        }
    );
    assert_eq!(
        checkout.head(&Head::Run(run_zero)).unwrap(),
        zero_head_before,
        "conflicted move must not mutate target run"
    );
    assert_eq!(
        std::fs::read_to_string(mm_dir.join("auth.rs")).unwrap(),
        "multi step 1 + sibling edit\n",
        "conflicted move must preserve edits in megamerge@"
    );
}

#[test]
fn extract_to_new_run_branches_off_main_or_reports_sibling_dependency() {
    let home = tempfile::tempdir().unwrap();
    let checkout = seeded_checkout(
        home.path(),
        &[
            ("auth.rs", "main\n"),
            ("ui.rs", "main\n"),
            ("readme.md", "main\n"),
        ],
    );
    let trunk = checkout.trunk().unwrap();
    let project = project_id("proj-extract");
    let mm_dir = megamerge_dir(home.path(), &project);

    let (run_a, dir_a, vcs_a) = start_run(&checkout, "run-a");
    let head_a = commit_in_run(
        &vcs_a,
        &run_a,
        &dir_a,
        &[("auth.rs", Some("auth from run-a\n"))],
        "feat(auth): run-a",
    );
    let included = vec![run_a.clone()];
    checkout
        .refresh_megamerge(&project, &mm_dir, &included)
        .unwrap();

    // 1. Edit `auth.rs` (modified by `run-a`) and attempt to extract to a new
    // run off `main`: refused with `DependsOnRuns` naming `run-a` and 0 mutation!
    std::fs::write(mm_dir.join("auth.rs"), "depends on run-a\n").unwrap();
    let new_run = run_id("run-extracted");
    let new_ws_dir = checkout.workspace_dir("run-extracted");

    let dep = checkout
        .extract_megamerge_to_new_run(
            &project,
            &mm_dir,
            &new_run,
            "run-extracted",
            &new_ws_dir,
            "feat: dependent extract",
            &included,
            None,
        )
        .unwrap();
    assert_eq!(
        dep,
        ExtractToRunOutcome::DependsOnRuns {
            paths: vec!["auth.rs".to_owned()],
            runs: vec![run_a.clone()],
        }
    );
    assert!(!new_ws_dir.exists());
    assert_eq!(checkout.head(&Head::Run(new_run.clone())).unwrap(), None);

    // Discard the dependent edit and verify `megamerge@` snaps back to `M`.
    let discarded = checkout
        .discard_megamerge_edits(&project, &mm_dir, &included)
        .unwrap();
    assert!(discarded.dirty_changes.is_empty());
    assert_eq!(
        std::fs::read_to_string(mm_dir.join("auth.rs")).unwrap(),
        "auth from run-a\n"
    );

    // 2. Edit `independent.rs` and `ui.rs` (untouched by `run-a`): clean extract
    // creates `run-extracted` directly off `main` with zero sibling ancestors!
    std::fs::write(mm_dir.join("independent.rs"), "fresh module\n").unwrap();
    std::fs::write(mm_dir.join("ui.rs"), "fresh ui tweak\n").unwrap();
    let extracted = checkout
        .extract_megamerge_to_new_run(
            &project,
            &mm_dir,
            &new_run,
            "run-extracted",
            &new_ws_dir,
            "feat: independent feature",
            &included,
            None,
        )
        .unwrap();
    let ExtractToRunOutcome::Extracted {
        commit_id,
        paths,
        status,
        ..
    } = extracted
    else {
        panic!("expected Extracted, got {extracted:?}");
    };
    assert_eq!(paths, vec!["independent.rs".to_owned(), "ui.rs".to_owned()]);
    assert_eq!(
        checkout.parent_of(&commit_id).unwrap(),
        Some(trunk.clone()),
        "extracted run must stand directly on main"
    );
    assert!(
        !checkout.is_ancestor(&head_a, &commit_id).unwrap(),
        "extracted run must carry zero sibling commits"
    );
    assert_eq!(checkout.stack(&commit_id).unwrap().len(), 1);
    assert_eq!(
        std::fs::read_to_string(new_ws_dir.join("independent.rs")).unwrap(),
        "fresh module\n"
    );
    assert_eq!(
        std::fs::read_to_string(new_ws_dir.join("auth.rs")).unwrap(),
        "main\n",
        "extracted workspace must not contain sibling run-a's auth.rs"
    );
    assert!(status.dirty_changes.is_empty());
    assert_eq!(
        status.included_parents,
        vec![(run_a, head_a), (new_run, commit_id)]
    );
}

#[test]
fn detach_before_abandon_leaves_megamerge_clean_and_sweep_ignores_megamerge() {
    let home = tempfile::tempdir().unwrap();
    let checkout = seeded_checkout(
        home.path(),
        &[
            ("auth.rs", "main\n"),
            ("ui.rs", "main\n"),
            ("readme.md", "main\n"),
        ],
    );
    let async_checkout = Checkout::from(checkout.clone());
    let project = project_id("proj-lifecycle");
    let mm_dir = megamerge_dir(home.path(), &project);

    let (run_a, dir_a, vcs_a) = start_run(&checkout, "run-a");
    let (run_b, dir_b, vcs_b) = start_run(&checkout, "run-b");
    commit_in_run(
        &vcs_a,
        &run_a,
        &dir_a,
        &[("auth.rs", Some("auth from a\n"))],
        "a: auth",
    );
    commit_in_run(
        &vcs_b,
        &run_b,
        &dir_b,
        &[("ui.rs", Some("ui from b\n"))],
        "b: ui",
    );

    let included = vec![run_a.clone(), run_b.clone()];
    block_on_io(async_checkout.refresh_megamerge(
        project.clone(),
        mm_dir.clone(),
        included.clone(),
    ))
    .unwrap();

    // Advance upstream `main` on `ui.rs` (colliding with `run-b`, clean for `run-a`),
    // then run `update_megamerge_from_main`: `run-a` rebases onto new `main`, while
    // `run-b` stays untouched on old `main` and surfaces its conflict in `M`.
    let src = home.path().join("src");
    std::fs::write(src.join("ui.rs"), "upstream ui v2\n").unwrap();
    std::fs::write(src.join("readme.md"), "upstream readme v2\n").unwrap();
    git(&src, &["add", "-A"]);
    git(&src, &["commit", "--quiet", "-m", "upstream v2"]);
    let updated = checkout.update(UpdateFrom::Clone(&src)).unwrap();
    assert!(updated.changed());

    let old_head_b = checkout.head(&Head::Run(run_b.clone())).unwrap().unwrap();
    let update_outcome =
        block_on_io(async_checkout.update_megamerge_from_main(
            project.clone(),
            mm_dir.clone(),
            included.clone(),
            included.clone(),
        ))
        .unwrap();
    assert_eq!(update_outcome.rebased_runs, vec![run_a.clone()]);
    assert_eq!(
        update_outcome.conflicted_runs,
        vec![(run_b.clone(), vec!["ui.rs".to_owned()])]
    );
    assert_eq!(
        checkout.head(&Head::Run(run_b.clone())).unwrap().unwrap(),
        old_head_b,
        "conflicted arm must stay untouched on its prior base"
    );
    assert_eq!(
        std::fs::read_to_string(dir_a.join("readme.md")).unwrap(),
        "upstream readme v2\n",
        "rebased run-a's disk working copy must follow new main"
    );
    assert_eq!(
        update_outcome.status.conflicts,
        vec![MegamergeConflict {
            path: "ui.rs".to_owned(),
            colliding_runs: vec![run_b.clone()],
            resolution_state:
                heiko_vcs_host::megamerge::ConflictResolutionState::Unresolved,
        }]
    );

    // Drop `run-b` using detach-before-abandon:
    let detached = block_on_io(async_checkout.detach_run_from_megamerge(
        project.clone(),
        mm_dir.clone(),
        run_b.clone(),
        included,
    ))
    .unwrap()
    .expect("megamerge exists");
    assert!(detached.conflicts.is_empty());
    assert_eq!(detached.included_parents.len(), 1);

    let new_trunk = checkout.trunk().unwrap();
    let abandoned =
        checkout.abandon_beyond(&[&new_trunk], &old_head_b).unwrap();
    assert_eq!(abandoned, 1);

    // Run `plan_sweep` + `sweep` keeping only `run-a`, with `run-b` discarded:
    // neither `heiko-megamerge-<project>` nor `refs/heiko/megamerge/<project>`
    // may ever be swept!
    let owners = vec![
        Owner {
            run: run_a.0.to_string(),
            standing: Standing::Kept,
            workspaces: vec!["run-a".to_owned()],
            keep: Keep::Workspace(checkout.main_workspace().to_owned()),
        },
        Owner {
            run: run_b.0.to_string(),
            standing: Standing::Discarded,
            workspaces: vec!["run-b".to_owned()],
            keep: Keep::Workspace(checkout.main_workspace().to_owned()),
        },
    ];
    let plan = checkout.plan_sweep(&owners).unwrap();
    assert!(!plan.forget.contains(&megamerge_workspace_name(&project)));
    assert!(
        !plan
            .remove
            .iter()
            .any(|name| name.starts_with(MEGAMERGE_HEAD_PREFIX))
    );
    checkout.sweep(&plan).unwrap();

    assert!(!dir_b.exists());
    assert!(mm_dir.exists());
    assert_eq!(
        checkout.head(&Head::Megamerge(project.clone())).unwrap(),
        Some(detached.megamerge_commit_id)
    );
    assert_eq!(common::git_refs(&checkout, MEGAMERGE_HEAD_PREFIX).len(), 1);
    assert_eq!(
        std::fs::read_to_string(mm_dir.join("ui.rs")).unwrap(),
        "upstream ui v2\n"
    );
    assert_eq!(
        std::fs::read_to_string(mm_dir.join("auth.rs")).unwrap(),
        "auth from a\n"
    );

    // Explicit `forget_megamerge` removes both the workspace and `Head::Megamerge`.
    block_on_io(
        async_checkout.forget_megamerge(project.clone(), mm_dir.clone()),
    )
    .unwrap();
    assert!(!mm_dir.exists());
    assert_eq!(checkout.head(&Head::Megamerge(project)).unwrap(), None);
    assert!(common::git_refs(&checkout, MEGAMERGE_HEAD_PREFIX).is_empty());
}

/// Pins the two edge cases discovered by the Layer 1 `hegel` state machine:
/// 1. A 0-commit run whose workspace was opened (and even turn-snapshotted) on
///    an older `main` before `origin/main` advanced must mint its first routed
///    commit on current `main` (not stale `old_main`), updating its disk files.
/// 2. When `megamerge@` itself holds an unresolved rebase conflict against a
///    change that already merged into `main` (so 0 active sibling runs remain),
///    `extract_megamerge_to_new_run` still refuses to mint a conflicted branch
///    (`DependsOnRuns { paths, runs: [] }`) with zero mutation.
#[test]
fn zero_commit_run_after_main_advances_routes_onto_current_main_and_conflicted_wc_refuses_extract()
 {
    let home = tempfile::tempdir().unwrap();
    let checkout = seeded_checkout(
        home.path(),
        &[
            ("auth.rs", "main\n"),
            ("ui.rs", "main\n"),
            ("readme.md", "main\n"),
        ],
    );
    let old_trunk = checkout.trunk().unwrap();
    let project = project_id("proj-hegel-pins");
    let mm_dir = megamerge_dir(home.path(), &project);

    // `run-zero` opens on `old_trunk` and snapshots a 0-commit turn (so
    // `.jj/heiko-run` claims `old_trunk` as `@-`, with 0 commits of its own).
    let (run_zero, dir_zero, vcs_zero) = start_run(&checkout, "run-zero");
    let snap =
        block_on(vcs_zero.end_turn(Head::Run(run_zero.clone()), None)).unwrap();
    assert_eq!(snap.head, old_trunk);

    checkout
        .refresh_megamerge(&project, &mm_dir, std::slice::from_ref(&run_zero))
        .unwrap();

    // User edits `auth.rs = ""` in `megamerge@`, then `origin/main` deletes
    // `auth.rs`!
    std::fs::write(mm_dir.join("auth.rs"), "").unwrap();
    let src = home.path().join("src");
    std::fs::remove_file(src.join("auth.rs")).unwrap();
    git(&src, &["add", "-A"]);
    git(&src, &["commit", "--quiet", "-m", "delete auth.rs on main"]);
    let updated = checkout.update(UpdateFrom::Clone(&src)).unwrap();
    let new_trunk = updated.after;
    assert_ne!(new_trunk, old_trunk);

    // Refresh `M` onto `new_trunk`: `megamerge@` now carries a conflict on
    // `auth.rs` (`""` vs `None` over `"main\n"`), with 0 active sibling runs.
    checkout
        .refresh_megamerge(&project, &mm_dir, std::slice::from_ref(&run_zero))
        .unwrap();

    let extract_candidate = run_id("run-never-made");
    let extract_dir = checkout.workspace_dir("run-never-made");
    let refused = checkout
        .extract_megamerge_to_new_run(
            &project,
            &mm_dir,
            &extract_candidate,
            "run-never-made",
            &extract_dir,
            "feat: must not extract conflicted @",
            std::slice::from_ref(&run_zero),
            None,
        )
        .unwrap();
    assert_eq!(
        refused,
        ExtractToRunOutcome::DependsOnRuns {
            paths: vec!["auth.rs".to_owned()],
            runs: Vec::new(),
        }
    );
    assert!(!extract_dir.exists());

    // Discard the conflicted edit, write a clean edit on `readme.md`, and
    // route it to 0-commit `run-zero`: it must mint on `new_trunk` (where
    // `auth.rs` is deleted), not stale `old_trunk`!
    checkout
        .discard_megamerge_edits(
            &project,
            &mm_dir,
            std::slice::from_ref(&run_zero),
        )
        .unwrap();
    std::fs::write(mm_dir.join("readme.md"), "routed onto new trunk\n")
        .unwrap();

    let moved = checkout
        .move_megamerge_to_run(
            &project,
            &mm_dir,
            &run_zero,
            Some(&dir_zero),
            "docs: update readme on current main",
            std::slice::from_ref(&run_zero),
            None,
        )
        .unwrap();
    let MoveToRunOutcome::Moved { commit_id, .. } = moved else {
        panic!("expected Moved, got {moved:?}");
    };
    assert_eq!(
        checkout.parent_of(&commit_id).unwrap(),
        Some(new_trunk),
        "0-commit run must mint its first commit on current main"
    );
    assert!(!dir_zero.join("auth.rs").exists());
    assert_eq!(
        std::fs::read_to_string(dir_zero.join("readme.md")).unwrap(),
        "routed onto new trunk\n"
    );
}

/// Pins the third edge case discovered by the Layer 1 `hegel` state machine:
/// if `megamerge@` holds a stale rebase conflict on a path (`readme.md`) where
/// `M`'s parent merge is clean, while `M` has a real parent conflict on another
/// path (`auth.rs`), resolving `auth.rs` via `resolve_megamerge_from_working_copy`
/// must never inject `@`'s unresolved conflict on `readme.md` into `M` (which
/// would otherwise be pruned on the next refresh, breaking refresh idempotency).
#[test]
fn resolve_megamerge_ignores_unresolved_wc_conflict_on_clean_base_and_stays_idempotent()
 {
    let home = tempfile::tempdir().unwrap();
    let checkout = seeded_checkout(
        home.path(),
        &[
            ("auth.rs", "main\n"),
            ("ui.rs", "main\n"),
            ("readme.md", "main\n"),
        ],
    );
    let project = project_id("proj-resolve-fixed-point");
    let mm_dir = megamerge_dir(home.path(), &project);

    let (run_a, dir_a, vcs_a) = start_run(&checkout, "run-a");
    let included = vec![run_a.clone()];
    checkout
        .refresh_megamerge(&project, &mm_dir, &included)
        .unwrap();

    // 1. User deletes `readme.md` in `megamerge@`.
    std::fs::remove_file(mm_dir.join("readme.md")).unwrap();
    checkout
        .snapshot_megamerge(&project, &mm_dir, &included)
        .unwrap();

    // 2. `origin/main` edits both `auth.rs` and `readme.md`, rebasing `megamerge@`
    // into a conflict on `readme.md` while `M` itself is clean on `readme.md`.
    let src = home.path().join("src");
    std::fs::write(src.join("auth.rs"), "main-v2\n").unwrap();
    std::fs::write(src.join("readme.md"), "main-v2\n").unwrap();
    git(&src, &["add", "-A"]);
    git(&src, &["commit", "--quiet", "-m", "advance main"]);
    checkout.update(UpdateFrom::Clone(&src)).unwrap();

    // 3. `run-a` (still on `old_main`) deletes `auth.rs`, creating a conflict
    // on `auth.rs` in `M` (`"main-v2\n"` vs `None` over `"main\n"`), while
    // `M` stays clean (`"main-v2\n"`) on `readme.md`.
    commit_in_run(
        &vcs_a,
        &run_a,
        &dir_a,
        &[("auth.rs", None)],
        "a: delete auth",
    );
    let before_resolve = checkout
        .refresh_megamerge(&project, &mm_dir, &included)
        .unwrap();
    assert_eq!(before_resolve.conflicts.len(), 1);
    assert_eq!(before_resolve.conflicts[0].path, "auth.rs");

    // 4. User resolves `auth.rs` on disk and calls `resolve_megamerge_from_working_copy`
    // (without touching the conflicted `readme.md` in `@`).
    std::fs::write(mm_dir.join("auth.rs"), "resolved-auth\n").unwrap();
    let resolved = checkout
        .resolve_megamerge_from_working_copy(
            &project,
            &mm_dir,
            &included,
            &["auth.rs".to_owned()],
            None,
        )
        .unwrap();
    assert!(
        resolved.conflicts.is_empty(),
        "clean-in-base path readme.md must not inherit @'s unresolved conflict"
    );

    // 5. Immediate repeat `refresh_megamerge` must be strictly idempotent (0 ops).
    let mut log =
        common::ops::OpLog::open(&checkout.main_dir().join(".jj/repo"));
    let _ = log.new_ops();
    let repeat = checkout
        .refresh_megamerge(&project, &mm_dir, &included)
        .unwrap();
    assert!(
        log.new_ops().is_empty(),
        "refresh after resolve_megamerge_from_working_copy must write 0 ops"
    );
    assert_eq!(repeat.megamerge_commit_id, resolved.megamerge_commit_id);
}

/// Pins the fourth edge case discovered by the Layer 1 `hegel` state machine:
/// across multi-generation `origin/main` advances (`trunk_0 -> trunk_1` deletes
/// `auth.rs`, `trunk_1 -> trunk_2` leaves `auth.rs` deleted), when `run-a`
/// (started on `trunk_0`) and `run-b` (started on `trunk_1`) both write the
/// same replacement content to `auth.rs`, `M` over `[trunk_2, run_a, run_b]`
/// resolves cleanly to that content (`+None - v0 + "" - None + ""` -> `""`)
/// with zero conflicts.
#[test]
fn multi_generation_trunk_advances_resolve_convergent_run_edits_without_false_conflict()
 {
    let home = tempfile::tempdir().unwrap();
    let checkout = seeded_checkout(
        home.path(),
        &[("auth.rs", "main\n"), ("ui.rs", "main\n")],
    );
    let project = project_id("proj-multi-gen-lca");
    let mm_dir = megamerge_dir(home.path(), &project);
    let src = home.path().join("src");

    // 1. `run-a` branches off `trunk_0` (`auth.rs = "main\n"`).
    let (run_a, dir_a, vcs_a) = start_run(&checkout, "run-a");

    // 2. `origin/main` advances to `trunk_1`, deleting `auth.rs`.
    std::fs::remove_file(src.join("auth.rs")).unwrap();
    git(&src, &["add", "-A"]);
    git(
        &src,
        &["commit", "--quiet", "-m", "trunk_1: delete auth.rs"],
    );
    checkout.update(UpdateFrom::Clone(&src)).unwrap();

    // 3. `run-b` branches off `trunk_1` (`auth.rs` deleted).
    let (run_b, dir_b, vcs_b) = start_run(&checkout, "run-b");

    // 4. Both `run-a` and `run-b` write `""` to `auth.rs`.
    commit_in_run(
        &vcs_a,
        &run_a,
        &dir_a,
        &[("auth.rs", Some(""))],
        "a: empty auth.rs",
    );
    commit_in_run(
        &vcs_b,
        &run_b,
        &dir_b,
        &[("auth.rs", Some(""))],
        "b: recreate empty auth.rs",
    );

    // 5. `origin/main` advances again to `trunk_2` without touching `auth.rs`,
    // so neither `run-a` nor `run-b` descends from `trunk_2`.
    std::fs::write(src.join("ui.rs"), "main-v2\n").unwrap();
    git(&src, &["add", "-A"]);
    git(&src, &["commit", "--quiet", "-m", "trunk_2: update ui.rs"]);
    checkout.update(UpdateFrom::Clone(&src)).unwrap();

    let included = vec![run_a, run_b];
    let status = checkout
        .refresh_megamerge(&project, &mm_dir, &included)
        .unwrap();
    assert!(
        status.conflicts.is_empty(),
        "convergent edits across multi-generation trunk bases must resolve cleanly: {:?}",
        status.conflicts
    );
    assert_eq!(std::fs::read_to_string(mm_dir.join("auth.rs")).unwrap(), "");
    assert_eq!(
        std::fs::read_to_string(mm_dir.join("ui.rs")).unwrap(),
        "main-v2\n"
    );
}

/// Pins the fifth edge case discovered by the Layer 1 `hegel` state machine:
/// when `update_megamerge_from_main` rebases a clean idle run (`run-a`) onto an
/// empty `origin/main` advance while a second active run (`run-b`) already sits
/// on current `main` (and a conflicting run `run-c` is left untouched on its
/// prior base), `M` is rebased onto a new `CommitId` whose tree is identical to
/// its prior tree (`WorkingCopyFreshness::check_stale` returns `Fresh`).
/// `refresh_megamerge` must still advance `mm_dir`'s colocated Git `HEAD` to
/// the new `M` while keeping immediate repeat refreshes strictly 0-op idempotent.
#[test]
fn update_from_main_with_tree_identical_rebase_syncs_colocated_git_head_and_stays_idempotent()
 {
    let home = tempfile::tempdir().unwrap();
    let checkout = seeded_checkout(
        home.path(),
        &[("auth.rs", "main\n"), ("readme.md", "main\n")],
    );
    let project = project_id("proj-update-git-head");
    let mm_dir = megamerge_dir(home.path(), &project);
    let src = home.path().join("src");

    // 1. `trunk_1` deletes `auth.rs` and updates `readme.md`.
    std::fs::remove_file(src.join("auth.rs")).unwrap();
    std::fs::write(src.join("readme.md"), "readme-v1\n").unwrap();
    git(&src, &["add", "-A"]);
    git(&src, &["commit", "--quiet", "-m", "trunk_1"]);
    checkout.update(UpdateFrom::Clone(&src)).unwrap();
    let trunk_1 = checkout.trunk().unwrap();

    // 2. `run-a` (clean idle run) and `run-c` (will conflict with `trunk_2` if
    // `trunk_2` touches something, or here let's also test an empty `trunk_2`
    // advance for `run-a` + a `trunk_0`-based conflicting run `run-c`).
    let (run_a, dir_a, vcs_a) = start_run(&checkout, "run-a");
    commit_in_run(
        &vcs_a,
        &run_a,
        &dir_a,
        &[("auth.rs", Some(""))],
        "a: create empty auth.rs",
    );

    // 3. `origin/main` advances to `trunk_2` with an empty commit (`--allow-empty`),
    // so rebasing `run-a` onto `trunk_2` produces a new commit ID with the exact
    // same tree!
    git(
        &src,
        &["commit", "--quiet", "--allow-empty", "-m", "trunk_2 empty"],
    );
    checkout.update(UpdateFrom::Clone(&src)).unwrap();
    let trunk_2 = checkout.trunk().unwrap();
    assert_ne!(trunk_1, trunk_2);

    // 4. `run-b` starts on `trunk_2`, so `M` over `[run_a, run_b]` already omits
    // `trunk_2` as a direct parent (`parents == [run_a, run_b]`).
    let (run_b, dir_b, vcs_b) = start_run(&checkout, "run-b");
    commit_in_run(
        &vcs_b,
        &run_b,
        &dir_b,
        &[("extra.txt", Some("from b\n"))],
        "b: add extra.txt",
    );

    let included = vec![run_a.clone(), run_b.clone()];
    let before = checkout
        .refresh_megamerge(&project, &mm_dir, &included)
        .unwrap();

    // 5. Rebase idle `run-a` onto `trunk_2`.
    let updated = checkout
        .update_megamerge_from_main(
            &project,
            &mm_dir,
            std::slice::from_ref(&run_a),
            &included,
        )
        .unwrap();
    assert_eq!(updated.rebased_runs, vec![run_a.clone()]);
    assert!(updated.conflicted_runs.is_empty());
    assert_ne!(
        updated.status.megamerge_commit_id,
        before.megamerge_commit_id
    );
    assert_eq!(
        checkout.head(&Head::Megamerge(project.clone())).unwrap(),
        Some(updated.status.megamerge_commit_id.clone())
    );

    // Colocated Git `HEAD` in both `mm_dir` and `dir_a` must point at the new commits!
    let mm_git = gix::open(&mm_dir).unwrap();
    assert_eq!(
        mm_git.head_id().unwrap().to_string(),
        updated.status.megamerge_commit_id,
        "megamerge colocated Git HEAD must advance even when M's tree is unchanged"
    );
    let new_a_head = checkout.head(&Head::Run(run_a)).unwrap().unwrap();
    let a_git = gix::open(&dir_a).unwrap();
    assert_eq!(a_git.head_id().unwrap().to_string(), new_a_head);

    // 6. Repeat `refresh_megamerge` must write 0 new operations.
    let mut log =
        common::ops::OpLog::open(&checkout.main_dir().join(".jj/repo"));
    let _ = log.new_ops();
    let repeat = checkout
        .refresh_megamerge(&project, &mm_dir, &included)
        .unwrap();
    assert!(
        log.new_ops().is_empty(),
        "repeat refresh after update_megamerge_from_main must write 0 ops"
    );
    assert_eq!(
        repeat.megamerge_commit_id,
        updated.status.megamerge_commit_id
    );
}

#[test]
fn move_to_zero_commit_fork_workspace_branches_off_parent_run_head() {
    let home = tempfile::tempdir().unwrap();
    let checkout = seeded_checkout(
        home.path(),
        &[("auth.rs", "main\n"), ("readme.md", "main\n")],
    );
    let project = project_id("proj-fork-route");
    let mm_dir = megamerge_dir(home.path(), &project);

    // `run-a` commits a change on `auth.rs`.
    let (run_a, dir_a, vcs_a) = start_run(&checkout, "run-a");
    let head_a = commit_in_run(
        &vcs_a,
        &run_a,
        &dir_a,
        &[("auth.rs", Some("from_run_a\n"))],
        "feat: run-a auth",
    );
    let included = vec![run_a.clone()];
    checkout
        .refresh_megamerge(&project, &mm_dir, &included)
        .unwrap();

    // User modifies `auth.rs` in Workspace (which depends on `run-a`, not `trunk`),
    // creates a brand-new 0-commit fork workspace off `head_a` (`Head::Run(fork_run)`
    // does not exist yet!), and routes `megamerge@` onto `fork_run`.
    std::fs::write(mm_dir.join("auth.rs"), "from_run_a_extended_on_fork\n")
        .unwrap();
    let fork_run = run_id("fork-of-a");
    let _fork_vcs = checkout.add_workspace("fork-of-a", &head_a).unwrap();
    let fork_dir = checkout.workspace_dir("fork-of-a");
    assert_eq!(checkout.head(&Head::Run(fork_run.clone())).unwrap(), None);

    let moved = checkout
        .move_megamerge_to_run(
            &project,
            &mm_dir,
            &fork_run,
            Some(&fork_dir),
            "feat: extend run-a on fork",
            &included,
            None,
        )
        .unwrap();
    let MoveToRunOutcome::Moved {
        commit_id, status, ..
    } = moved
    else {
        panic!("expected Moved onto 0-commit fork workspace, got {moved:?}");
    };
    assert_eq!(
        checkout.parent_of(&commit_id).unwrap(),
        Some(head_a),
        "routed commit on 0-commit fork must sit directly on parent run's head"
    );
    assert!(status.dirty_changes.is_empty());
    assert_eq!(
        std::fs::read_to_string(fork_dir.join("auth.rs")).unwrap(),
        "from_run_a_extended_on_fork\n"
    );
    // `M` merges only `included` Root runs, so `mm_dir` still shows `run-a`'s head
    // until the fork lands!
    assert_eq!(
        std::fs::read_to_string(mm_dir.join("auth.rs")).unwrap(),
        "from_run_a\n"
    );
}

/// Pins the sixth edge case discovered by the Layer 1 `hegel` state machine:
/// when `update_megamerge_from_main` rebases a clean idle run (`run-clean`)
/// that had deleted `doc.md` alongside an already-advanced `origin/main` that
/// also deleted `doc.md`, while a second idle run (`run-conflict`) modified
/// `doc.md` on the older `main` and cannot rebase, `jj`'s automatic descendant
/// rebase of `M` inside the run-rebase transaction must not obscure the
/// pre-rebase `old_base` multiplicity when pruning a prior resolution on `M`.
#[test]
fn update_from_main_captures_pre_rebase_old_base_for_conflict_pruning() {
    let home = tempfile::tempdir().unwrap();
    let checkout = seeded_checkout(
        home.path(),
        &[("doc.md", "main\n"), ("other.rs", "main\n")],
    );
    let project = project_id("proj-pre-rebase-base");
    let mm_dir = megamerge_dir(home.path(), &project);
    let src = home.path().join("src");

    // Both runs start on `trunk_0` (`doc.md = "main\n"`).
    let (run_clean, dir_clean, vcs_clean) = start_run(&checkout, "run-clean");
    let (run_conflict, dir_conflict, vcs_conflict) =
        start_run(&checkout, "run-conflict");

    // `run_clean` deletes `doc.md`; `run_conflict` edits `doc.md = "two\n"`.
    commit_in_run(
        &vcs_clean,
        &run_clean,
        &dir_clean,
        &[("doc.md", None)],
        "clean: delete doc.md",
    );
    commit_in_run(
        &vcs_conflict,
        &run_conflict,
        &dir_conflict,
        &[("doc.md", Some("two\n"))],
        "conflict: edit doc.md",
    );

    // `origin/main` advances (`trunk_1`), also deleting `doc.md`!
    std::fs::remove_file(src.join("doc.md")).unwrap();
    git(&src, &["add", "-A"]);
    git(&src, &["commit", "--quiet", "-m", "trunk_1: delete doc.md"]);
    checkout.update(UpdateFrom::Clone(&src)).unwrap();

    let included = vec![run_clean.clone(), run_conflict.clone()];
    let before_res = checkout
        .refresh_megamerge(&project, &mm_dir, &included)
        .unwrap();
    assert_eq!(before_res.conflicts.len(), 1);

    // Resolve `doc.md` in `M` to `"res-2\n"`.
    std::fs::write(mm_dir.join("doc.md"), "res-2\n").unwrap();
    let resolved = checkout
        .resolve_megamerge_from_working_copy(
            &project,
            &mm_dir,
            &included,
            &["doc.md".to_owned()],
            None,
        )
        .unwrap();
    assert!(resolved.conflicts.is_empty());

    // Now run `update_megamerge_from_main`: `run_clean` rebases onto `trunk_1`
    // (dropping `trunk_1` as a separate parent of `M` and changing `M`'s base
    // conflict arity), while `run_conflict` conflicts with `trunk_1` on `doc.md`.
    let updated = checkout
        .update_megamerge_from_main(&project, &mm_dir, &included, &included)
        .unwrap();
    assert_eq!(updated.rebased_runs, vec![run_clean]);
    assert_eq!(
        updated.conflicted_runs,
        vec![(run_conflict, vec!["doc.md".to_owned()])]
    );
    assert_eq!(updated.status.conflicts.len(), 1);
    let on_disk = std::fs::read_to_string(mm_dir.join("doc.md")).unwrap();
    assert!(
        on_disk.contains("<<<<<<<"),
        "pruned conflict must materialize conflict markers on disk, got {on_disk:?}"
    );
}

#[test]
fn path_scoped_conflict_resolution_preserves_unrelated_edits_and_user_commits()
{
    let home = tempfile::tempdir().unwrap();
    let checkout = seeded_checkout(
        home.path(),
        &[("shared.rs", "base\n"), ("other.rs", "other base\n")],
    );
    let project = project_id("proj-path-scoped");
    let mm_dir = megamerge_dir(home.path(), &project);

    let (run_a, dir_a, vcs_a) = start_run(&checkout, "run-a");
    let (run_b, dir_b, vcs_b) = start_run(&checkout, "run-b");
    commit_in_run(
        &vcs_a,
        &run_a,
        &dir_a,
        &[("shared.rs", Some("from a\n"))],
        "a: edit shared",
    );
    commit_in_run(
        &vcs_b,
        &run_b,
        &dir_b,
        &[("shared.rs", Some("from b\n"))],
        "b: edit shared",
    );

    let included = vec![run_a.clone(), run_b.clone()];
    let before = checkout
        .refresh_megamerge(&project, &mm_dir, &included)
        .unwrap();
    assert_eq!(before.conflicts.len(), 1);
    assert_eq!(
        before.conflicts[0].resolution_state,
        heiko_vcs_host::megamerge::ConflictResolutionState::Unresolved
    );

    // Create an intermediate user commit AND an unrelated dirty file above M.
    std::fs::write(mm_dir.join("user_commit.txt"), "saved commit\n").unwrap();
    let mm_vcs = block_on_io(Vcs::open(&mm_dir, Identity::default())).unwrap();
    let commit_tool: Arc<dyn AgentTool> = VcsPlugin::new(mm_vcs)
        .tools()
        .into_iter()
        .find(|tool| tool.name() == "vcs_commit")
        .unwrap();
    block_on_io(commit_tool.call(
        json!({ "message": "user: wip commit" }),
        ToolCtx::detached(),
    ))
    .unwrap();
    std::fs::write(mm_dir.join("unrelated.txt"), "dirty before resolve\n")
        .unwrap();

    // Resolve ONLY `shared.rs` on disk -> snapshot reports `ReadyToApply`.
    std::fs::write(mm_dir.join("shared.rs"), "resolved a+b\n").unwrap();
    let snapped = checkout
        .snapshot_megamerge(&project, &mm_dir, &included)
        .unwrap();
    assert_eq!(
        snapped.conflicts[0].resolution_state,
        heiko_vcs_host::megamerge::ConflictResolutionState::ReadyToApply
    );
    assert_eq!(snapped.user_commits_above_m, 1);

    // Fold ONLY `shared.rs` into M.
    let resolved = checkout
        .resolve_megamerge_from_working_copy(
            &project,
            &mm_dir,
            &included,
            &["shared.rs".to_owned()],
            None,
        )
        .unwrap();
    assert!(resolved.conflicts.is_empty());
    assert_eq!(resolved.user_commits_above_m, 1);
    let dirty_paths: Vec<&str> = resolved
        .dirty_changes
        .iter()
        .map(|c| c.path.as_str())
        .collect();
    assert!(dirty_paths.contains(&"unrelated.txt"));
    assert!(dirty_paths.contains(&"user_commit.txt"));
    assert!(!dirty_paths.contains(&"shared.rs"));

    // Excluding `run_b` must preserve BOTH `unrelated.txt` and `user_commit.txt`!
    let after_exclude = checkout
        .refresh_megamerge(&project, &mm_dir, std::slice::from_ref(&run_a))
        .unwrap();
    assert_eq!(after_exclude.user_commits_above_m, 1);
    assert_eq!(
        std::fs::read_to_string(mm_dir.join("unrelated.txt")).unwrap(),
        "dirty before resolve\n"
    );
    assert_eq!(
        std::fs::read_to_string(mm_dir.join("user_commit.txt")).unwrap(),
        "saved commit\n"
    );
    assert_eq!(
        std::fs::read_to_string(mm_dir.join("shared.rs")).unwrap(),
        "from a\n"
    );
}

#[test]
fn markerless_conflict_reports_needs_choice_and_resolves_keep_or_delete() {
    let home = tempfile::tempdir().unwrap();
    let checkout = seeded_checkout(home.path(), &[("file.txt", "base\n")]);
    let project = project_id("proj-markerless");
    let mm_dir = megamerge_dir(home.path(), &project);

    let (run_a, dir_a, vcs_a) = start_run(&checkout, "run-a");
    let (run_b, dir_b, vcs_b) = start_run(&checkout, "run-b");
    commit_in_run(
        &vcs_a,
        &run_a,
        &dir_a,
        &[("file.txt", Some("modified by a\n"))],
        "a: modify file.txt",
    );
    commit_in_run(
        &vcs_b,
        &run_b,
        &dir_b,
        &[("file.txt", None)],
        "b: delete file.txt",
    );

    let included = vec![run_a.clone(), run_b.clone()];
    let before = checkout
        .refresh_megamerge(&project, &mm_dir, &included)
        .unwrap();
    assert_eq!(before.conflicts.len(), 1);
    assert_eq!(
        before.conflicts[0].resolution_state,
        heiko_vcs_host::megamerge::ConflictResolutionState::MarkerlessNeedsChoice
    );

    // Resolve with explicit `Delete` choice.
    let deleted = checkout
        .resolve_megamerge_from_working_copy(
            &project,
            &mm_dir,
            &included,
            &["file.txt".to_owned()],
            Some(heiko_vcs_host::megamerge::ManualConflictChoice::Delete),
        )
        .unwrap();
    assert!(deleted.conflicts.is_empty());
    assert!(!mm_dir.join("file.txt").exists());
}

#[test]
fn pinned_patch_move_preserves_later_live_edits_and_reports_lag_and_diff_path()
{
    let home = tempfile::tempdir().unwrap();
    let checkout = seeded_checkout(
        home.path(),
        &[("a.txt", "base a\n"), ("other.txt", "base other\n")],
    );
    let src = home.path().join("src");
    let project = project_id("proj-pinned");
    let mm_dir = megamerge_dir(home.path(), &project);

    let (run_a, dir_a, vcs_a) = start_run(&checkout, "run-a");
    commit_in_run(
        &vcs_a,
        &run_a,
        &dir_a,
        &[("other.txt", Some("run a other\n"))],
        "a: edit other",
    );

    let included = vec![run_a.clone()];
    checkout
        .refresh_megamerge(&project, &mm_dir, &included)
        .unwrap();

    // Queue-time edit: `a.txt` -> "v1\n".
    std::fs::write(mm_dir.join("a.txt"), "v1\n").unwrap();
    let preflight = checkout
        .preflight_move_to_run(&project, &mm_dir, &run_a, &included, None)
        .unwrap();
    let MoveToRunPreflight::Clean { status, .. } = preflight else {
        panic!("expected Clean preflight");
    };
    let pinned = heiko_vcs_host::megamerge::PinnedPatch {
        m_commit_id: status.megamerge_commit_id,
        wc_commit_id: status.wc_commit_id,
    };

    // Later live edits after pinning: create `b.txt` and edit `a.txt` -> "v2\n".
    std::fs::write(mm_dir.join("b.txt"), "later file\n").unwrap();
    std::fs::write(mm_dir.join("a.txt"), "v2\n").unwrap();

    let moved = checkout
        .move_megamerge_to_run(
            &project,
            &mm_dir,
            &run_a,
            Some(&dir_a),
            "feat: pinned v1 only",
            &included,
            Some(&pinned),
        )
        .unwrap();
    let MoveToRunOutcome::Moved {
        paths,
        status: post,
        ..
    } = moved
    else {
        panic!("expected Moved, got {moved:?}");
    };
    assert_eq!(paths, vec!["a.txt".to_owned()]);
    // Target run received ONLY v1, NOT b.txt or v2!
    assert_eq!(
        std::fs::read_to_string(dir_a.join("a.txt")).unwrap(),
        "v1\n"
    );
    assert!(!dir_a.join("b.txt").exists());
    // Workspace still has `a.txt` = "v2\n" and `b.txt` = "later file\n" in Your changes!
    assert_eq!(
        std::fs::read_to_string(mm_dir.join("a.txt")).unwrap(),
        "v2\n"
    );
    assert_eq!(
        std::fs::read_to_string(mm_dir.join("b.txt")).unwrap(),
        "later file\n"
    );
    let dirty_paths: Vec<&str> =
        post.dirty_changes.iter().map(|c| c.path.as_str()).collect();
    assert!(dirty_paths.contains(&"a.txt"));
    assert!(dirty_paths.contains(&"b.txt"));

    // #26: `diff_path` returns ONLY the requested path.
    let single = checkout
        .diff_path(
            &post.trunk_commit_id,
            &post.megamerge_commit_id,
            "other.txt",
        )
        .unwrap()
        .expect("other.txt diff present");
    assert_eq!(single.path, "other.txt");
    assert!(single.text.contains("run a other"));

    // #13: Advance upstream main by 2 commits -> `un_rebased_runs` and `behind_commits == 2`.
    std::fs::write(src.join("up1.txt"), "up1\n").unwrap();
    git(&src, &["add", "."]);
    git(&src, &["commit", "--quiet", "-m", "upstream 1"]);
    std::fs::write(src.join("up2.txt"), "up2\n").unwrap();
    git(&src, &["add", "."]);
    git(&src, &["commit", "--quiet", "-m", "upstream 2"]);
    checkout.update(UpdateFrom::Clone(&src)).unwrap();

    let lagged = checkout
        .refresh_megamerge(&project, &mm_dir, &included)
        .unwrap();
    assert_eq!(lagged.un_rebased_runs, vec![run_a]);
    assert_eq!(lagged.behind_commits, 2);
}

#[test]
fn megamerge_status_surfaces_omitted_large_files_and_handles_zero_limit() {
    let home = tempfile::tempdir().unwrap();
    let checkout = seeded_checkout(home.path(), &[("small.txt", "ok\n")]);
    let project = project_id("proj-large");
    let mm_dir = megamerge_dir(home.path(), &project);

    checkout.refresh_megamerge(&project, &mm_dir, &[]).unwrap();

    // Default limit is 1 MiB: write a file 1 byte over 1 MiB.
    std::fs::write(mm_dir.join("huge.bin"), vec![b'x'; 1024 * 1024 + 1])
        .unwrap();
    let snapped = checkout.snapshot_megamerge(&project, &mm_dir, &[]).unwrap();
    assert_eq!(snapped.too_large.len(), 1);
    assert_eq!(snapped.too_large[0].path, "huge.bin");
    assert_eq!(snapped.too_large[0].size, 1024 * 1024 + 1);
    assert_eq!(snapped.too_large[0].max_size, 1024 * 1024);

    // With `snapshot.max-new-file-size = 0` (unlimited), the file IS tracked
    // and `too_large` is empty.
    let cfg_dir = home.path().join("jj-unlimited-cfg");
    std::fs::create_dir_all(cfg_dir.join("jj")).unwrap();
    std::fs::write(
        cfg_dir.join("jj/config.toml"),
        "[snapshot]\nmax-new-file-size = 0\n",
    )
    .unwrap();
    let mut unlimited_id = Identity::default();
    unlimited_id.env.config_dir = Some(cfg_dir);
    let unlimited_checkout =
        CheckoutRepo::open(checkout.root().to_path_buf(), unlimited_id)
            .unwrap();
    let unlimited = unlimited_checkout
        .snapshot_megamerge(&project, &mm_dir, &[])
        .unwrap();
    assert!(unlimited.too_large.is_empty());
    assert!(unlimited.dirty_changes.iter().any(|c| c.path == "huge.bin"));
}

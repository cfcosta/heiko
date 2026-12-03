//! A run's tools among its project's mounted repositories (ADR 0076):
//! all repositories of a project are mounted in `<run>/<repo>/` and
//! reachable both by `<repo>/<path>` and by `@<repo>/<path>`.

#![allow(
    clippy::disallowed_methods,
    reason = "a test is a synchronous entry point (ADR 0028)"
)]
#![cfg(unix)]

use std::path::{Path, PathBuf};

use heiko_tools_host::path::Root;
use heiko_ui_plugin::{ProjectId, RepoCtx, RepoId, RunRepos};

fn repo_at(base: &Path, name: &str) -> (RepoCtx, PathBuf) {
    let ws = base.join("ws").join(name);
    std::fs::create_dir_all(&ws).unwrap();
    std::fs::write(ws.join("file.txt"), format!("{name}\n")).unwrap();
    let repo = RepoCtx {
        id: RepoId(name.into()),
        project: ProjectId("project".into()),
        remote: None,
        folder: None,
        name: name.into(),
        checkout: base.join("checkouts").join(name),
        dir: base.join("heiko").join(name),
        workspaces: base.join("ws").join(name),
    };
    (repo, ws)
}

#[test]
fn mounted_project_repos_resolve_via_subdir_and_at_prefix() {
    let tmp = tempfile::tempdir().unwrap();
    let run_root = tmp.path().join("run-root");
    std::fs::create_dir_all(&run_root).unwrap();

    let (agent, agent_ws) = repo_at(tmp.path(), "agent");
    let (docs, docs_ws) = repo_at(tmp.path(), "docs");
    std::os::unix::fs::symlink(&agent_ws, run_root.join("agent")).unwrap();
    std::os::unix::fs::symlink(&docs_ws, run_root.join("docs")).unwrap();

    let repos =
        RunRepos::mounted([(agent, agent_ws.clone()), (docs, docs_ws.clone())]);
    let root = Root::new(&run_root).with_repos(repos);

    // Direct subdirectory paths resolve through the mounted symlinks.
    let via_subdir = root.resolve_read_checked("docs/file.txt").unwrap();
    assert_eq!(std::fs::read_to_string(&via_subdir).unwrap(), "docs\n");

    // `@<repo>/<path>` also resolves directly to the mounted workspace.
    let via_at = root.resolve_read_checked("@docs/file.txt").unwrap();
    assert_eq!(via_at, docs_ws.join("file.txt"));
    assert_eq!(std::fs::read_to_string(&via_at).unwrap(), "docs\n");

    let agent_via_at = root.resolve_read_checked("@agent/file.txt").unwrap();
    assert_eq!(agent_via_at, agent_ws.join("file.txt"));
}

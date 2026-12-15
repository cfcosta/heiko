//! What the tools accept as a change and as a path
//! (`docs/reference/vcs.md`, "Scoping rules"): ids only, and paths
//! inside the workspace, each checked against the rule as written.

use std::path::Path;

use hegel::{TestCase, generators as gs};
use serde_json::{Value, json};

use crate::common::TempVcsRepo;

struct Repo(TempVcsRepo);

impl std::ops::Deref for Repo {
    type Target = TempVcsRepo;
    fn deref(&self) -> &Self::Target {
        &self.0
    }
}

impl Repo {
    fn new() -> Self {
        Self(TempVcsRepo::new())
    }

    fn write(&self, name: &str, content: &str) {
        self.0.write(name, content);
    }

    fn ok(&self, name: &str, args: Value) -> Value {
        self.0.ok_details(name, args)
    }

    /// Every change `vcs_log` lists, newest first.
    fn log(&self) -> Vec<Value> {
        self.0.log_changes()
    }
}

/// A repository with `count` committed changes and a working copy.
fn repo_with(count: usize) -> Repo {
    let repo = Repo::new();
    for n in 0..count {
        repo.write("a.txt", &format!("{n}\n"));
        repo.ok("vcs_commit", json!({ "message": format!("change {n}") }));
    }
    repo
}

/// Every id the tools show, cut to the 12 characters they print (or
/// more), names its change again, through `vcs_show` and `vcs_diff`, by
/// change id and by commit id.
#[hegel::test(test_cases = 20)]
fn every_shown_short_id_names_its_change(tc: TestCase) {
    let count = tc.draw(gs::integers::<usize>().min_value(1).max_value(6));
    let repo = repo_with(count);
    let changes = repo.log();
    let change = tc.draw(gs::sampled_from(changes.clone()));
    let by_commit = tc.draw(gs::booleans());
    let field = if by_commit { "commit_id" } else { "change_id" };
    let full = change[field].as_str().unwrap();
    let len =
        tc.draw(gs::integers::<usize>().min_value(12).max_value(full.len()));
    let short = &full[..len];

    let shown = repo.ok("vcs_show", json!({ "change": short }));
    assert_eq!(shown["change"][field], json!(full));
    let diffed = repo.ok("vcs_diff", json!({ "change": short }));
    assert_eq!(diffed["change"][field], json!(full));
    // Whitespace around an id is ignored, as a model might pass it.
    let padded =
        repo.ok("vcs_show", json!({ "change": format!(" {short}\n") }));
    assert_eq!(padded["change"][field], json!(full));
}

/// Boundary parser check for [`heiko_vcs::RepoPath::try_from_input`]:
/// rejects empty, `..`, and outside-repo paths; accepts relative and
/// inside-repo absolute paths.
#[test]
fn repo_path_try_from_input_enforces_boundaries() {
    let root = Path::new("/tmp/heiko-repo");
    assert!(heiko_vcs::RepoPath::try_from_input(root, "").is_err());
    assert!(heiko_vcs::RepoPath::try_from_input(root, "../x").is_err());
    assert!(heiko_vcs::RepoPath::try_from_input(root, "/etc/passwd").is_err());
    assert!(
        heiko_vcs::RepoPath::try_from_input(root, ".")
            .unwrap()
            .is_root()
    );
    assert_eq!(
        heiko_vcs::RepoPath::try_from_input(root, "./dir/a.txt")
            .unwrap()
            .as_internal_file_string(),
        "dir/a.txt"
    );
    assert_eq!(
        heiko_vcs::RepoPath::try_from_input(root, "/tmp/heiko-repo/dir/a.txt")
            .unwrap()
            .as_internal_file_string(),
        "dir/a.txt"
    );
}

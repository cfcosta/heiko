//! A change carries its bookmarks and says when it is divergent. The
//! tools cannot make either, so the test does it with jj-lib directly,
//! as the host (or the user's own `jj`) would.

#![allow(
    clippy::disallowed_methods,
    reason = "a test is a synchronous entry point (ADR 0028)"
)]

use std::path::Path;

use heiko_testing::block_on_io as block_on;
use jj_lib::{
    backend::CommitId,
    op_store::RefTarget,
    ref_name::RefName,
    repo::Repo as _,
};
use serde_json::json;

use crate::common::{self, TempVcsRepo};

/// Puts `main` on the commit `hex`, and writes a second commit with the
/// same change id on the root commit, so the change is divergent.
fn bookmark_and_diverge(dir: &Path, hex: &str) {
    let repo = common::load_jj_repo(dir);
    let id = CommitId::try_from_hex(hex).unwrap();
    let commit = repo.store().get_commit(&id).unwrap();
    let mut tx = repo.start_transaction();
    tx.repo_mut()
        .set_local_bookmark_target(RefName::new("main"), RefTarget::normal(id));
    let root = repo.store().root_commit_id().clone();
    block_on(
        tx.repo_mut()
            .new_commit(vec![root], commit.tree())
            .set_change_id(commit.change_id().clone())
            .set_description("the twin")
            .write(),
    )
    .unwrap();
    block_on(tx.commit("bookmark and diverge")).unwrap();
}

#[test]
fn a_change_carries_its_bookmarks_and_divergence() {
    let repo = TempVcsRepo::new();
    repo.write("a.txt", "a\n");
    let (_, committed) = repo.ok("vcs_commit", json!({"message": "Add a"}));
    let hex = committed["committed"]["commit_id"].as_str().unwrap();
    bookmark_and_diverge(repo.path(), hex);

    let (text, details) = repo.ok("vcs_log", json!({}));
    let row = text.lines().nth(1).unwrap();
    assert!(row.ends_with(" (divergent) [main] Add a"), "{text}");
    let change = &details["changes"][1];
    assert_eq!(change["bookmarks"], json!(["main"]));
    assert_eq!(change["divergent"], json!(true));
    assert_eq!(details["changes"][0]["divergent"], json!(false));
    assert_eq!(details["changes"][0]["bookmarks"], json!([]));
}

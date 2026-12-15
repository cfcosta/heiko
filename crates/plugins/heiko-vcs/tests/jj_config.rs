//! heiko follows the person's jj config as the jj CLI does
//! (`docs/reference/vcs.md`, "Identity and jj config"): the user's
//! files, `JJ_CONFIG`, the repository's and the workspace's configs,
//! `--when` scopes and the variables that override them, with heiko's
//! identity only where none names the author. Each test makes up the
//! person's environment in a temporary directory, and reads no real one.

#![allow(
    clippy::disallowed_methods,
    reason = "a test is a synchronous entry point (ADR 0028)"
)]

use heiko_testing::{block_on_io, git::git};
use heiko_vcs::{CheckoutRepo, Identity, Vcs, VcsPlugin};
use serde_json::json;

use crate::common::{
    IsolatedWorld,
    toml_quoted as quoted,
    write_file as write,
};

/// A made-up person's environment: a home and a config directory,
/// canonical, as jj sees them.
struct Person(IsolatedWorld);

impl std::ops::Deref for Person {
    type Target = IsolatedWorld;
    fn deref(&self) -> &Self::Target {
        &self.0
    }
}

impl Person {
    fn new() -> Self {
        Self(IsolatedWorld::new())
    }

    fn identity(&self, vars: &[(&str, String)]) -> Identity {
        self.0.identity_with(Some(self.root.join("etc")), vars)
    }
}

fn user(name: &str, email: &str) -> String {
    format!(
        "user.name = {}\nuser.email = {}\n",
        quoted(name),
        quoted(email)
    )
}

/// Commits a file in `vcs` twice and returns the second commit's
/// author, as `vcs_show` shows it. The first commits `@` as it was, and
/// a change keeps the author it was made with, as in jj; the second is
/// a change made as `vcs` is now.
fn author_of_a_commit(vcs: &Vcs) -> (String, String) {
    let mut committed = None;
    for _ in 0..2 {
        std::fs::write(
            vcs.root().join("a.txt"),
            uuid::Uuid::now_v7().to_string(),
        )
        .unwrap();
        committed =
            Some(block_on_io(vcs.commit_all("a change", "work")).unwrap());
    }
    let committed = committed.unwrap();
    let details = crate::common::call_plugin_details(
        &VcsPlugin::new(vcs.clone()),
        "vcs_show",
        json!({ "change": committed.commit_id }),
    )
    .unwrap();
    let author = &details["author"];
    (
        author["name"].as_str().unwrap().to_owned(),
        author["email"].as_str().unwrap().to_owned(),
    )
}

/// A checkout's run workspace, which heiko makes from the main one, commits
/// as the person too.
#[test]
fn a_checkouts_run_workspace_commits_as_the_person() {
    let person = Person::new();
    write(
        &person.jj_dir().join("config.toml"),
        user("Person", "person@example.com"),
    );
    let src = person.root.join("src");
    std::fs::create_dir_all(&src).unwrap();
    git(&src, &["init", "--quiet"]);
    std::fs::write(src.join("a.txt"), "one\n").unwrap();
    git(&src, &["add", "."]);
    git(&src, &["commit", "--quiet", "-m", "first"]);
    let checkout = CheckoutRepo::import(
        src.to_str().unwrap(),
        person.root.join("checkout"),
        person.identity(&[]),
    )
    .unwrap();
    let vcs = checkout
        .add_workspace("run", &checkout.trunk().unwrap())
        .unwrap();
    assert_eq!(
        author_of_a_commit(&vcs),
        ("Person".to_owned(), "person@example.com".to_owned())
    );
}

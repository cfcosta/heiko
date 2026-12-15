//! Every vcs tool end to end, on a real jj repository in a temporary
//! directory (`docs/reference/vcs.md`).

use heiko_agent::tool::ToolCtx;
use heiko_testing::block_on;
use serde_json::{Value, json};

use crate::common::TempVcsRepo as Repo;

/// Each tool's details read as its own card in heiko-vcs's UI and as no
/// other: status, log, a change's diff (from `vcs_diff` and `vcs_show`)
/// and a commit, each by the one parser for it.
#[test]
fn each_tools_details_read_as_its_own_card() {
    use heiko_vcs::ui::{
        change_diff::ChangeDiff,
        change_log::ChangeLog,
        change_status::ChangeStatus,
        commit::Commit,
    };
    let repo = Repo::new();
    repo.write("a.txt", "a\n");
    let (_, status) = repo.ok("vcs_status", json!({}));
    let (_, diff) = repo.ok("vcs_diff", json!({}));
    let (_, commit) = repo.ok("vcs_commit", json!({"message": "Add a"}));
    let id = commit["committed"]["change_id"]
        .as_str()
        .unwrap()
        .to_owned();
    let (_, show) = repo.ok("vcs_show", json!({"change": id}));
    let (_, log) = repo.ok("vcs_log", json!({}));
    let cards = |details: &Value| {
        [
            ("status", ChangeStatus::parse(details).is_some()),
            ("log", ChangeLog::parse(details).is_some()),
            ("diff", ChangeDiff::parse(details).is_some()),
            ("commit", Commit::parse(details).is_some()),
        ]
        .into_iter()
        .filter_map(|(card, reads)| reads.then_some(card))
        .collect::<Vec<_>>()
    };
    assert_eq!(cards(&status), ["status"]);
    assert_eq!(cards(&log), ["log"]);
    assert_eq!(cards(&diff), ["diff"]);
    assert_eq!(cards(&show), ["diff"]);
    assert_eq!(cards(&commit), ["commit"]);
}

/// `limit` caps the rows and says how to see more.
#[test]
fn log_limit() {
    let repo = Repo::new();
    for n in 0..3 {
        repo.write("n.txt", &n.to_string());
        repo.ok("vcs_commit", json!({"message": format!("Change {n}")}));
    }
    let (text, details) = repo.ok("vcs_log", json!({"limit": 2}));
    assert!(text.contains("Change 2"), "{text}");
    assert!(!text.contains("Change 1"), "{text}");
    assert!(
        text.ends_with("[Showing the newest 2 changes. Use limit=4 for more]"),
        "{text}"
    );
    assert_eq!(details["more"], json!(true));
    assert_eq!(details["changes"].as_array().unwrap().len(), 2);
}

/// `vcs_show` gives the ids, author, full description and the diff.
#[test]
fn show_a_change() {
    let repo = Repo::new();
    repo.write("a.txt", "alpha\n");
    let (_, details) = repo.ok(
        "vcs_commit",
        json!({"message": "Add alpha\n\nIt was missing."}),
    );
    let change = details["committed"]["change_id"]
        .as_str()
        .unwrap()
        .to_owned();
    let (text, details) = repo.ok("vcs_show", json!({"change": &change[..6]}));
    assert!(
        text.starts_with(&format!("Change ID: {change}\n")),
        "{text}"
    );
    assert!(text.contains("Author: heiko <heiko@localhost>"), "{text}");
    assert!(
        text.contains("\n    Add alpha\n    \n    It was missing.\n"),
        "{text}"
    );
    assert!(
        text.contains("+++ b/a.txt\n@@ -0,0 +1 @@\n+alpha"),
        "{text}"
    );
    assert_eq!(details["author"]["name"], json!("heiko"));
    assert_eq!(details["parents"][0]["immutable"], json!(true));
    let diff = details["diff"].as_str().unwrap();
    assert!(diff.starts_with("diff --git a/a.txt b/a.txt\n"), "{diff}");
    assert!(text.ends_with(diff.trim_end()), "{text}");
}

/// The root commit is shown as immutable.
#[test]
fn show_the_root_commit() {
    let repo = Repo::new();
    let (text, details) = repo.ok("vcs_show", json!({"change": "zzzzzzzz"}));
    assert!(text.contains("Flags: empty, immutable"), "{text}");
    assert_eq!(details["change"]["immutable"], json!(true));
}

/// Paths outside the repository are refused.
#[test]
fn restore_refuses_paths_outside() {
    let repo = Repo::new();
    let err = repo
        .call("vcs_restore", json!({"paths": ["../x"]}))
        .unwrap_err();
    assert_eq!(err, "`../x` is not a path inside the repository");
    let err = repo
        .call("vcs_restore", json!({"paths": ["/etc/passwd"]}))
        .unwrap_err();
    assert_eq!(err, "`/etc/passwd` is outside the repository");
    let err = repo.call("vcs_restore", json!({"paths": []})).unwrap_err();
    assert!(err.starts_with("Name at least one path"), "{err}");
}

/// Explicit acceptance needs named paths inside the workspace, refused
/// as `vcs_restore` refuses them, and is a no-op when the selected files
/// are already resolved. (Its cancellation is
/// `every_tool_cancelled_before_starting_does_nothing`.)
#[test]
fn explicit_resolution_needs_paths_inside_and_resolves_nothing_resolved() {
    let repo = Repo::new();
    let err = repo
        .call("vcs_resolve", json!({"paths": ["../outside.txt"]}))
        .unwrap_err();
    assert_eq!(err, "`../outside.txt` is not a path inside the repository");
    let err = repo
        .call("vcs_resolve", json!({"paths": ["/outside.txt"]}))
        .unwrap_err();
    assert_eq!(err, "`/outside.txt` is outside the repository");
    let err = repo.call("vcs_resolve", json!({"paths": []})).unwrap_err();
    assert!(err.starts_with("Name at least one path"), "{err}");
    let (_, details) = repo.ok("vcs_resolve", json!({"paths": ["."]}));
    assert_eq!(details["resolved"], json!([]));
}

/// Every tool, called with its run already cancelled, fails with the
/// shared abort message and does nothing: the repository is as it was.
#[test]
fn every_tool_cancelled_before_starting_does_nothing() {
    let repo = Repo::new();
    repo.write("a.txt", "a\n");
    let (_, before) = repo.ok("vcs_log", json!({}));
    let args = |name: &str| match name {
        "vcs_show" => json!({"change": "zzzzzzzz"}),
        "vcs_describe" | "vcs_commit" => json!({"message": "m"}),
        "vcs_restore" => json!({"paths": ["a.txt"]}),
        "vcs_resolve" => json!({"paths": ["."]}),
        _ => json!({}),
    };
    assert_eq!(repo.tools.len(), 10);
    for tool in &repo.tools {
        let ctx = ToolCtx::detached();
        ctx.cancel.cancel();
        let err = block_on(tool.call(args(tool.name()), ctx)).unwrap_err();
        assert_eq!(err.to_string(), heiko_vcs::ABORTED, "{}", tool.name());
    }
    assert_eq!(repo.ok("vcs_log", json!({})).1, before);
    assert_eq!(repo.read("a.txt").as_deref(), Some("a\n"));
}

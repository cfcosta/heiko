//! Landing a child run on its parent (ADR 0009): the child's changes
//! restack onto the parent's newest commit, keeping their change ids.

#![allow(
    clippy::disallowed_methods,
    reason = "a test is a synchronous entry point (ADR 0028)"
)]

use std::path::Path;

use heiko_vcs_host::{CheckoutRepo, Vcs, VcsError};

use crate::common;

/// A checkout with one commit on `main`: `a.txt` holding `a`.
fn checkout(home: &Path) -> (CheckoutRepo, String) {
    let checkout = common::checkout_with(home, &[("a.txt", "a\n")]);
    let trunk = checkout.trunk().unwrap();
    (checkout, trunk)
}

struct Run<'a> {
    checkout: &'a CheckoutRepo,
    name: &'static str,
    vcs: Vcs,
}

impl Run<'_> {
    fn write(&self, path: &str, text: &str) {
        std::fs::write(self.checkout.workspace_dir(self.name).join(path), text)
            .unwrap();
    }

    fn head(&self) -> heiko_vcs_host::Head {
        heiko_vcs_host::Head::Run(heiko_agent::tool::RunId(self.name.into()))
    }

    /// Ends a turn; returns the commit that holds it.
    fn turn(&self) -> String {
        block(
            self.vcs
                .commit_all(format!("{} turn", self.name), self.head()),
        )
        .commit_id
    }
}

fn block<T>(
    future: impl std::future::Future<Output = Result<T, VcsError>>,
) -> T {
    tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap()
        .block_on(future)
        .unwrap()
}

fn run<'a>(
    checkout: &'a CheckoutRepo,
    name: &'static str,
    base: &str,
) -> Run<'a> {
    let vcs = checkout.add_workspace(name, base).unwrap();
    Run {
        checkout,
        name,
        vcs,
    }
}

/// What a confirmed landing left in conflict stays on the parent's
/// stack (`Vcs::conflicts`) until a commit resolves it, and a resolution
/// in `@` counts before it is committed.
#[test]
fn conflicts_stay_on_the_stack_until_resolved() {
    let home = tempfile::tempdir().unwrap();
    let (checkout, trunk) = checkout(home.path());
    let parent = run(&checkout, "parent", &trunk);
    let child = run(&checkout, "child", &trunk);
    assert!(block(parent.vcs.conflicts()).is_empty());
    parent.write("a.txt", "parent\n");
    parent.turn();
    child.write("a.txt", "child\n");
    let child_head = child.turn();
    block(parent.vcs.land(&child_head, parent.head(), true));
    assert_eq!(block(parent.vcs.conflicts()), ["a.txt"]);
    // Another file changed leaves the conflict where it is.
    parent.write("b.txt", "b\n");
    parent.turn();
    assert_eq!(block(parent.vcs.conflicts()), ["a.txt"]);
    parent.write("a.txt", "both\n");
    assert!(block(parent.vcs.conflicts()).is_empty(), "resolved in @");
    parent.turn();
    assert!(block(parent.vcs.conflicts()).is_empty());
}

/// The parent described its empty working copy (`vcs_describe`, nothing
/// written yet): landing a child moves that working copy onto the landed
/// change, description and all, rather than checking out a fresh one
/// and leaving it behind.
#[test]
fn a_described_working_copy_moves_with_the_landing() {
    use heiko_agent::{plugin::Plugin as _, tool::ToolCtx};
    let home = tempfile::tempdir().unwrap();
    let (checkout, trunk) = checkout(home.path());
    let parent = run(&checkout, "parent", &trunk);
    let child = run(&checkout, "child", &trunk);
    let describe = heiko_vcs_host::VcsPlugin::new(parent.vcs.clone())
        .tools()
        .into_iter()
        .find(|tool| tool.name() == "vcs_describe")
        .unwrap();
    tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap()
        .block_on(describe.call(
            serde_json::json!({"message": "wip: next"}),
            ToolCtx::detached(),
        ))
        .unwrap();
    child.write("b.txt", "child\n");
    let child_head = child.turn();
    let landed = block(parent.vcs.land(&child_head, parent.head(), true));

    let wc = checkout.workspace_head("parent").unwrap().unwrap();
    assert_eq!(checkout.description_of(&wc).unwrap(), "wip: next\n");
    assert_eq!(checkout.parent_of(&wc).unwrap(), Some(landed.head));
}

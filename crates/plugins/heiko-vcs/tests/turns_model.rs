//! Turns, the model's VCS tools through the real plugins
//! (`docs/reference/vcs.md`, "Runs and turns"): an agent with
//! `RunWorkspace`, `VcsPlugin` and the coding tools runs drawn turns
//! that write files and call `vcs_commit`, `vcs_new`, `vcs_restore` and
//! `vcs_undo`, then ends normally, at a turn limit, or failing.
//!
//! The model is a stack of changes, each an abstract change id, a
//! description and a file tree, with `@` on top, and the tools'
//! operations for `vcs_undo` (as `tests/model.rs` has them). What it
//! holds to:
//! - each turn links a snapshot of `@` as the turn left it: its files,
//!   its parent's files and its change id;
//! - `changed`, and the paths observers hear, are what the turn changed
//!   since the turn before, or since the run started for the first: the
//!   run's own undos and commits are the turn's;
//! - a run that would stop with changes in `@` is held once; what is left
//!   at the end of a normal run or one at a limit is committed with the
//!   model's message, and a failed run keeps it in `@`;
//! - the run's bookmark names its newest commit, and its stack is the
//!   model's.

#![allow(
    clippy::disallowed_methods,
    reason = "a test is a synchronous entry point (ADR 0028)"
)]

use std::sync::{Arc, Mutex};

use common::{checkout, coder, links};
use hegel::{TestCase, generators as gs};
use heiko_agent::limits::Limits;
use heiko_testing::scripted::ScriptedModel;
use heiko_ui_plugin::vcs::WORKSPACE_PLUGIN;
use heiko_vcs::{Head, Identity, RunWorkspace};
use serde_json::json;

use crate::common::{
    self,
    small_tree::{
        PATHS,
        Tree,
        VALUES,
        at_commit,
        changed_paths,
        files,
        trunk_tree,
    },
};

/// What `vcs_restore` names: a file, or everything.
const RESTORE: [&str; 4] = ["a.txt", "b.txt", "dir/c.txt", "."];

/// What a turn's model does, in order.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Action {
    Write(&'static str, &'static str),
    Commit,
    New,
    Restore(&'static str),
    Undo,
}
hegel::pretty_print_as_debug!(Action);

/// How the run ends after its drawn turns.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum End {
    /// The model answers; held once if `@` has changes.
    Answer,
    /// The turn limit stops it after the drawn turns.
    Limit,
    /// The connection drops on the turn after them.
    Fail,
}
hegel::pretty_print_as_debug!(End);

#[hegel::composite]
fn action(tc: &TestCase) -> Action {
    match tc.draw(gs::integers::<u8>().max_value(9)) {
        0..=3 => Action::Write(
            tc.draw(gs::sampled_from(PATHS.to_vec())),
            tc.draw(gs::sampled_from(VALUES.to_vec())),
        ),
        4 | 5 => Action::Commit,
        6 => Action::New,
        7 => Action::Restore(tc.draw(gs::sampled_from(RESTORE.to_vec()))),
        _ => Action::Undo,
    }
}

/// A turn's actions. Writes run side by side when no vcs tool is in the
/// batch, so such a turn writes each path once.
#[hegel::composite]
fn turn(tc: &TestCase) -> Vec<Action> {
    let mut actions: Vec<Action> = tc.draw(gs::vecs(action()).max_size(4));
    if actions.iter().all(|a| matches!(a, Action::Write(..))) {
        let mut seen = Vec::new();
        actions.retain(|a| match a {
            Action::Write(path, _) if seen.contains(path) => false,
            Action::Write(path, _) => {
                seen.push(*path);
                true
            }
            _ => true,
        });
    }
    actions
}

/// One change: an abstract change id, a description and its files.
#[derive(Debug, Clone, PartialEq)]
struct Change {
    id: usize,
    desc: String,
    tree: Tree,
}

/// A tool operation, for `vcs_undo`: the model before it, and the files
/// right after it.
#[derive(Debug, Clone)]
struct Op {
    stack: Vec<Change>,
    wc: Change,
    after: Tree,
}

/// The run's changes above trunk, `@` on top, and the tools' operations.
#[derive(Debug, Clone)]
struct Model {
    stack: Vec<Change>,
    wc: Change,
    ops: Vec<Op>,
    next: usize,
    commits: usize,
}

impl Model {
    fn new() -> Self {
        Self {
            stack: Vec::new(),
            wc: Change {
                id: 0,
                desc: String::new(),
                tree: trunk_tree(),
            },
            ops: Vec::new(),
            next: 1,
            commits: 0,
        }
    }

    fn parent_tree(&self) -> Tree {
        self.stack
            .last()
            .map(|c| c.tree.clone())
            .unwrap_or_else(trunk_tree)
    }

    fn at_turn(&self) -> AtTurn {
        AtTurn {
            wc: self.wc.clone(),
            parent: self.parent_tree(),
        }
    }

    fn dirty(&self) -> bool {
        self.wc.tree != self.parent_tree()
    }

    fn fresh(&mut self, tree: Tree) -> Change {
        self.next += 1;
        Change {
            id: self.next - 1,
            desc: String::new(),
            tree,
        }
    }

    /// Applies one action, and returns the tool call that makes it.
    fn apply(&mut self, action: Action) -> (&'static str, serde_json::Value) {
        let before = (self.stack.clone(), self.wc.clone());
        let record = |model: &mut Self| {
            model.ops.push(Op {
                stack: before.0.clone(),
                wc: before.1.clone(),
                after: model.wc.tree.clone(),
            });
        };
        match action {
            Action::Write(path, content) => {
                self.wc.tree.insert(path, content);
                ("write", json!({ "path": path, "content": content }))
            }
            Action::Commit => {
                self.commits += 1;
                let message = format!("feat: commit {}", self.commits);
                self.wc.desc = message.clone();
                let fresh = self.fresh(self.wc.tree.clone());
                let old = std::mem::replace(&mut self.wc, fresh);
                self.stack.push(old);
                record(self);
                ("vcs_commit", json!({ "message": message }))
            }
            Action::New => {
                let fresh = self.fresh(self.wc.tree.clone());
                let old = std::mem::replace(&mut self.wc, fresh);
                self.stack.push(old);
                record(self);
                ("vcs_new", json!({}))
            }
            Action::Restore(name) => {
                let source = self.parent_tree();
                let mut tree = self.wc.tree.clone();
                for path in PATHS {
                    if name == "." || name == path {
                        match source.get(path) {
                            Some(v) => tree.insert(path, v),
                            None => tree.remove(path),
                        };
                    }
                }
                let changed = tree != self.wc.tree;
                self.wc.tree = tree;
                if changed {
                    record(self);
                }
                ("vcs_restore", json!({ "paths": [name] }))
            }
            Action::Undo => {
                if let Some(op) = self.ops.pop() {
                    // Edits made since the operation stay.
                    let now = self.wc.tree.clone();
                    let mut tree = op.wc.tree.clone();
                    for path in PATHS {
                        if op.after.get(path) != now.get(path) {
                            match now.get(path) {
                                Some(v) => tree.insert(path, v),
                                None => tree.remove(path),
                            };
                        }
                    }
                    self.stack = op.stack;
                    self.wc = Change { tree, ..op.wc };
                }
                ("vcs_undo", json!({}))
            }
        }
    }
}

/// A turn's model state at its end.
#[derive(Debug, Clone)]
struct AtTurn {
    wc: Change,
    parent: Tree,
}

/// Drives the drawn turns through the model, and scripts them.
fn plan(
    turns: &[Vec<Action>],
    end: End,
) -> (ScriptedModel, Vec<AtTurn>, Model) {
    let mut model = Model::new();
    let mut llm = ScriptedModel::new();
    let mut at = Vec::new();
    for actions in turns {
        let calls: Vec<_> =
            actions.iter().map(|action| model.apply(*action)).collect();
        llm = llm.turn(move |mut t| {
            if calls.is_empty() {
                return t.tool_call("read", json!({ "path": "a.txt" }));
            }
            for (name, args) in calls {
                t = t.tool_call(name, args);
            }
            t
        });
        at.push(model.at_turn());
    }
    let dirty = model.dirty();
    let leftover = |model: &mut Model, llm: ScriptedModel| {
        model.wc.desc = "feat: leftover".to_owned();
        let fresh = model.fresh(model.wc.tree.clone());
        let old = std::mem::replace(&mut model.wc, fresh);
        model.stack.push(old);
        llm.turn(|t| t.text("feat: leftover"))
    };
    match end {
        End::Answer => {
            llm = llm.turn(|t| t.text("done"));
            at.push(model.at_turn());
            if dirty {
                llm = llm.turn(|t| t.text("still done"));
                at.push(model.at_turn());
                llm = leftover(&mut model, llm);
            }
        }
        End::Limit => {
            if dirty {
                llm = leftover(&mut model, llm);
            }
        }
        End::Fail => {
            llm = llm.turn(|t| t.dropped());
            at.push(model.at_turn());
        }
    }
    (llm, at, model)
}

/// Compare the observer, paths, turn snapshots and final stack to a
/// reference model independent of jj.
#[hegel::test(
    test_cases = 40,
    suppress_health_check = [hegel::HealthCheck::TooSlow]
)]
fn turns_follow_the_model(tc: TestCase) {
    let turns: Vec<Vec<Action>> =
        tc.draw(gs::vecs(turn()).min_size(1).max_size(4));
    let end =
        tc.draw(gs::sampled_from(vec![End::Answer, End::Limit, End::Fail]));
    check_turns(&tc, &turns, end);
}

fn check_turns(tc: &TestCase, turns: &[Vec<Action>], end: End) {
    let (llm, at, model) = plan(turns, end);
    for actions in turns {
        for action in actions {
            tc.event(match action {
                Action::Write(..) => "write",
                Action::Commit => "vcs_commit",
                Action::New => "vcs_new",
                Action::Restore(_) => "vcs_restore",
                Action::Undo => "vcs_undo",
            });
        }
    }

    let home = tempfile::tempdir().unwrap();
    let checkout = checkout(home.path());
    let trunk = checkout.trunk().unwrap();
    let runtime = tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()
        .unwrap();
    runtime.block_on(async {
        let store = heiko_store_sqlite::memory().await.unwrap();
        let heard: Arc<Mutex<Vec<Vec<String>>>> = Arc::default();
        let first = RunWorkspace::new(
            checkout.clone().into(),
            "first",
            Identity::default(),
        )
        .unwrap()
        .on_turn({
            let heard = heard.clone();
            move |turn| heard.lock().unwrap().push(turn.paths.clone())
        });
        let mut runner = coder(llm.clone(), &first, true);
        if end == End::Limit {
            runner = runner.limits(Limits {
                max_turns: Some(turns.len() as u32),
                ..Limits::default()
            });
        }
        let outcome = runner.run("work", &store).await.unwrap();
        assert_eq!(
            llm.remaining(),
            0,
            "the run stopped with {:?}",
            outcome.stop
        );

        // One link a turn, each a snapshot of `@` as the model has it.
        let entries = store
            .plugin_entries(&outcome.run.0, WORKSPACE_PLUGIN)
            .await
            .unwrap();
        let linked = links(&entries);
        assert_eq!(
            linked.len(),
            at.len(),
            "one link per turn: {entries:?}, the run stopped with {:?}",
            outcome.stop
        );
        let heard = heard.lock().unwrap().clone();
        let base = trunk_tree();
        let mut from = &base;
        for (n, ((_, link), want)) in linked.iter().zip(&at).enumerate() {
            let turn = n + 1;
            assert!(link.snapshot, "turn {turn} links a snapshot");
            assert_eq!(link.turn as usize, turn);
            assert_eq!(
                at_commit(&checkout, &link.commit_id),
                want.wc.tree,
                "turn {turn}'s files"
            );
            let parent = checkout.parent_of(&link.commit_id).unwrap().unwrap();
            assert_eq!(
                at_commit(&checkout, &parent),
                want.parent,
                "turn {turn}'s parent"
            );
            let paths = changed_paths(from, &want.wc.tree);
            from = &want.wc.tree;
            assert_eq!(heard[n], paths, "turn {turn}'s paths");
            assert_eq!(link.changed, !paths.is_empty(), "turn {turn} changed");
        }
        // Links share a change id exactly when the model's `@` was one
        // change.
        for (i, (_, a)) in linked.iter().enumerate() {
            for (j, (_, b)) in linked.iter().enumerate() {
                assert_eq!(
                    a.change_id == b.change_id,
                    at[i].wc.id == at[j].wc.id,
                    "turns {} and {} share a change",
                    i + 1,
                    j + 1
                );
            }
        }

        // The run's stack and `@`.
        let head = checkout
            .head(&Head::Run(outcome.run.clone()))
            .unwrap()
            .unwrap();
        let stack: Vec<(String, Tree)> = checkout
            .stack(&head)
            .unwrap()
            .into_iter()
            .map(|c| {
                (
                    c.description.trim().to_owned(),
                    at_commit(&checkout, &c.commit_id),
                )
            })
            .collect();
        let want: Vec<(String, Tree)> = model
            .stack
            .iter()
            .map(|c| (c.desc.clone(), c.tree.clone()))
            .collect();
        assert_eq!(stack, want, "the run's stack");
        if want.is_empty() {
            assert_eq!(head, trunk);
        }
        assert_eq!(files(&first.dir()), model.wc.tree, "the run's files");
        tc.event(match (end, model.stack.last().map(|c| c.desc.as_str())) {
            (End::Fail, _) if model.dirty() => "failed with work in @",
            (_, Some("feat: leftover")) => "leftover committed at the end",
            _ => "nothing left over",
        });
    });
}

fn regression(turns: Vec<Vec<Action>>) {
    hegel::Hegel::new(move |tc| check_turns(&tc, &turns, End::Answer))
        .settings(hegel::Settings::new().test_cases(1))
        .run();
}

/// A first turn that writes a file and commits it changed that file:
/// what it changed is told from `@` as the run started, not from the
/// commit the turn left `@` on.
#[test]
fn a_first_turn_that_commits_still_changed_files() {
    regression(vec![vec![Action::Write("b.txt", "one\n"), Action::Commit]]);
}

/// A turn that edits a file and then undoes the commit the turn before
/// made changed that file: the turn before's parent, back in `@` after
/// the undo, holds the edit, and is not followed as a catch-up would be.
#[test]
fn a_turn_that_undoes_a_commit_keeps_its_paths() {
    regression(vec![
        vec![Action::Commit],
        vec![Action::Write("a.txt", ""), Action::Undo],
    ]);
}

/// A turn that undoes the commit the turn before made, edits, and
/// commits again changed the file it edited: the run rewriting its own
/// commit is the turn's work, not a catch-up's.
#[test]
fn a_turn_that_recommits_an_undone_commit_keeps_its_paths() {
    regression(vec![
        vec![Action::Commit],
        vec![Action::Undo, Action::Write("a.txt", ""), Action::Commit],
    ]);
}

/// Concurrent agents can write the same path from the same trunk, and a
/// failed turn's dirty files remain recoverable after the peer commits.
#[tokio::test(flavor = "multi_thread")]
async fn two_writers_keep_independent_changes_in_one_checkout() {
    let home = tempfile::tempdir().unwrap();
    let repo = checkout(home.path());
    let trunk = repo.trunk().unwrap();
    let open = |name: &str| {
        RunWorkspace::new(repo.clone().into(), name, Identity::default())
            .unwrap()
    };
    let store = heiko_store_sqlite::memory().await.unwrap();
    let draft = open("draft");
    let shipped = open("shipped");
    let (draft_llm, _, draft_model) =
        plan(&[vec![Action::Write("b.txt", "one\n")]], End::Fail);
    let (peer_llm, _, peer_model) =
        plan(&[vec![Action::Write("b.txt", "two\n")]], End::Answer);
    let left = coder(draft_llm, &draft, true);
    let right = coder(peer_llm, &shipped, true);
    let (left, right) = tokio::join!(
        left.run("write the draft", &store),
        right.run("write and commit", &store)
    );
    let (left, right) = (left.unwrap(), right.unwrap());
    assert_ne!(left.run, right.run);
    assert_eq!(files(&draft.dir()), draft_model.wc.tree);
    assert_eq!(files(&shipped.dir()), peer_model.wc.tree);
    let committed = repo.head(&Head::Run(right.run)).unwrap().unwrap();
    assert_eq!(at_commit(&repo, &committed), peer_model.wc.tree);
    assert_eq!(repo.trunk().unwrap(), trunk);
    drop(draft);
    let reopened = open("draft");
    reopened.vcs().working_copy().await.unwrap();
    assert_eq!(files(&reopened.dir()), draft_model.wc.tree);
    assert_eq!(files(&shipped.dir()), peer_model.wc.tree);
}

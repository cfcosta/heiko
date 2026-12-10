//! A run's workspace as the kernel asks it ([`JjRunWorkspace`], through
//! `Repository::run_workspace`): a main chat's commits move trunk, a
//! chat proposes its landing with `vcs_land`, and a main chat's and a
//! sub-agent's `vcs_land` refuse, in jj's words.

#![allow(
    clippy::disallowed_methods,
    reason = "a test is a synchronous entry point (ADR 0028)"
)]

use std::sync::{Arc, Mutex};

use common::checkout_with;
use heiko_agent::agent::Agent;
use heiko_ai::message::{InputBlock, Message};
use heiko_testing::scripted::ScriptedModel;
use heiko_tools_host::{path::Root, plugin::CodingTools};
use heiko_ui_plugin::{
    RunKind,
    vcs::{Repository as _, RunSpec, RunWorkspace},
};
use heiko_vcs_host::{Head, Identity, JjRepository, SUB_AGENTS_DO_NOT_LAND};
use serde_json::json;

use crate::common;

fn runtime() -> tokio::runtime::Runtime {
    tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()
        .unwrap()
}

/// The coding agent on `workspace`, with the VCS's parts after the
/// coding tools, as the host builds a run.
fn coder(llm: ScriptedModel, workspace: &dyn RunWorkspace) -> Agent {
    let agent = Agent::new(llm)
        .name("coder")
        .plugin(CodingTools::new(Root::new(workspace.dir())));
    workspace
        .agent_plugins()
        .into_iter()
        .fold(agent, Agent::boxed_plugin)
}

/// What a tool result says, and whether it failed.
fn result_of(message: Option<&Message>) -> (String, bool) {
    let Some(Message::ToolResult(result)) = message else {
        panic!("{message:?} is no tool result")
    };
    let text = result
        .content
        .iter()
        .filter_map(|block| match block {
            InputBlock::Text(text) => Some(text.text.as_str()),
            InputBlock::Image(_) => None,
        })
        .collect();
    (text, result.is_error)
}

/// Each kind of run writes a file, commits it and calls `vcs_land`: its
/// commit stays on its own head and trunk does not move; a chat's
/// `vcs_land` proposes the landing and a sub-agent's refuses. Every
/// run's turn hooks hear the turn that wrote the file.
#[test]
fn a_run_workspace_commits_and_lands_as_its_kind_says() {
    for kind in [RunKind::Chat, RunKind::SubAgent] {
        let home = tempfile::tempdir().unwrap();
        let checkout = checkout_with(home.path(), &[("README.md", "hello\n")]);
        let repository =
            JjRepository::new(checkout.clone().into(), Identity::default());
        let before = checkout.trunk().unwrap();
        runtime().block_on(async {
            let store = heiko_store_sqlite::memory().await.unwrap();
            let workspace = repository
                .run_workspace(RunSpec {
                    name: "run".into(),
                    kind,
                })
                .await
                .unwrap();
            let heard = Arc::new(Mutex::new(Vec::new()));
            {
                let heard = heard.clone();
                workspace.turns().on_turn(move |turn| {
                    heard.lock().unwrap().extend(turn.paths.clone());
                });
            }
            let llm = ScriptedModel::new()
                .turn(|t| {
                    t.tool_call(
                        "write",
                        json!({ "path": "new.txt", "content": "new\n" }),
                    )
                })
                .turn(|t| {
                    t.tool_call("vcs_commit", json!({ "message": "feat: new" }))
                })
                .turn(|t| t.tool_call("vcs_land", json!({})))
                .turn(|t| t.text("done"));
            let outcome = coder(llm.clone(), workspace.as_ref())
                .run("write new.txt", &store)
                .await
                .unwrap();
            assert_eq!(outcome.text, "done", "{kind:?}");
            assert!(
                heard.lock().unwrap().contains(&"new.txt".to_owned()),
                "{kind:?}: {heard:?}"
            );

            let (land, failed) = result_of(llm.requests()[3].transcript.last());
            match kind {
                RunKind::SubAgent => {
                    assert!(failed, "{land}");
                    assert!(land.contains(SUB_AGENTS_DO_NOT_LAND), "{land}");
                }
                RunKind::Chat => {
                    assert!(!failed, "{land}");
                    assert!(land.contains("Proposed landing"), "{land}");
                }
            }

            let after = checkout.trunk().unwrap();
            let own = checkout.head(&Head::Run(outcome.run.clone())).unwrap();
            assert_eq!(after, before, "{kind:?}");
            let own = own.expect("the run's own head");
            let changed: Vec<String> = checkout
                .diff(&before, &own)
                .unwrap()
                .into_iter()
                .map(|file| file.path)
                .collect();
            assert_eq!(changed, ["new.txt"], "{kind:?}");
        });
    }
}

/// `TurnHooks::on_commit` fires when `vcs_commit` commits changes (in the
/// home repository or an entered repository, with `Head::Run` already
/// updated inside the callback even on Turn 1 before `TurnEnd`) and when
/// end-of-run `commit_pending` commits leftover work, while never firing
/// on uncommitted `TurnEnd` snapshots or clean run finishes.
#[test]
fn on_commit_fires_on_vcs_commit_and_commit_pending_but_not_uncommitted_turns()
{
    let home = tempfile::tempdir().unwrap();
    let home_root = home.path().join("home");
    let docs_root = home.path().join("docs");
    let checkout = checkout_with(&home_root, &[("README.md", "hello\n")]);
    let docs_checkout = checkout_with(&docs_root, &[("GUIDE.md", "guide\n")]);
    let repository =
        JjRepository::new(checkout.clone().into(), Identity::default());
    let docs_repository =
        JjRepository::new(docs_checkout.clone().into(), Identity::default());

    runtime().block_on(async {
        let store = heiko_store_sqlite::memory().await.unwrap();
        let workspace = repository
            .run_workspace(RunSpec {
                name: "run".into(),
                kind: RunKind::Chat,
            })
            .await
            .unwrap();
        let docs_workspace = docs_repository
            .run_workspace(RunSpec {
                name: "run".into(),
                kind: RunKind::Chat,
            })
            .await
            .unwrap();
        workspace.set_home_name("home");
        workspace
            .enter("repo-docs", "docs", docs_workspace.clone())
            .await
            .unwrap();

        // 1. First verify a turn1 mid-turn `vcs_commit` immediately updates
        // `run_heads` / `Head::Run` before `TurnEnd` runs, and clean finish
        // does not fire `on_commit` a second time.
        let turn1_heads_during_commit = Arc::new(Mutex::new(Vec::new()));
        let events = Arc::new(Mutex::new(Vec::new()));
        let docs_dir = docs_workspace.dir();
        {
            let events = events.clone();
            let docs_dir = docs_dir.clone();
            workspace.turns().on_turn(move |turn| {
                events
                    .lock()
                    .unwrap()
                    .push(format!("turn:{}", turn.paths.join(",")));
                if turn.paths == ["second.txt"] {
                    std::fs::write(docs_dir.join("doc.txt"), "doc\n").unwrap();
                }
            });
        }
        {
            let events = events.clone();
            let checkout_for_hook = checkout.clone();
            let heads_seen = turn1_heads_during_commit.clone();
            workspace.turns().on_commit(move |commit| {
                heads_seen
                    .lock()
                    .unwrap()
                    .push(checkout_for_hook.run_heads().unwrap());
                events
                    .lock()
                    .unwrap()
                    .push(format!("commit:{}", commit.paths.join(",")));
            });
        }

        let llm = ScriptedModel::new()
            // Turn 1: write + commit in home on Turn 1 itself.
            .turn(|t| {
                t.tool_call(
                    "write",
                    json!({ "path": "first.txt", "content": "first\n" }),
                )
                .tool_call(
                    "vcs_commit",
                    json!({ "message": "feat: add first" }),
                )
            })
            // Turn 2: uncommitted edit only — `on_turn` fires, `on_commit` must not!
            .turn(|t| {
                t.tool_call(
                    "write",
                    json!({ "path": "second.txt", "content": "second\n" }),
                )
            })
            // Turn 3: commit `second.txt` in home AND commit `doc.txt` in entered `docs`.
            .turn(|t| {
                t.tool_call(
                    "vcs_commit",
                    json!({ "message": "feat: add second" }),
                )
                .tool_call(
                    "vcs_commit",
                    json!({
                        "message": "docs: add doc",
                        "repository": "docs",
                    }),
                )
            })
            // Turn 4: write `pending.txt` and try to stop uncommitted (`before_stop` holds once).
            .turn(|t| {
                t.tool_call(
                    "write",
                    json!({ "path": "pending.txt", "content": "pending\n" }),
                )
            })
            .turn(|t| t.text("trying to stop with pending.txt uncommitted"))
            // Turn 5 (after `COMMIT_FIRST` reminder): still stop uncommitted -> triggers `commit_pending`!
            .turn(|t| t.text("stopping anyway"))
            // Model call from `commit_pending` describing the leftover diff.
            .turn(|t| {
                t.text(
                    "chore(pending): commit leftover\n\nCommits pending.txt.",
                )
            });

        let outcome = coder(llm, workspace.as_ref())
            .run("exercise commit hooks", &store)
            .await
            .unwrap();
        assert_eq!(outcome.text, "stopping anyway");

        // On Turn 1's mid-turn `vcs_commit` (before Turn 1's `TurnEnd`!),
        // `Head::Run` was already claimed and visible in `checkout.run_heads()`.
        let first_seen = turn1_heads_during_commit.lock().unwrap()[0].clone();
        assert_eq!(
            first_seen,
            vec![Head::Run(outcome.run.clone()).to_string()],
            "Turn 1 mid-turn vcs_commit must expose Head::Run before TurnEnd"
        );

        assert_eq!(
            *events.lock().unwrap(),
            vec![
                // Turn 1: mid-turn commit fires BEFORE Turn 1's TurnEnd snapshot.
                "commit:first.txt",
                "turn:first.txt",
                // Turn 2: uncommitted write fires ONLY `turn:`, zero `commit:`.
                "turn:second.txt",
                // Turn 3: mid-turn commits in `home` and entered `docs`, then TurnEnd.
                "commit:second.txt",
                "commit:doc.txt",
                "turn:",
                // Turn 4: uncommitted write of `pending.txt` fires ONLY `turn:`.
                "turn:pending.txt",
                // Turn 5: text reply held by `before_stop` fires ONLY `turn:`.
                "turn:",
                // Turn 6: final text reply fires `turn:`, then `commit_pending` fires `commit:pending.txt`!
                "turn:",
                "commit:pending.txt",
            ]
        );

        // 2. Also verify a run whose workspace is already clean at finish
        // does NOT fire a duplicate `on_commit` during `Turns::finish`.
        let clean_workspace = repository
            .run_workspace(RunSpec {
                name: "clean-run".into(),
                kind: RunKind::Chat,
            })
            .await
            .unwrap();
        let clean_commits = Arc::new(Mutex::new(Vec::new()));
        {
            let clean_commits = clean_commits.clone();
            clean_workspace.turns().on_commit(move |commit| {
                clean_commits.lock().unwrap().push(commit.paths.clone());
            });
        }
        let clean_llm = ScriptedModel::new()
            .turn(|t| {
                t.tool_call(
                    "write",
                    json!({ "path": "clean.txt", "content": "clean\n" }),
                )
                .tool_call("vcs_commit", json!({ "message": "feat: clean" }))
            })
            .turn(|t| t.text("done cleanly"));
        let clean_outcome = coder(clean_llm, clean_workspace.as_ref())
            .run("clean run", &store)
            .await
            .unwrap();
        assert_eq!(clean_outcome.text, "done cleanly");
        assert_eq!(
            *clean_commits.lock().unwrap(),
            vec![vec!["clean.txt".to_owned()]]
        );
    });
}

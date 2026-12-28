//! A workspace keeps its own edits and reports its commits to the host.

#![allow(
    clippy::disallowed_methods,
    reason = "a test is a synchronous entry point (ADR 0028)"
)]

use std::sync::{Arc, Mutex};

use common::checkout_with;
use heiko_testing::scripted::ScriptedModel;
use heiko_ui_plugin::vcs::{Repository as _, local_bookmark};
use heiko_vcs::{Head, Identity, JjRepository};
use serde_json::json;

use crate::common::{self, coder_in as coder, runtime};

#[test]
fn a_run_commits_to_its_own_head_and_leaves_trunk_alone() {
    let home = tempfile::tempdir().unwrap();
    let checkout = checkout_with(home.path(), &[("README.md", "hello\n")]);
    let repository =
        JjRepository::new(checkout.clone().into(), Identity::default());
    let before = checkout.trunk().unwrap();
    runtime().block_on(async {
        let store = heiko_store_sqlite::memory().await.unwrap();
        let workspace = repository.run_workspace("run".into()).unwrap();
        let heard = Arc::new(Mutex::new(Vec::new()));
        {
            let heard = heard.clone();
            workspace.turns.on_turn(move |turn| {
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
            .turn(|t| t.text("done"));
        let agent = coder(llm.clone(), workspace);
        let outcome = agent.run("write new.txt", &store).await.unwrap();
        assert_eq!(outcome.text, "done");
        assert!(
            heard.lock().unwrap().contains(&"new.txt".to_owned()),
            "{heard:?}"
        );

        assert!(
            llm.requests()[0]
                .settings
                .tools
                .iter()
                .all(|tool| tool.name != "vcs_land")
        );
        let after = checkout.trunk().unwrap();
        let own = checkout.head(&Head::Run(outcome.run.clone())).unwrap();
        assert_eq!(after, before);
        let own = own.expect("the run's own head");
        let changed: Vec<String> = checkout
            .diff(&before, &own)
            .unwrap()
            .into_iter()
            .map(|file| file.path)
            .collect();
        assert_eq!(changed, ["new.txt"]);
        let run = &outcome.run;
        assert_eq!(
            repository.change_tip(run).await.unwrap().as_ref(),
            Some(&own)
        );
        let replayed = repository.replay_run(run, None).await.unwrap().unwrap();
        assert_eq!(replayed.commits.len(), 1);
        assert!(repository.record_bookmark(run, &before).await.is_err());
        assert_eq!(checkout.bookmark(&local_bookmark(run)).unwrap(), None);
        repository.record_bookmark(run, &own).await.unwrap();
        repository.record_bookmark(run, &own).await.unwrap();
        checkout
            .forget_workspace(&heiko_vcs::RunWorkspaceName::new("run").unwrap())
            .unwrap();
        checkout.remove_head(&Head::Run(run.clone())).unwrap();
        assert_eq!(checkout.trunk().unwrap(), before);
        assert_eq!(checkout.bookmark(&local_bookmark(run)).unwrap(), Some(own));
    });
}

/// The session head must advance before the host hears of a commit.
#[test]
fn on_commit_fires_on_vcs_commit_and_commit_pending_but_not_uncommitted_turns()
{
    let home = tempfile::tempdir().unwrap();
    let home_root = home.path().join("home");
    let checkout = checkout_with(&home_root, &[("README.md", "hello\n")]);
    let repository =
        JjRepository::new(checkout.clone().into(), Identity::default());
    runtime().block_on(async {
        let store = heiko_store_sqlite::memory().await.unwrap();
        let workspace = repository.run_workspace("run".into()).unwrap();
        let turn1_heads_during_commit = Arc::new(Mutex::new(Vec::new()));
        let events = Arc::new(Mutex::new(Vec::new()));
        {
            let events = events.clone();
            workspace.turns.on_turn(move |turn| {
                events
                    .lock()
                    .unwrap()
                    .push(format!("turn:{}", turn.paths.join(",")));
            });
        }
        {
            let events = events.clone();
            let checkout_for_hook = checkout.clone();
            let heads_seen = turn1_heads_during_commit.clone();
            workspace.turns.on_commit(move |commit| {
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
            .turn(|t| {
                t.tool_call(
                    "vcs_commit",
                    json!({ "message": "feat: add second" }),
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

        let outcome = coder(llm, workspace)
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
                "commit:second.txt",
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
        let clean_workspace =
            repository.run_workspace("clean-run".into()).unwrap();
        let clean_commits = Arc::new(Mutex::new(Vec::new()));
        {
            let clean_commits = clean_commits.clone();
            clean_workspace.turns.on_commit(move |commit| {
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
        let clean_outcome = coder(clean_llm, clean_workspace)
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

#[test]
fn a_misdirected_commit_cannot_land_in_the_session_checkout() {
    let dir = tempfile::tempdir().unwrap();
    let checkout = checkout_with(dir.path(), &[("README.md", "hello\n")]);
    let repository =
        JjRepository::new(checkout.clone().into(), Identity::default());
    runtime().block_on(async {
        let workspace=repository.run_workspace("change".into()).unwrap();
        let store = heiko_store_sqlite::memory().await.unwrap();
        let model = ScriptedModel::new()
            .turn(|t|t.tool_call("write",json!({"path":"pending.txt","content":"keep"})))
            .turn(|t|t.tool_call("vcs_commit",json!({"repository":"peer","message":"wrong destination"})))
            .turn(|t|t.tool_call("vcs_commit",json!({"message":"correct destination"})))
            .turn(|t|t.text("done"));
        let result = coder(model.clone(),workspace).run("work",&store).await.unwrap();
        assert!(matches!(model.requests()[2].transcript.last(),
            Some(heiko_ai::message::Message::ToolResult(result)) if result.is_error));
        let replay = repository.replay_run(&result.run,None).await.unwrap().unwrap();
        assert_eq!(replay.commits.len(),1);
        assert_eq!(replay.commits[0].title,"correct destination");
        model.assert_exhausted();
    });
}

#[test]
fn a_clean_session_cannot_create_a_bookmark() {
    let dir = tempfile::tempdir().unwrap();
    let checkout = checkout_with(dir.path(), &[("README.md", "hello\n")]);
    let repository =
        JjRepository::new(checkout.clone().into(), Identity::default());
    runtime().block_on(async {
        let workspace = repository.run_workspace("clean".into()).unwrap();
        let store = heiko_store_sqlite::memory().await.unwrap();
        let model = ScriptedModel::new().turn(|t| t.text("done"));
        let result = coder(model, workspace).run("read", &store).await.unwrap();
        assert_eq!(repository.change_tip(&result.run).await.unwrap(), None);
        let trunk = checkout.trunk().unwrap();
        assert!(
            repository
                .record_bookmark(&result.run, &trunk)
                .await
                .is_err()
        );
        assert_eq!(
            checkout.bookmark(&local_bookmark(&result.run)).unwrap(),
            None
        );
    });
}

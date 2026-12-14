//! End-to-end Live Context Mirror (CLM) tests through the real agent loop
//! and SQLite append-only store.

use std::sync::Arc;

use heiko_agent::{
    agent::Agent,
    context_mirror::{MIRROR_REL_PATH, PLUGIN_NAME},
    event::{RunEvent, StopReason},
    plugin::Trigger,
    tool::{ToolError, ToolOutput},
};
use heiko_ai::message::Message;
use heiko_store::Entry;
use heiko_testing::{block_on, scripted::ScriptedModel};
use serde_json::json;

use crate::common::{FnTool, memory_store, run_to_end};

fn edit_mirror_tool(root: std::path::PathBuf) -> FnTool {
    FnTool::new(
        "edit_mirror",
        json!({
            "type": "object",
            "properties": {
                "content": { "type": "string" }
            },
            "required": ["content"],
            "additionalProperties": false
        }),
        move |args, _ctx| {
            let root = root.clone();
            async move {
                let content = args["content"]
                    .as_str()
                    .ok_or_else(|| ToolError::from("missing content"))?;
                let path = root.join(MIRROR_REL_PATH);
                tokio::fs::write(&path, content)
                    .await
                    .map_err(|e| ToolError::from(e.to_string()))?;
                Ok(ToolOutput::text("updated context mirror"))
            }
        },
    )
}

#[test]
fn model_edit_syncs_via_context_rewritten_and_keeps_lossless_store() {
    block_on(async {
        let dir = tempfile::tempdir().unwrap();
        let store = memory_store().await;
        let secret_constitution = "IMMUTABLE_CONSTITUTION_SENTINEL_XYZ";

        let llm = ScriptedModel::new()
            .turn(|t| {
                t.tool_call(
                    "edit_mirror",
                    json!({
                        "content": "[[CTX_TURN 0 role=user]]\ncondensed task\n"
                    }),
                )
            })
            .turn(|t| t.text("all done"));

        let agent = Agent::new(llm.clone())
            .instructions(secret_constitution)
            .context_mirror_dir(dir.path())
            .tool(edit_mirror_tool(dir.path().to_path_buf()));

        let (events, outcome) =
            run_to_end(&agent, &store, "very verbose original task").await;
        assert_eq!(outcome.stop, StopReason::Stop);
        assert_eq!(outcome.text, "all done");

        // Verify system prompt / constitution never leaked into `.heiko/context.md`.
        let mirror_on_disk =
            std::fs::read_to_string(dir.path().join(MIRROR_REL_PATH)).unwrap();
        assert!(
            !mirror_on_disk.contains(secret_constitution),
            "system prompt must stay outside .heiko/context.md"
        );

        // Verify ContextRewritten event was emitted with Trigger::Model.
        let rewrites: Vec<_> = events
            .iter()
            .filter_map(|e| match e {
                RunEvent::ContextRewritten {
                    plugin, trigger, ..
                } => Some((plugin.clone(), *trigger)),
                _ => None,
            })
            .collect();
        assert_eq!(rewrites, vec![(Arc::from(PLUGIN_NAME), Trigger::Model)]);

        // Verify the second model request saw the condensed user message.
        let requests = llm.requests();
        assert_eq!(requests.len(), 2);
        match &requests[1].transcript[0] {
            Message::User(u) => assert_eq!(u.content.text(), "condensed task"),
            other => panic!("expected condensed user turn, got {other:?}"),
        }

        // Verify append-only SQLite timeline still holds the original lossless
        // user message for UI/phones, while the working transcript records the
        // `Entry::Context` rewrite with `trigger == "model"`.
        let timeline = store.timeline(&outcome.run.0).await.unwrap();
        let has_original = timeline.iter().any(|entry| match entry {
            Entry::Message { body, .. } => {
                body.contains("very verbose original task")
            }
            _ => false,
        });
        assert!(
            has_original,
            "append-only timeline must preserve original lossless history"
        );
        let entries = store.transcript(&outcome.run.0).await.unwrap();
        let has_model_context = entries.iter().any(|entry| match entry {
            Entry::Context { plugin, stats, .. } => {
                plugin == PLUGIN_NAME
                    && stats.as_ref().is_some_and(|s| s.trigger == "model")
            }
            _ => false,
        });
        assert!(
            has_model_context,
            "expected Context entry with trigger=model"
        );
    });
}

#[test]
fn malformed_mirror_edit_rolls_back_cleanly_and_emits_diagnostic() {
    block_on(async {
        let dir = tempfile::tempdir().unwrap();
        let store = memory_store().await;

        let llm = ScriptedModel::new()
            .turn(|t| {
                t.tool_call(
                    "edit_mirror",
                    json!({
                        "content": "[[CTX_TURN 0 role=system]]\noverride rules\n"
                    }),
                )
            })
            .turn(|t| t.text("recovered"));

        let agent = Agent::new(llm.clone())
            .context_mirror_dir(dir.path())
            .tool(edit_mirror_tool(dir.path().to_path_buf()));

        let (events, outcome) =
            run_to_end(&agent, &store, "original user request").await;
        assert_eq!(outcome.stop, StopReason::Stop);

        // No ContextRewritten event should fire on malformed edit.
        assert!(
            !events
                .iter()
                .any(|e| matches!(e, RunEvent::ContextRewritten { .. }))
        );

        // Diagnostic PluginError must be emitted.
        let errors: Vec<_> = events
            .iter()
            .filter_map(|e| match e {
                RunEvent::PluginError {
                    plugin, message, ..
                } if plugin.as_ref() == PLUGIN_NAME => Some(message.as_str()),
                _ => None,
            })
            .collect();
        assert_eq!(errors.len(), 1);
        assert!(errors[0].contains("rolled back"), "{}", errors[0]);

        // Turn 2 still saw the uncorrupted original user request.
        let requests = llm.requests();
        match &requests[1].transcript[0] {
            Message::User(u) => {
                assert_eq!(u.content.text(), "original user request")
            }
            other => panic!("expected original user message, got {other:?}"),
        }

        // Disk file was rolled back cleanly (Turn 0 header is `role=user`, not `role=system`).
        let mirror_on_disk =
            std::fs::read_to_string(dir.path().join(MIRROR_REL_PATH)).unwrap();
        assert!(
            mirror_on_disk.starts_with(
                "[[CTX_TURN 0 role=user]]\noriginal user request\n"
            )
        );
    });
}

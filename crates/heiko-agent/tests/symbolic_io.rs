//! End-to-end integration tests for `heiko_agent::symbolic_io`:
//! automatic externalization of oversized user inputs and top-level tool
//! outputs into `heiko-artifacts`, plus access to authorized handles across resumes.

#![allow(
    clippy::disallowed_methods,
    reason = "a test is a synchronous entry point (ADR 0028)"
)]

use heiko_agent::{
    agent::Agent,
    symbolic_io::{ExternalizedHandle, RECORD_PLUGIN, SymbolicIoConfig},
    tool::ToolOutput,
};
use heiko_ai::message::{Message, UserContent};
use heiko_artifacts::{Bytes, Quotas};
use heiko_testing::scripted::ScriptedModel;
use serde_json::json;
use tokio_util::sync::CancellationToken;

use crate::common::{FnTool, memory_store, run_to_end};

#[tokio::test]
async fn oversized_user_input_and_tool_output_externalize_and_survive_resume() {
    let dir = tempfile::tempdir().unwrap();
    let artifacts = Bytes::new(dir.path(), Quotas::default()).unwrap();
    let config = SymbolicIoConfig::new(artifacts.clone())
        .with_threshold_bytes(128)
        .with_preview_bytes(32, 32);

    let huge_input = (1..=40)
        .map(|i| format!("input-line-{i:02}: alpha beta gamma"))
        .collect::<Vec<_>>()
        .join("\n");
    let huge_tool_output = (1..=40)
        .map(|i| format!("tool-line-{i:02}: delta epsilon zeta"))
        .collect::<Vec<_>>()
        .join("\n");
    let tool_payload = huge_tool_output.clone();

    let big_tool = FnTool::new(
        "big_read",
        json!({ "type": "object", "properties": {} }),
        move |_, _| {
            let text = tool_payload.clone();
            async move { Ok(ToolOutput::text(text)) }
        },
    );

    let llm = ScriptedModel::new()
        .turn(|t| t.tool_call("big_read", json!({})))
        .turn(|t| t.text("acknowledged"))
        .turn(|t| t.text("resumed acknowledged"));

    let agent = Agent::new(llm.clone()).tool(big_tool).symbolic_io(config);
    let store = memory_store().await;

    let (_events, outcome) =
        run_to_end(&agent, &store, huge_input.clone()).await;
    assert_eq!(outcome.text, "acknowledged");

    // Model must have seen compact externalized notices, NOT the raw huge strings.
    let requests = llm.requests();
    assert_eq!(requests.len(), 2);
    let first_user = match &requests[0].transcript[0] {
        Message::User(u) => match &u.content {
            UserContent::Text(t) => t.clone(),
            _ => panic!("expected text user content"),
        },
        other => panic!("expected user message, got {other:?}"),
    };
    assert!(first_user.contains("[Externalized user_input: art:"));
    assert!(first_user.len() < huge_input.len());

    let tool_msg = requests[1]
        .transcript
        .iter()
        .find_map(|m| match m {
            Message::ToolResult(tr) => Some(tr),
            _ => None,
        })
        .expect("tool result message");
    let tool_text = tool_msg
        .content
        .iter()
        .filter_map(|b| b.as_text())
        .collect::<Vec<_>>()
        .join("\n");
    assert!(tool_text.contains("[Externalized tool_output:big_read: art:"));
    assert!(tool_text.len() < huge_tool_output.len());

    // Persisted symbolic records hold the authorized artifacts and match exact bytes.
    let raw_records =
        store.records(&outcome.run.0, RECORD_PLUGIN).await.unwrap();
    assert_eq!(raw_records.len(), 2);
    let handles: Vec<ExternalizedHandle> = raw_records
        .iter()
        .map(|r| serde_json::from_str(r).unwrap())
        .collect();
    let cancel = CancellationToken::new();
    let restored_input = String::from_utf8(
        artifacts
            .read_bytes(&handles[0].artifact, huge_input.len() as u64, &cancel)
            .unwrap(),
    )
    .unwrap();
    assert_eq!(restored_input, huge_input);
    let restored_tool = String::from_utf8(
        artifacts
            .read_bytes(
                &handles[1].artifact,
                huge_tool_output.len() as u64,
                &cancel,
            )
            .unwrap(),
    )
    .unwrap();
    assert_eq!(restored_tool, huge_tool_output);

    // Resuming should preserve both grants exactly once.
    let resumed_outcome = agent
        .resume(&outcome.run)
        .run("short follow-up", &store)
        .await
        .unwrap();
    assert_eq!(resumed_outcome.text, "resumed acknowledged");
    let resumed_records = store
        .records(&resumed_outcome.run.0, RECORD_PLUGIN)
        .await
        .unwrap();
    assert_eq!(resumed_records.len(), 2);
}

#[tokio::test]
async fn small_inputs_and_outputs_stay_inline_without_artifacts() {
    let dir = tempfile::tempdir().unwrap();
    let artifacts = Bytes::new(dir.path(), Quotas::default()).unwrap();
    let config = SymbolicIoConfig::new(artifacts).with_threshold_bytes(1024);

    let llm = ScriptedModel::new().turn(|t| t.text("ok"));
    let agent = Agent::new(llm.clone()).symbolic_io(config);
    let store = memory_store().await;

    let (_events, outcome) = run_to_end(&agent, &store, "small prompt").await;
    assert_eq!(outcome.text, "ok");

    let raw_records =
        store.records(&outcome.run.0, RECORD_PLUGIN).await.unwrap();
    assert!(raw_records.is_empty());

    let requests = llm.requests();
    let first_user = match &requests[0].transcript[0] {
        Message::User(u) => match &u.content {
            UserContent::Text(t) => t.as_str(),
            _ => panic!("expected text"),
        },
        _ => panic!("expected user"),
    };
    assert_eq!(first_user, "small prompt");
}

/// Whatever its length, an output of a tool that must arrive whole stays
/// in the conversation up to the limit for such a tool, and any other
/// only up to the usual one.
#[hegel::test(test_cases = 60)]
fn a_whole_output_stays_up_to_its_own_limit(tc: hegel::TestCase) {
    use hegel::generators as gs;
    use heiko_agent::{
        symbolic_io::{
            DEFAULT_THRESHOLD_BYTES,
            WHOLE_LIMIT_BYTES,
            externalize_tool_output,
        },
        tool::ToolOutput,
    };

    let edge = tc.draw(gs::sampled_from(vec![
        DEFAULT_THRESHOLD_BYTES,
        WHOLE_LIMIT_BYTES,
    ]));
    let len = edge - 20 + tc.draw(gs::integers::<usize>().max_value(40));
    let whole = tc.draw(gs::booleans());
    let dir = tempfile::tempdir().unwrap();
    let store = Bytes::new(dir.path(), Quotas::default()).unwrap();
    let text = "x".repeat(len);
    let (output, moved) = tokio::runtime::Runtime::new().unwrap().block_on(
        externalize_tool_output(
            &SymbolicIoConfig::new(store),
            "guide",
            whole,
            ToolOutput::text(text.clone()),
            &Default::default(),
        ),
    );
    let limit = if whole {
        WHOLE_LIMIT_BYTES
    } else {
        DEFAULT_THRESHOLD_BYTES
    };
    assert_eq!(moved.is_empty(), len <= limit, "{len} {whole}");
    assert_eq!(output.text_content() == text, len <= limit);
}

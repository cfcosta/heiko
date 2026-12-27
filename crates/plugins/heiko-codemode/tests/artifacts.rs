//! Integration and property tests for unified `heiko-artifacts` support in
//! `heiko-codemode-host`:
//! - Artifact-backed truncation spills (no `$TMPDIR/heiko-codemode-*.txt`)
//! - Artifact-backed `store`/`load` removing the 1 MiB cap across session resumes
//! - `artifacts.write`, `artifacts.read_range`, and `final_artifact` (`FINAL_VAR`)
//! - Reading `heiko-agent` symbolic I/O handles from `codemode` scripts

#![allow(
    clippy::disallowed_methods,
    reason = "a test is a synchronous entry point (ADR 0028)"
)]

use futures_util::StreamExt;
use hegel::{TestCase, generators as gs};
use heiko_agent::{
    agent::Agent,
    event::RunEvent,
    symbolic_io::SymbolicIoConfig,
};
use heiko_artifacts::{Bytes, Quotas};
use heiko_codemode::{
    Codemode,
    PLUGIN,
    Published,
    artifact_bridge::format_artifact_spill,
};
use heiko_testing::scripted::ScriptedModel;
use serde_json::json;
use tokio_util::sync::CancellationToken;

async fn memory_store() -> heiko_store::Store {
    heiko_store_sqlite::memory().await.unwrap()
}

fn tool_end_outputs(
    events: &[RunEvent],
) -> Vec<(&heiko_agent::tool::ToolOutput, bool)> {
    events
        .iter()
        .filter_map(|event| match event {
            RunEvent::ToolEnd {
                output,
                is_error,
                parent: None,
                ..
            } => Some((output.as_ref(), *is_error)),
            _ => None,
        })
        .collect()
}

fn script_model(script: String, reply: &'static str) -> ScriptedModel {
    ScriptedModel::new()
        .turn(move |t| t.tool_call("codemode", json!({ "code": script })))
        .turn(move |t| t.text(reply))
}

#[tokio::test]
async fn truncation_spills_to_artifact_handle_and_is_readable_in_next_script() {
    let dir = tempfile::tempdir().unwrap();
    let bytes = Bytes::new(dir.path(), Quotas::default()).unwrap();

    // Turn 1: emit 200 lines under a tiny max_output_tokens budget -> spills to art:<id>.
    let script1 = "-- @options: {\"max_output_tokens\": 20}\n\
        for i = 1, 200 do text('row-' .. i .. ': payload-data') end"
        .to_owned();

    let llm = script_model(script1, "spilled");
    let agent = Agent::new(llm)
        .plugin(Codemode::new(None).with_artifacts(bytes.clone()));
    let store = memory_store().await;

    let mut run = agent.start("generate big output", &store);
    let events: Vec<RunEvent> = run.events().collect().await;
    let outcome = run.outcome().await.unwrap();
    assert_eq!(outcome.text, "spilled");

    let outputs = tool_end_outputs(&events);
    assert_eq!(outputs.len(), 1);
    let (out1, is_err) = outputs[0];
    assert!(!is_err);
    let text1 = out1.text_content();
    assert!(text1.contains("Warning: truncated output"));
    assert!(text1.contains("Total output lines: 200"));
    assert!(text1.contains("[Full output artifact: art:"));
    assert!(!text1.contains("heiko-codemode-"));

    let details = out1.details.as_ref().expect("details");
    let spill = &details["spill_artifact"];
    let handle = spill["handle"].as_str().expect("spill handle");
    assert!(handle.starts_with("art:"));
    assert_eq!(spill["lines"], json!(200));

    // Fork and read the spilled artifact back from a follow-up codemode script!
    let script2 = format!(
        "local p1 = artifacts.read_range({handle:?}, 0, 65536, 'utf8')\n\
         assert(p1.eof, 'expected full spill in one page')\n\
         return {{ len = #p1.data, has_first = string.find(p1.data, 'row-1:', 1, true) ~= nil, has_last = string.find(p1.data, 'row-200: payload-data', 1, true) ~= nil }}"
    );
    let llm2 = script_model(script2, "read back");
    let agent2 =
        Agent::new(llm2).plugin(Codemode::new(None).with_artifacts(bytes));

    let mut resumed_run =
        agent2.resume(&outcome.run).start("read spill", &store);
    let resumed_events: Vec<RunEvent> = resumed_run.events().collect().await;
    let resumed_outcome = resumed_run.outcome().await.unwrap();
    assert_eq!(resumed_outcome.text, "read back");

    let resumed_outputs = tool_end_outputs(&resumed_events);
    assert_eq!(resumed_outputs.len(), 1);
    assert!(
        !resumed_outputs[0].1,
        "script2 failed: {}",
        resumed_outputs[0].0.text_content()
    );
    let text2 = resumed_outputs[0].0.text_content();
    assert!(text2.contains("\"has_first\":true"));
    assert!(text2.contains("\"has_last\":true"));
}

#[tokio::test]
async fn store_and_load_spill_over_one_megabyte_and_survive_resume() {
    let dir = tempfile::tempdir().unwrap();
    let bytes = Bytes::new(dir.path(), Quotas::default()).unwrap();

    // > 1.2 MiB JSON payload — exceeds the legacy 256 KiB / 1 MiB caps!
    let script1 = r#"
        local chunk = string.rep("x", 1024)
        local arr = {}
        for i = 1, 1300 do
            arr[i] = chunk .. "-" .. tostring(i)
        end
        store("huge_data", { count = 1300, items = arr })
        local loaded = load("huge_data")
        assert(loaded.count == 1300, "count mismatch")
        assert(loaded.items[1] == chunk .. "-1", "first item mismatch")
        assert(loaded.items[1300] == chunk .. "-1300", "last item mismatch")
        return "stored_and_verified"
    "#
    .to_owned();

    let llm1 = script_model(script1, "done1");
    let agent1 = Agent::new(llm1).plugin(
        Codemode::new(None)
            .with_artifacts(bytes.clone())
            .with_store_inline_threshold(1024),
    );
    let store = memory_store().await;

    let mut run1 = agent1.start("store huge", &store);
    let events1: Vec<RunEvent> = run1.events().collect().await;
    let outcome1 = run1.outcome().await.unwrap();
    assert_eq!(outcome1.text, "done1");
    let outputs1 = tool_end_outputs(&events1);
    assert!(
        !outputs1[0].1,
        "script1 failed: {}",
        outputs1[0].0.text_content()
    );
    assert!(outputs1[0].0.text_content().contains("stored_and_verified"));

    // Only a typed reference should appear in the compact store record.
    let records = store.records(&outcome1.run.0, PLUGIN).await.unwrap();
    let store_record = records
        .iter()
        .find(|body| body.contains("\"kind\":\"store\""))
        .expect("store record");
    assert!(
        store_record.len() < 1024,
        "store record should be compact, was {} bytes",
        store_record.len()
    );
    let record: serde_json::Value = serde_json::from_str(store_record).unwrap();
    assert!(
        record["changes"]["huge_data"]["artifact"]["size_bytes"]
            .as_u64()
            .unwrap()
            > 1_000_000
    );

    // Fork from checkpoint and load("huge_data") in a fresh run!
    let script2 = r#"
        local loaded = load("huge_data")
        assert(loaded ~= nil, "huge_data missing after resume")
        assert(loaded.count == 1300, "resumed count mismatch")
        assert(#loaded.items == 1300, "resumed len mismatch")
        assert(string.sub(loaded.items[1300], -5) == "-1300", "resumed tail mismatch")
        return "resumed_verified"
    "#
    .to_owned();
    let llm2 = script_model(script2, "done2");
    let agent2 = Agent::new(llm2).plugin(
        Codemode::new(None)
            .with_artifacts(bytes)
            .with_store_inline_threshold(1024),
    );
    let mut run2 = agent2
        .resume(&outcome1.run)
        .start("load huge after resume", &store);
    let events2: Vec<RunEvent> = run2.events().collect().await;
    let outcome2 = run2.outcome().await.unwrap();
    assert_eq!(outcome2.text, "done2");
    let outputs2 = tool_end_outputs(&events2);
    assert!(
        !outputs2[0].1,
        "script2 failed: {}",
        outputs2[0].0.text_content()
    );
    assert!(outputs2[0].0.text_content().contains("resumed_verified"));
}

#[tokio::test]
async fn final_artifact_and_artifacts_api_round_trip_and_reject_unauthorized() {
    let dir = tempfile::tempdir().unwrap();
    let bytes = Bytes::new(dir.path(), Quotas::default()).unwrap();

    let script = r#"
        local body = "header\n" .. string.rep("data-row\n", 500)
        local art = artifacts.write(body, "assembled_report")
        assert(string.sub(art.handle, 1, 4) == "art:", "handle prefix")
        assert(art.size_bytes == #body, "size mismatch")

        local p1 = artifacts.read_range(art.handle, 0, 16, "utf8")
        assert(p1.data == "header\ndata-row\n", "first page mismatch")
        assert(not p1.eof, "should not be eof")

        -- Forged / unauthorized artifact ID must fail closed.
        local ok_forged = pcall(function()
            artifacts.read_range("art:0199b283-f06a-722b-8c75-476700ee3488", 0, 16)
        end)
        assert(not ok_forged, "forged artifact must be denied")

        local ok_final_forged = pcall(function()
            final_artifact("art:0199b283-f06a-722b-8c75-476700ee3488")
        end)
        assert(not ok_final_forged, "forged final_artifact must be denied")

        final_artifact(art.handle)
    "#
    .to_owned();

    let llm = script_model(script, "delivered");
    let agent = Agent::new(llm)
        .plugin(Codemode::new(None).with_artifacts(bytes.clone()));
    let store = memory_store().await;

    let mut run = agent.start("assemble report", &store);
    let events: Vec<RunEvent> = run.events().collect().await;
    let outcome = run.outcome().await.unwrap();
    assert_eq!(outcome.text, "delivered");

    let outputs = tool_end_outputs(&events);
    assert_eq!(outputs.len(), 1);
    let (out, is_err) = outputs[0];
    assert!(!is_err, "script failed: {}", out.text_content());
    assert!(out.text_content().contains("[Final artifact: art:"));

    let details = out.details.as_ref().expect("details");
    let final_art = &details["final_artifact"];
    let artifact: heiko_artifacts::Artifact = serde_json::from_value(json!({
        "id": final_art["id"],
        "digest": final_art["digest"],
        "size_bytes": final_art["size_bytes"],
    }))
    .unwrap();
    let expected = format!("header\n{}", "data-row\n".repeat(500));
    let actual = String::from_utf8(
        bytes
            .read_bytes(
                &artifact,
                expected.len() as u64,
                &CancellationToken::new(),
            )
            .unwrap(),
    )
    .unwrap();
    assert_eq!(actual, expected);
}

#[tokio::test]
async fn codemode_reads_externalized_symbolic_user_input_handle() {
    let dir = tempfile::tempdir().unwrap();
    let bytes = Bytes::new(dir.path(), Quotas::default()).unwrap();

    let huge_prompt = (1..=30)
        .map(|i| format!("prompt-entry-{i:02}: symbolic-io-payload"))
        .collect::<Vec<_>>()
        .join("\n");

    let llm = script_model("return 'placeholder'".to_owned(), "done");

    let agent = Agent::new(llm)
        .symbolic_io(
            SymbolicIoConfig::new(bytes.clone()).with_threshold_bytes(128),
        )
        .plugin(Codemode::new(None).with_artifacts(bytes.clone()));
    let store = memory_store().await;

    let outcome1 = agent.run(huge_prompt.clone(), &store).await.unwrap();
    let raw_sym = store
        .records(&outcome1.run.0, heiko_agent::symbolic_io::RECORD_PLUGIN)
        .await
        .unwrap();
    assert_eq!(raw_sym.len(), 1);
    let sym: heiko_agent::symbolic_io::ExternalizedHandle =
        serde_json::from_str(&raw_sym[0]).unwrap();

    let read_script = format!(
        "local r = artifacts.read_range({:?}, 0, 65536, 'utf8')\n\
         assert(r.eof, 'expected whole prompt')\n\
         return r.data",
        sym.handle
    );
    let llm2 = script_model(read_script, "verified");
    let agent2 = Agent::new(llm2)
        .symbolic_io(
            SymbolicIoConfig::new(bytes.clone()).with_threshold_bytes(128),
        )
        .plugin(Codemode::new(None).with_artifacts(bytes));

    let mut run2 = agent2.resume(&outcome1.run).start("inspect", &store);
    let events2: Vec<RunEvent> = run2.events().collect().await;
    let outcome2 = run2.outcome().await.unwrap();
    assert_eq!(outcome2.text, "verified");
    let outputs2 = tool_end_outputs(&events2);
    assert!(
        !outputs2[0].1,
        "read_script failed: {}",
        outputs2[0].0.text_content()
    );
    assert!(outputs2[0].0.text_content().contains("prompt-entry-01:"));
    assert!(
        outputs2[0]
            .0
            .text_content()
            .contains("prompt-entry-30: symbolic-io-payload")
    );
}

#[hegel::test(test_cases = 100)]
fn format_artifact_spill_includes_handle_metadata_and_stays_valid_utf8(
    tc: TestCase,
) {
    let text = tc.draw(gs::text().max_size(500));
    let budget = tc.draw(gs::integers::<u64>().min_value(1).max_value(80));
    let fake_handle = Published {
        artifact: serde_json::from_value(serde_json::json!({"id":"0199b283-f06a-722b-8c75-476700ee3488", "digest":"a".repeat(64),"size_bytes":text.len()})).unwrap(),
        lines: heiko_agent::symbolic_io::line_count(&text),
    };
    let rendered = format_artifact_spill(&text, budget, Ok(&fake_handle));
    if heiko_agent::output::estimate_tokens(&text) <= budget {
        assert_eq!(rendered, text);
    } else {
        assert!(rendered.contains(&fake_handle.artifact.handle()));
        assert!(rendered.contains(&format!("size_bytes={}", text.len())));
        assert!(!rendered.contains("heiko-codemode-"));
    }
}

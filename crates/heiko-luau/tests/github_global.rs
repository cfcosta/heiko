//! Tests for the first-class `github.*` global in `heiko-luau` codemode
//! (ADR 0095): domain dispatch, read-only table freezing, absence without the
//! `github` tool, and omission of raw `rest` / `graphql`.

#![allow(
    clippy::disallowed_methods,
    reason = "tokio::test is a synchronous test entry point (ADR 0028)"
)]

use std::sync::{Arc, Mutex};

use async_trait::async_trait;
use heiko_luau::{
    Host,
    Request,
    ToolCall,
    ToolEntry,
    ToolReply,
    options,
    run,
    store::Snapshot,
};
use serde_json::{Value, json};
use tokio_util::sync::CancellationToken;

struct FakeGithubHost {
    has_github: bool,
    seen: Arc<Mutex<Vec<Value>>>,
}

#[async_trait]
impl Host for FakeGithubHost {
    fn tools(&self) -> Vec<ToolEntry> {
        if !self.has_github {
            return Vec::new();
        }
        vec![ToolEntry {
            name: "github".into(),
            description: "Scoped GitHub domain operations".into(),
            input_schema: json!({
                "type": "object",
                "required": ["op"],
                "properties": { "op": { "type": "string" } },
                "additionalProperties": true
            }),
            output_schema: None,
            namespace: None,
            sequential: false,
        }]
    }

    async fn call_tool(&self, call: ToolCall) -> Result<ToolReply, String> {
        assert_eq!(call.name, "github");
        self.seen.lock().unwrap().push(call.args.clone());
        let reply = match call.args.get("op").and_then(Value::as_str) {
            Some("actions_runs") => ToolReply::success(json!([
                { "id": 900, "conclusion": "failure", "branch": "main" }
            ])),
            Some("actions_job_logs") => ToolReply::success(json!({
                "text": "test failed",
                "total_lines": 500,
                "truncated": true,
            })),
            Some("issues_create") => ToolReply::success(json!({
                "number": 42,
                "title": call.args["title"],
                "state": "open",
            })),
            _ => ToolReply::success(json!({ "ok": true })),
        };
        Ok(reply)
    }
}

#[tokio::test]
async fn github_global_dispatches_domain_ops_and_omits_raw_rest_graphql() {
    let seen = Arc::new(Mutex::new(Vec::new()));
    let host = Arc::new(FakeGithubHost {
        has_github: true,
        seen: seen.clone(),
    });
    let script = r#"
assert(github.rest == nil, "raw rest must not exist in agent codemode")
assert(github.graphql == nil, "raw graphql must not exist in agent codemode")
local runs = github.actions.runs("acme/api", { workflow = "ci.yml", branch = "main", limit = 5 })
assert(runs[1].id == 900)
local logs = github.actions.job_logs("acme/api", 902, { tail_lines = 100 })
assert(logs.text == "test failed")
local created = github.issues.create("acme/api", { title = "Fix flaky CI", labels = { "bug" } })
assert(created.number == 42)
return created.number
"#;
    let outcome = run(
        host,
        Request {
            call_id: "call-1".into(),
            source: options::parse(script).unwrap(),
            store: Snapshot::default(),
            cancel: CancellationToken::new(),
            inputs: Vec::new(),
        },
    )
    .await;

    assert!(
        outcome.failure.is_none(),
        "unexpected failure: {:?}",
        outcome.failure
    );

    let calls = seen.lock().unwrap();
    assert_eq!(calls.len(), 3);
    assert_eq!(
        calls[0],
        json!({ "op": "actions_runs", "repo": "acme/api", "workflow": "ci.yml", "branch": "main", "limit": 5 })
    );
    assert_eq!(
        calls[1],
        json!({ "op": "actions_job_logs", "repo": "acme/api", "job_id": 902, "tail_lines": 100 })
    );
    assert_eq!(
        calls[2],
        json!({ "op": "issues_create", "repo": "acme/api", "title": "Fix flaky CI", "labels": ["bug"] })
    );
}

#[tokio::test]
async fn github_global_is_absent_when_tool_not_offered() {
    let host = Arc::new(FakeGithubHost {
        has_github: false,
        seen: Arc::new(Mutex::new(Vec::new())),
    });
    let outcome = run(
        host,
        Request {
            call_id: "call-2".into(),
            source: options::parse("assert(github == nil)").unwrap(),
            store: Snapshot::default(),
            cancel: CancellationToken::new(),
            inputs: Vec::new(),
        },
    )
    .await;
    assert!(
        outcome.failure.is_none(),
        "unexpected failure: {:?}",
        outcome.failure
    );
}

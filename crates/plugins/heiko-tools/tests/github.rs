//! Tests for `heiko_tools::github::Github`: host delegation, artifact spill
//! for oversized Actions job logs, and permission denial propagation.

#![allow(
    clippy::disallowed_methods,
    reason = "tokio::test is a synchronous test entry point (ADR 0028)"
)]

use std::sync::{Arc, Mutex};

use async_trait::async_trait;
use heiko_agent::{
    agent::Agent,
    error::ToolError,
    plugin::Plugin,
    tool::{AgentTool, ToolCtx, ToolOutput},
};
use heiko_artifacts::{Bytes, Quotas};
use heiko_testing::scripted::ScriptedModel;
use heiko_tools::{github::Github, path::Root, plugin::CodingTools};
use heiko_ui_plugin::{
    Conversations,
    agents::{
        AgentId,
        github::{OpOutput, Operation},
    },
    registry::HostFuture,
};
use serde_json::{Value, json};

struct FakeConversations {
    allow: bool,
    big_log: bool,
}

impl Conversations for FakeConversations {
    fn running(&self, _run: &str) -> bool {
        false
    }

    fn github_op(
        &self,
        _agent: AgentId,
        op: Operation,
    ) -> HostFuture<'_, anyhow::Result<OpOutput>> {
        let allow = self.allow;
        let big_log = self.big_log;
        Box::pin(async move {
            if !allow {
                anyhow::bail!(
                    "Turn on Actions for the repository in Agent settings"
                );
            }
            match op {
                Operation::ActionsJobLogs { .. } => Ok(OpOutput {
                    value: json!({
                        "text": "last line",
                        "total_lines": 5000,
                        "truncated": true,
                    }),
                    log_bytes: big_log.then(|| vec![b'x'; 100_000]),
                }),
                _ => Ok(OpOutput {
                    value: json!({ "ok": true }),
                    log_bytes: None,
                }),
            }
        })
    }
}

#[derive(Clone)]
struct CaptureGithub {
    captured: Arc<Mutex<Vec<Value>>>,
}

struct CaptureTool {
    captured: Arc<Mutex<Vec<Value>>>,
    schema: Value,
}

#[async_trait]
impl AgentTool for CaptureTool {
    fn name(&self) -> &str {
        "capture_github"
    }

    fn description(&self) -> &str {
        "Call nested github tool and capture its structured reply"
    }

    fn parameters(&self) -> &Value {
        &self.schema
    }

    async fn call(
        &self,
        args: Value,
        ctx: ToolCtx,
    ) -> Result<ToolOutput, ToolError> {
        let recorded = match ctx.call("github", args).await {
            Ok(reply) => reply.structured.unwrap_or(Value::Null),
            Err(err) => json!({ "error": err.to_string() }),
        };
        self.captured.lock().unwrap().push(recorded);
        Ok(ToolOutput::text("ok"))
    }
}

#[async_trait]
impl Plugin for CaptureGithub {
    fn name(&self) -> &str {
        "capture-github"
    }

    fn tools(&self) -> Vec<Arc<dyn AgentTool>> {
        vec![Arc::new(CaptureTool {
            captured: self.captured.clone(),
            schema: json!({ "type": "object", "additionalProperties": true }),
        })]
    }
}

#[tokio::test]
async fn job_logs_spill_oversized_bytes_into_artifact() {
    let dir = tempfile::tempdir().unwrap();
    let bytes =
        Bytes::new(dir.path().join("artifacts"), Quotas::default()).unwrap();
    let coding = CodingTools::new(Root::new(dir.path()))
        .with_github(
            AgentId::allocate(),
            Arc::new(FakeConversations {
                allow: true,
                big_log: true,
            }),
        )
        .with_artifacts(bytes);
    let captured = Arc::new(Mutex::new(Vec::new()));
    let fixture = CaptureGithub {
        captured: captured.clone(),
    };
    let model = ScriptedModel::new()
        .turn(|turn| {
            turn.tool_call(
                "capture_github",
                json!({
                    "op": "actions_job_logs",
                    "repo": "acme/api",
                    "job_id": 42,
                    "tail_lines": 100,
                }),
            )
        })
        .turn(|turn| turn.text("done"));
    let runs = heiko_store_sqlite::memory().await.unwrap();
    Agent::new(model)
        .plugin(coding)
        .plugin(fixture)
        .run("github", &runs)
        .await
        .unwrap();

    let structured = captured.lock().unwrap().pop().expect("captured output");
    assert_eq!(structured["text"], "last line");
    assert_eq!(structured["truncated"], true);
    assert_eq!(structured["artifact"]["size_bytes"], 100_000);
    assert!(structured["artifact"]["id"].as_str().is_some());
}

#[tokio::test]
async fn denied_capability_returns_tool_error() {
    let tool = Github::new(
        AgentId::allocate(),
        Arc::new(FakeConversations {
            allow: false,
            big_log: false,
        }),
    );
    let err = tool
        .call(
            json!({
                "op": "actions_rerun",
                "repo": "acme/api",
                "run_id": 900,
            }),
            ToolCtx::detached(),
        )
        .await
        .unwrap_err();
    assert!(
        err.to_string().contains("Turn on Actions"),
        "unexpected error: {err}"
    );
}

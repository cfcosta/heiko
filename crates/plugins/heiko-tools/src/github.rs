//! `github`: nested tool powering the first-class `github.*` global in agent
//! codemode Luau (ADR 0095). Enforces per-repo capability grants on the host
//! and spills oversized Actions job logs to artifacts.

use std::{io::Cursor, sync::Arc};

use async_trait::async_trait;
use heiko_agent::{
    error::ToolError,
    tool::{AgentTool, Exposure, ToolCtx, ToolOutput},
};
use heiko_artifacts::Bytes;
use heiko_ui_plugin::{
    Conversations,
    agents::{AgentId, github::Operation},
};
use serde_json::{Value, json};

use crate::artifact_grant::publish_artifact;

const DESCRIPTION: &str = "Execute a scoped GitHub domain operation through the host's signed-in \
 GitHub connection, enforcing the agent's per-repository Read, Issues & comments, and Actions \
 grants. Oversized Actions job logs are published as artifacts, read with artifact_read.";

/// Nested `github` tool wired into an agent's codemode VM (`github.*`).
pub struct Github {
    agent: AgentId,
    conversations: Arc<dyn Conversations>,
    artifacts: Option<Bytes>,
    parameters: Value,
}

impl Github {
    pub fn new(agent: AgentId, conversations: Arc<dyn Conversations>) -> Self {
        Self {
            agent,
            conversations,
            artifacts: None,
            parameters: json!({
                "type": "object",
                "required": ["op"],
                "properties": {
                    "op": { "type": "string" }
                },
                "additionalProperties": true
            }),
        }
    }

    pub fn with_artifacts(mut self, artifacts: Bytes) -> Self {
        self.artifacts = Some(artifacts);
        self
    }
}

#[async_trait]
impl AgentTool for Github {
    fn name(&self) -> &str {
        "github"
    }

    fn description(&self) -> &str {
        DESCRIPTION
    }

    fn parameters(&self) -> &Value {
        &self.parameters
    }

    fn exposure(&self) -> Exposure {
        Exposure::Nested
    }

    async fn call(
        &self,
        args: Value,
        ctx: ToolCtx,
    ) -> Result<ToolOutput, ToolError> {
        let op: Operation = serde_json::from_value(args).map_err(|err| {
            ToolError::from(format!("invalid github arguments: {err}"))
        })?;
        let source_label = match op.repo() {
            Some(repo) => format!("github {repo}"),
            None => "github search".to_owned(),
        };
        let mut out = self
            .conversations
            .github_op(self.agent, op)
            .await
            .map_err(|err| ToolError::from(err.to_string()))?;

        if let Some(log_bytes) = out.log_bytes
            && let Some(bytes) = &self.artifacts
        {
            let grant = publish_artifact(
                bytes,
                Cursor::new(log_bytes),
                &source_label,
                &ctx,
            )
            .await?;
            if let Some(obj) = out.value.as_object_mut() {
                obj.insert(
                    "artifact".into(),
                    json!({
                        "id": grant.artifact.id(),
                        "digest": grant.artifact.digest(),
                        "size_bytes": grant.artifact.size_bytes(),
                    }),
                );
            }
        }

        let summary = out
            .value
            .get("artifact")
            .and_then(|a| a.get("id"))
            .and_then(Value::as_str)
            .map(|id| format!("{source_label} · full log in artifact {id}"))
            .unwrap_or(source_label);
        let mut output = ToolOutput::text(summary);
        output.structured = Some(out.value);
        Ok(output)
    }
}

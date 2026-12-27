//! `http`: an agent's HTTP requests (ADR 0037), a nested tool that
//! codemode's `http.request` calls. Only an agent's runs have it.
//!
//! The HTTP request/response logic, secret markers, and scrubbing live
//! in `heiko-net`; this module re-exports them and provides the [`Http`]
//! [`AgentTool`] wrapper with artifact publication for oversized bodies.

use std::io::Cursor;

use async_trait::async_trait;
use heiko_agent::{
    error::ToolError,
    tool::{AgentTool, Exposure, ToolCtx, ToolOutput},
};
use heiko_artifacts::Bytes;
pub use heiko_net::http::{
    DEFAULT_TIMEOUT,
    Fetched,
    INLINE_BODY_BYTES,
    MAX_BODY_BYTES,
    MAX_JSON_BYTES,
    MAX_TIMEOUT,
    Marker,
    Ready,
    Request,
    Response,
    SECRET_KEY,
    client,
    error_text,
    fetch,
    scrub_headers,
    secret_names,
    send,
    stream_headers,
};
use heiko_net::secrets::{Scrub, SecretStore};
use serde_json::{Value, json};

use crate::artifact_grant::publish_artifact;

/// The `http` tool: one request, from a script.
pub struct Http {
    store: SecretStore,
    client: reqwest::Client,
    artifacts: Option<Bytes>,
    parameters: Value,
    output: Value,
}

impl std::fmt::Debug for Http {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Http")
            .field("store", &self.store)
            .field("artifacts", &self.artifacts.is_some())
            .finish_non_exhaustive()
    }
}

impl Http {
    pub fn new(store: SecretStore) -> Self {
        let text_or_secret = json!({
            "anyOf": [
                {"type": "string"},
                {
                    "type": "object",
                    "required": [SECRET_KEY],
                    "properties": {
                        SECRET_KEY: {"type": "string"},
                        "prefix": {"type": "string"}
                    },
                    "additionalProperties": false
                }
            ]
        });
        Self {
            store,
            client: client(),
            artifacts: None,
            parameters: json!({
                "type": "object",
                "required": ["url"],
                "additionalProperties": false,
                "properties": {
                    "method": {"type": "string", "description": "GET when left out; also HEAD, POST, PUT, PATCH, DELETE, OPTIONS."},
                    "url": {"type": "string", "description": "An http or https URL."},
                    "headers": {
                        "type": "object",
                        "additionalProperties": text_or_secret,
                        "description": "Each a string, or a secret: http.secret(name, prefix?)."
                    },
                    "body": {
                        "description": "A string as it is, a secret, or any JSON value, sent as application/json."
                    },
                    "timeout": {
                        "type": "number",
                        "exclusiveMinimum": 0,
                        "maximum": MAX_TIMEOUT.as_secs(),
                        "description": "Seconds; 30 when left out."
                    }
                }
            }),
            output: json!({
                "type": "object",
                "required": ["status", "headers", "body", "json", "artifact", "truncated"],
                "properties": {
                    "status": {"type": "integer"},
                    "headers": {"type": "object", "additionalProperties": {"type": "string"}},
                    "body": {"type": ["string", "null"]},
                    "json": {},
                    "artifact": {
                        "type": ["object", "null"],
                        "properties": {
                            "id": {"type": "string"},
                            "digest": {"type": "string"},
                            "size_bytes": {"type": "integer"}
                        }
                    },
                    "truncated": {"type": "boolean"}
                }
            }),
        }
    }

    /// Bodies longer than [`INLINE_BODY_BYTES`] become artifacts here.
    pub fn with_artifacts(mut self, bytes: Bytes) -> Self {
        self.artifacts = Some(bytes);
        self
    }
}

#[async_trait]
impl AgentTool for Http {
    fn name(&self) -> &str {
        "http"
    }

    fn description(&self) -> &str {
        "Send one HTTP request and get { status, headers, body, json, artifact, truncated } back. \
         Headers and the body name secrets from heiko's secret store with http.secret(name, prefix?); \
         their values go in as the request leaves and are scrubbed from what comes back. \
         Redirects are not followed. A body over 64 KiB is an artifact, read with artifact_read."
    }

    fn parameters(&self) -> &Value {
        &self.parameters
    }

    fn output_schema(&self) -> Option<&Value> {
        Some(&self.output)
    }

    fn exposure(&self) -> Exposure {
        Exposure::Nested
    }

    async fn call(
        &self,
        args: Value,
        ctx: ToolCtx,
    ) -> Result<ToolOutput, ToolError> {
        let request = Request::parse(&args).map_err(ToolError::from)?;
        let secrets = self.store.read().await.map_err(|error| {
            ToolError::from(format!("heiko's secret store: {error}"))
        })?;
        let scrub = Scrub::new(&secrets);
        let ready = request.ready(&secrets).map_err(ToolError::from)?;
        let response = send(&self.client, ready, &ctx.cancel)
            .await
            .map_err(|error| ToolError::from(scrub.text(&error)))?;
        let headers = scrub_headers(&scrub, &response.headers);
        let size = response.body.len();
        let body = scrub.bytes(&response.body);
        let json_wanted = response.is_json();
        let (body, artifact, truncated) = if body.len() <= INLINE_BODY_BYTES {
            (
                Some(String::from_utf8_lossy(&body).into_owned()),
                None,
                response.cut,
            )
        } else if let Some(bytes) = &self.artifacts {
            let source = format!("http {} {}", request.method, request.url);
            let grant =
                publish_artifact(bytes, Cursor::new(body), &source, &ctx)
                    .await?;
            let artifact = json!({
                "id": grant.artifact.id(),
                "digest": grant.artifact.digest(),
                "size_bytes": grant.artifact.size_bytes(),
            });
            (None, Some(artifact), response.cut)
        } else {
            // Cut on a character's edge when the body is text.
            let end = match std::str::from_utf8(&body[..INLINE_BODY_BYTES]) {
                Err(error) if error.error_len().is_none() => {
                    error.valid_up_to()
                }
                _ => INLINE_BODY_BYTES,
            };
            (
                Some(String::from_utf8_lossy(&body[..end]).into_owned()),
                None,
                true,
            )
        };
        let json = body
            .as_deref()
            .filter(|body| json_wanted && body.len() <= MAX_JSON_BYTES)
            .and_then(|body| serde_json::from_str::<Value>(body).ok())
            .unwrap_or(Value::Null);
        let shown = match &artifact {
            Some(artifact) => format!(
                "HTTP {} · {size} bytes, in artifact {}",
                response.status, artifact["id"]
            ),
            None => format!("HTTP {} · {size} bytes", response.status),
        };
        let mut output = ToolOutput::text(shown);
        output.structured = Some(json!({
            "status": response.status,
            "headers": headers,
            "body": body,
            "json": json,
            "artifact": artifact,
            "truncated": truncated,
        }));
        Ok(output)
    }
}

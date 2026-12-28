//! `http`: an agent's HTTP requests (ADR 0037), a nested tool that
//! codemode's `http.request` calls. Only an agent's runs have it.
//!
//! The HTTP request/response logic, secret markers, and scrubbing live
//! in `heiko-net`; this module re-exports them and provides the [`Http`]
//! [`AgentTool`] wrapper with artifact publication for oversized bodies.

use std::{collections::BTreeMap, io::Cursor};

use async_trait::async_trait;
use heiko_agent::{
    error::ToolError,
    tool::{Exposure, ToolCtx, ToolOutput, TypedAdapter, TypedTool, typed},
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
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use crate::artifact_grant::publish_artifact;

const _: () = assert!(MAX_TIMEOUT.as_secs() == 60);

const DESCRIPTION: &str = "Send one HTTP request and get { status, headers, body, json, artifact, truncated } back. \
 Headers and the body name secrets from heiko's secret store with http.secret(name, prefix?); \
 their values go in as the request leaves and are scrubbed from what comes back. \
 Redirects are not followed. A body over 64 KiB is an artifact, read with artifact_read.";

/// A secret marker `{ "$secret": name, "prefix"?: text }` in a header value.
#[derive(Debug, Deserialize, Serialize, JsonSchema)]
#[serde(deny_unknown_fields)]
struct SecretMarkerArg {
    #[serde(rename = "$secret")]
    secret: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    prefix: Option<String>,
}

/// A header value: either a literal string or a secret marker.
#[derive(Debug, Deserialize, Serialize, JsonSchema)]
#[serde(untagged)]
enum HeaderValueArg {
    Text(String),
    Secret(SecretMarkerArg),
}

/// Arguments of the `http` tool.
#[derive(Debug, Deserialize, Serialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct HttpArgs {
    /// GET when left out; also HEAD, POST, PUT, PATCH, DELETE, OPTIONS.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub method: Option<String>,
    /// An http or https URL.
    pub url: String,
    /// Each a string, or a secret: http.secret(name, prefix?).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    headers: Option<BTreeMap<String, HeaderValueArg>>,
    /// A string as it is, a secret, or any JSON value, sent as application/json.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub body: Option<Value>,
    /// Seconds; 30 when left out.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[schemars(extend("exclusiveMinimum" = 0, "maximum" = 60))]
    pub timeout: Option<f64>,
}

#[derive(Clone)]
struct HttpTool {
    store: SecretStore,
    client: reqwest::Client,
    artifacts: Option<Bytes>,
}

/// The `http` tool: one request, from a script.
pub struct Http {
    tool: HttpTool,
    adapter: TypedAdapter<HttpTool>,
}

impl std::fmt::Debug for Http {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Http")
            .field("store", &self.tool.store)
            .field("artifacts", &self.tool.artifacts.is_some())
            .finish_non_exhaustive()
    }
}

impl Http {
    pub fn new(store: SecretStore) -> Self {
        let tool = HttpTool {
            store,
            client: client(),
            artifacts: None,
        };
        let adapter = typed(tool.clone());
        Self { tool, adapter }
    }

    /// Bodies longer than [`INLINE_BODY_BYTES`] become artifacts here.
    pub fn with_artifacts(mut self, bytes: Bytes) -> Self {
        self.tool.artifacts = Some(bytes);
        self.adapter = typed(self.tool.clone());
        self
    }
}

crate::delegate_agent_tool!(Http, adapter);

#[async_trait]
impl TypedTool for HttpTool {
    type Args = HttpArgs;
    const NAME: &'static str = "http";
    const DESCRIPTION: &'static str = DESCRIPTION;

    fn output_schema(&self) -> Option<Value> {
        Some(json!({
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
        }))
    }

    fn exposure(&self) -> Exposure {
        Exposure::Nested
    }

    async fn call(
        &self,
        args: HttpArgs,
        ctx: ToolCtx,
    ) -> Result<ToolOutput, ToolError> {
        let raw = serde_json::to_value(&args)?;
        let request = Request::parse(&raw).map_err(ToolError::from)?;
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

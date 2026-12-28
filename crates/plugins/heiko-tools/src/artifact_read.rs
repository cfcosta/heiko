//! Authorized, bounded artifact ranges for nested Code Mode calls.

use async_trait::async_trait;
use heiko_agent::{
    error::ToolError,
    tool::{Exposure, ToolCtx, ToolOutput, TypedAdapter, TypedTool, typed},
};
use heiko_artifacts::{Bytes, DEFAULT_RANGE_BYTES, Encoding};
use schemars::JsonSchema;
use serde::Deserialize;
use serde_json::{Value, json};

use crate::{ABORTED, artifact_grant::fold_grants};

const DESCRIPTION: &str = "Read a granted artifact by ID and byte range. UTF-8 pages end at codepoint boundaries; use base64 for binary bytes.";

#[derive(Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
struct Args {
    id: String,
    #[serde(default)]
    offset: u64,
    limit: Option<u32>,
    encoding: Option<ReadEncoding>,
}

#[derive(Debug, Clone, Copy, Deserialize, JsonSchema)]
#[serde(rename_all = "lowercase")]
enum ReadEncoding {
    Utf8,
    Base64,
}

impl From<ReadEncoding> for Encoding {
    fn from(value: ReadEncoding) -> Self {
        match value {
            ReadEncoding::Utf8 => Self::Utf8,
            ReadEncoding::Base64 => Self::Base64,
        }
    }
}

struct ArtifactReadTool {
    bytes: Option<Bytes>,
}

pub struct ArtifactRead(TypedAdapter<ArtifactReadTool>);

impl ArtifactRead {
    pub fn new(bytes: Option<Bytes>) -> Self {
        Self(typed(ArtifactReadTool { bytes }))
    }
}

crate::delegate_agent_tool!(ArtifactRead, 0);

#[async_trait]
impl TypedTool for ArtifactReadTool {
    type Args = Args;
    const NAME: &'static str = "artifact_read";
    const DESCRIPTION: &'static str = DESCRIPTION;

    fn output_schema(&self) -> Option<Value> {
        Some(json!({
            "type": "object",
            "required": ["id", "offset", "next_offset", "size_bytes", "encoding", "data", "eof", "complete"],
            "properties": {
                "id": {"type": "string"},
                "offset": {"type": "integer"},
                "next_offset": {"type": ["integer", "null"]},
                "size_bytes": {"type": "integer"},
                "encoding": {"enum": ["utf8", "base64"]},
                "data": {"type": "string"},
                "eof": {"type": "boolean"},
                "complete": {"type": "boolean"}
            }
        }))
    }

    fn exposure(&self) -> Exposure {
        Exposure::Nested
    }

    async fn call(
        &self,
        args: Args,
        ctx: ToolCtx,
    ) -> Result<ToolOutput, ToolError> {
        if ctx.cancel.is_cancelled() {
            return Err(ABORTED.into());
        }
        let plugin = ctx
            .plugin()
            .ok_or("artifact_read requires a tool plugin context")?;
        let bytes = self
            .bytes
            .clone()
            .ok_or("artifact storage is unavailable")?;
        let records = plugin.records().await.map_err(ToolError::other)?;
        let grants = fold_grants(&records).map_err(ToolError::from)?;
        let grant = grants
            .get(&args.id)
            .ok_or("artifact is not granted to this run")?;
        // Only the stored grant can supply metadata.
        let artifact = grant.artifact.clone();
        let offset = args.offset;
        let limit = args.limit.unwrap_or(DEFAULT_RANGE_BYTES);
        let encoding = args.encoding.map_or(Encoding::Utf8, Into::into);
        let cancel = ctx.cancel.clone();
        let work = tokio::task::spawn_blocking(move || {
            bytes.read_range(&artifact, offset, limit, encoding, &cancel)
        });
        let range = tokio::select! {
            biased;
            _ = ctx.cancel.cancelled() => return Err(ABORTED.into()),
            result = work => result?.map_err(ToolError::other)?,
        };
        let mut output = ToolOutput::text(format!(
            "Read artifact {} at bytes {}..{}",
            range.id,
            range.offset,
            range.next_offset.unwrap_or(range.size_bytes)
        ));
        output.structured = Some(serde_json::to_value(range)?);
        Ok(output)
    }
}

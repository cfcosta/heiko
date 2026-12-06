//! `write`: create or overwrite a file (`docs/reference/tools.md`,
//! "write"), ported from pi's `write.ts`.

use async_trait::async_trait;
use heiko_agent::{
    error::ToolError,
    tool::{AgentTool, ToolCtx, ToolOutput},
};
use heiko_ai::message::{InputBlock, TextContent};
use schemars::JsonSchema;
use serde::Deserialize;
use serde_json::{Value, json};

use crate::{ABORTED, beneath, lock, path::Root};

const DESCRIPTION: &str = "Write content to a file. Creates the file if it doesn't exist, overwrites if it does. Automatically creates parent directories.";

/// Arguments of the `write` tool.
#[derive(Debug, Clone, Deserialize, JsonSchema)]
pub struct WriteArgs {
    /// Path to the file to write (relative or absolute)
    pub path: String,
    /// Content to write to the file
    pub content: String,
}

/// The `write` tool: create or overwrite a file, under the per-path
/// lock shared with `edit`.
pub struct Write {
    root: Root,
    parameters: Value,
}

impl Write {
    pub fn new(root: Root) -> Self {
        let parameters = serde_json::to_value(schemars::schema_for!(WriteArgs))
            .expect("a generated schema is valid JSON");
        Self { root, parameters }
    }
}

#[async_trait]
impl AgentTool for Write {
    fn name(&self) -> &str {
        "write"
    }

    fn description(&self) -> &str {
        DESCRIPTION
    }

    fn parameters(&self) -> &Value {
        &self.parameters
    }

    /// Declared directly to the model and blocked inside scripts so file
    /// contents never pass through double Luau + JSON string escaping.
    fn exposure(&self) -> heiko_agent::tool::Exposure {
        heiko_agent::tool::Exposure::ModelOnly
    }

    /// The file it changes, as its path resolves: calls on one file run
    /// in the order the model made them.
    fn mutates(&self, args: &Value) -> Option<std::path::PathBuf> {
        self.root.resolve_checked(args.get("path")?.as_str()?).ok()
    }

    async fn call(
        &self,
        args: Value,
        ctx: ToolCtx,
    ) -> Result<ToolOutput, ToolError> {
        let args: WriteArgs = serde_json::from_value(args)?;
        let resolved = self.root.resolve_checked_async(&args.path).await?;
        let _guard = lock::lock(&resolved).await;

        if ctx.cancel.is_cancelled() {
            return Err(ToolError::from(ABORTED));
        }

        let place = self.root.place(&resolved)?;
        let content = args.content.clone();
        // What the file held, for the diff its card shows: nothing for a
        // new file, or one that is not text.
        let (before, created) = beneath::blocking(move || {
            place.create_parent()?;
            let before = place
                .read()
                .ok()
                .and_then(|bytes| String::from_utf8(bytes).ok());
            let created = !place.exists();
            place.write(content.as_bytes())?;
            Ok((before, created))
        })
        .await?;
        if ctx.cancel.is_cancelled() {
            return Err(ToolError::from(ABORTED));
        }

        let (diff, first_changed_line) = crate::edit::generate_diff(
            &args.path,
            before.as_deref().unwrap_or_default(),
            &args.content,
        );
        Ok(ToolOutput {
            content: vec![InputBlock::Text(TextContent {
                text: format!("Successfully wrote to {}", args.path),
                text_signature: None,
            })],
            details: Some(json!({
                "diff": diff,
                "firstChangedLine": first_changed_line,
                "created": created,
            })),
            structured: None,
        })
    }
}

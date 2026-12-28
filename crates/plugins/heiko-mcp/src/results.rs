//! What a call's `CallToolResult` becomes (`docs/reference/mcp.md`,
//! "Results"): content for the model, cut at 5,000 tokens, and the whole
//! result, never cut, for scripts.
//!
//! The result arrives as JSON (the wire's `CallToolResult`), so nothing
//! here depends on the MCP client's types.

use std::path::PathBuf;

use base64::Engine;
use heiko_agent::{
    output::{Spill, budget_blocks, truncated, truncated_async},
    tool::ToolOutput,
};
use heiko_ai::message::{ImageContent, InputBlock};
use serde::{Deserialize, Deserializer, Serialize, de::DeserializeOwned};
use serde_json::Value;

/// The most text the model gets from one call, in tokens (about
/// 20 KB). Past it, the text is cut in the middle.
pub const TEXT_TOKENS: u64 = 5_000;

/// Where the spill files of results too large or too binary for the
/// model go: `$TMPDIR`.
pub fn temp_spill() -> Spill {
    Spill::temp("heiko-mcp")
}

/// `text`, cut in the middle past [`TEXT_TOKENS`], with the whole text
/// written to a spill file.
pub fn truncate(text: &str, spill: &Spill) -> String {
    truncated(text, TEXT_TOKENS, |full| {
        spill.write(full.as_bytes(), "txt")
    })
}

/// Async counterpart to [`truncate`], spilling via [`Spill::write_async`].
pub async fn truncate_async(text: &str, spill: &Spill) -> String {
    let spill = spill.clone();
    truncated_async(text, TEXT_TOKENS, |full| async move {
        spill.write_async(full.as_bytes(), "txt").await
    })
    .await
}

/// Async counterpart to [`map_result`], offloading base64 decoding and any
/// spill file writes off the Tokio worker threads.
pub async fn map_result_async(
    server: String,
    tool: String,
    result: Value,
    spill: Spill,
) -> Mapped {
    tokio::task::spawn_blocking(move || {
        map_result(&server, &tool, &result, &spill)
    })
    .await
    .unwrap_or_else(|_| Mapped {
        output: ToolOutput::text("MCP tool result rendering panicked"),
        is_error: true,
    })
}

/// Async counterpart to [`resource_contents`], offloading base64 decoding and
/// any spill file writes off the Tokio worker threads.
pub async fn resource_contents_async(
    contents: Vec<Value>,
    spill: Spill,
) -> Vec<InputBlock> {
    tokio::task::spawn_blocking(move || resource_contents(&contents, &spill))
        .await
        .unwrap_or_default()
}

/// The text a call that failed without any says.
pub fn error_text(server: &str, tool: &str) -> String {
    format!("MCP tool {server}/{tool} returned an error")
}

/// A mapped result.
#[derive(Debug, Clone, PartialEq)]
pub struct Mapped {
    /// Content for the model; `structured` for scripts, the whole result
    /// but `_meta`.
    pub output: ToolOutput,
    /// The result's `isError`: the call fails, with `output`.
    pub is_error: bool,
}

#[derive(Default, Deserialize)]
#[serde(rename_all = "camelCase")]
struct RawCallToolResult {
    #[serde(default, deserialize_with = "ok_or_default")]
    content: Vec<Value>,
    #[serde(default, deserialize_with = "ok_or_default")]
    is_error: bool,
    #[serde(default, deserialize_with = "some_value")]
    structured_content: Option<Value>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct StructuredResult<'a> {
    content: &'a [Value],
    #[serde(skip_serializing_if = "Option::is_none")]
    structured_content: Option<&'a Value>,
    is_error: bool,
}

#[derive(Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
enum ContentBlock {
    Text {
        #[serde(default, deserialize_with = "ok_or_default")]
        text: String,
    },
    Image {
        #[serde(default, deserialize_with = "ok_or_default")]
        data: Option<String>,
        #[serde(
            default,
            rename = "mimeType",
            deserialize_with = "ok_or_default"
        )]
        mime_type: Option<String>,
    },
    Audio {
        #[serde(default, deserialize_with = "ok_or_default")]
        data: Option<String>,
        #[serde(
            default,
            rename = "mimeType",
            deserialize_with = "ok_or_default"
        )]
        mime_type: Option<String>,
    },
    ResourceLink(ResourceLink),
    Resource {
        #[serde(default, deserialize_with = "ok_or_default")]
        resource: ResourceContent,
    },
}

#[derive(Default, Deserialize)]
#[serde(rename_all = "camelCase")]
struct ResourceLink {
    #[serde(default, deserialize_with = "ok_or_default")]
    uri: String,
    #[serde(default, deserialize_with = "ok_or_default")]
    title: Option<String>,
    #[serde(default, deserialize_with = "ok_or_default")]
    name: Option<String>,
    #[serde(default, deserialize_with = "ok_or_default")]
    mime_type: Option<String>,
    #[serde(default, deserialize_with = "ok_or_default")]
    size: Option<u64>,
    #[serde(default, deserialize_with = "ok_or_default")]
    description: Option<String>,
}

impl ResourceLink {
    fn format(&self, server: &str) -> String {
        let mut text = format!("[Resource {}", self.uri);
        if let Some(title) = self.title.as_deref().or(self.name.as_deref()) {
            text.push_str(&format!(" \"{title}\""));
        }
        let mut about = Vec::new();
        if let Some(mime) = &self.mime_type {
            about.push(mime.clone());
        }
        if let Some(size) = self.size {
            about.push(size.to_string());
        }
        if !about.is_empty() {
            text.push_str(&format!(" ({})", about.join(", ")));
        }
        if let Some(description) = &self.description {
            text.push_str(&format!(": {}", description.trim_end_matches('.')));
        }
        text.push_str(&format!(
            ". Read it with read_mcp_resource (server \"{server}\")]"
        ));
        text
    }
}

#[derive(Default, Deserialize)]
#[serde(rename_all = "camelCase")]
struct ResourceContent {
    #[serde(default, deserialize_with = "ok_or_default")]
    uri: String,
    #[serde(default, deserialize_with = "ok_or_default")]
    mime_type: Option<String>,
    #[serde(default, deserialize_with = "ok_or_default")]
    text: Option<String>,
    #[serde(default, deserialize_with = "ok_or_default")]
    blob: Option<String>,
}

impl ResourceContent {
    fn into_input_block(
        self,
        spill: &Spill,
        inline_images: bool,
    ) -> InputBlock {
        if let Some(text) = self.text {
            return InputBlock::text(text);
        }
        let mime = self
            .mime_type
            .as_deref()
            .unwrap_or("application/octet-stream");
        if inline_images
            && mime.starts_with("image/")
            && let Some(data) = self.blob
        {
            return InputBlock::Image(ImageContent {
                data: data.trim().to_owned(),
                mime_type: mime.to_owned(),
            });
        }
        InputBlock::text(match save(self.blob.as_deref(), mime, spill) {
            Ok(path) => format!(
                "[Resource {} ({mime}) saved to {}]",
                self.uri,
                path.display()
            ),
            Err(error) => format!("[Resource {} ({mime}): {error}]", self.uri),
        })
    }
}

/// Deserializes a field leniently, falling back to `T::default()` if the
/// wire value has an unexpected JSON type.
fn ok_or_default<'de, T, D>(deserializer: D) -> Result<T, D::Error>
where
    T: DeserializeOwned + Default,
    D: Deserializer<'de>,
{
    Ok(Value::deserialize(deserializer)
        .ok()
        .and_then(|value| serde_json::from_value(value).ok())
        .unwrap_or_default())
}

/// Distinguishes a present `null` field (`Some(Value::Null)`) from an absent
/// field (`None`, via `#[serde(default)]`).
fn some_value<'de, D>(deserializer: D) -> Result<Option<Value>, D::Error>
where
    D: Deserializer<'de>,
{
    Value::deserialize(deserializer).map(Some)
}

/// Maps a `CallToolResult`, as JSON, for the model and for scripts.
pub fn map_result(
    server: &str,
    tool: &str,
    result: &Value,
    spill: &Spill,
) -> Mapped {
    let raw = RawCallToolResult::deserialize(result).unwrap_or_default();
    let structured = serde_json::to_value(StructuredResult {
        content: &raw.content,
        structured_content: raw.structured_content.as_ref(),
        is_error: raw.is_error,
    })
    .ok();

    let mut items: Vec<InputBlock> = raw
        .content
        .iter()
        .map(|block| content_block(server, block, spill))
        .collect();
    if items.is_empty()
        && let Some(value) = &raw.structured_content
    {
        items.push(InputBlock::text(
            serde_json::to_string_pretty(value).unwrap_or_default(),
        ));
    }
    let mut items = limit_text(items, spill);
    if raw.is_error
        && !items.iter().any(|item| matches!(item, InputBlock::Text(_)))
    {
        items.insert(0, InputBlock::text(error_text(server, tool)));
    }
    Mapped {
        output: ToolOutput {
            content: items,
            details: None,
            structured,
        },
        is_error: raw.is_error,
    }
}

pub(crate) fn text_block(text: impl Into<String>) -> InputBlock {
    InputBlock::text(text)
}

/// One content block for the model.
fn content_block(server: &str, block: &Value, spill: &Spill) -> InputBlock {
    match ContentBlock::deserialize(block) {
        Ok(ContentBlock::Text { text }) => InputBlock::text(text),
        Ok(ContentBlock::Image {
            data: Some(data),
            mime_type: Some(mime_type),
        }) => InputBlock::Image(ImageContent { data, mime_type }),
        Ok(ContentBlock::Image { .. }) => {
            InputBlock::text("[An image without data or type]")
        }
        Ok(ContentBlock::Audio { data, mime_type }) => {
            let mime = mime_type.as_deref().unwrap_or("audio");
            InputBlock::text(match save(data.as_deref(), mime, spill) {
                Ok(path) => {
                    format!("[Audio ({mime}) saved to {}]", path.display())
                }
                Err(error) => format!("[Audio ({mime}): {error}]"),
            })
        }
        Ok(ContentBlock::ResourceLink(link)) => {
            InputBlock::text(link.format(server))
        }
        Ok(ContentBlock::Resource { resource }) => {
            resource.into_input_block(spill, false)
        }
        Err(_) => InputBlock::text(block.to_string()),
    }
}

/// `[Resource <uri> "<title>" (<mime>, <size>): <description>. Read it
/// with read_mcp_resource (server "<server>")]`, each part left out when
/// the link does not have it. The title is the link's `title`, else its
/// `name`.
pub fn resource_link(server: &str, block: &Value) -> String {
    ResourceLink::deserialize(block)
        .unwrap_or_default()
        .format(server)
}

/// What a `ReadResourceResult`'s `contents` become for the model: text as
/// text, images as images, other binary saved to a spill file and named
/// by its path, the text cut past [`TEXT_TOKENS`] as a call's is. MCP
/// apps' contents are left out ([`crate::resources::is_app`]).
pub fn resource_contents(contents: &[Value], spill: &Spill) -> Vec<InputBlock> {
    let items = contents
        .iter()
        .map(|content| {
            ResourceContent::deserialize(content).unwrap_or_default()
        })
        .filter(|content| {
            !crate::resources::is_app(
                &content.uri,
                content.mime_type.as_deref(),
            )
        })
        .map(|content| content.into_input_block(spill, true))
        .collect();
    limit_text(items, spill)
}

/// Decodes base64 `data` and writes it to a spill file.
fn save(
    data: Option<&str>,
    mime: &str,
    spill: &Spill,
) -> Result<PathBuf, String> {
    let data = data.ok_or("no data")?;
    let bytes = base64::engine::general_purpose::STANDARD
        .decode(data.trim())
        .map_err(|_| "its data is not valid base64".to_owned())?;
    spill
        .write(&bytes, extension(mime))
        .map_err(|error| format!("could not be saved: {error}"))
}

fn extension(mime: &str) -> &'static str {
    match mime.split(';').next().unwrap_or_default().trim() {
        "image/png" => "png",
        "image/jpeg" => "jpg",
        "image/gif" => "gif",
        "image/webp" => "webp",
        "application/pdf" => "pdf",
        "application/json" => "json",
        "application/zip" => "zip",
        "audio/wav" | "audio/x-wav" => "wav",
        "audio/mpeg" => "mp3",
        "audio/ogg" => "ogg",
        mime if mime.starts_with("text/") => "txt",
        _ => "bin",
    }
}

/// Keeps text blocks as they are while their text fits; past
/// [`TEXT_TOKENS`], merges them into one cut block, first, images after.
fn limit_text(items: Vec<InputBlock>, spill: &Spill) -> Vec<InputBlock> {
    budget_blocks(items, TEXT_TOKENS, |full| {
        spill.write(full.as_bytes(), "txt")
    })
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    fn test_spill() -> (tempfile::TempDir, Spill) {
        let dir = tempfile::tempdir().unwrap();
        let spill = Spill::new(dir.path(), "heiko-mcp");
        (dir, spill)
    }

    fn text_of(block: &InputBlock) -> &str {
        match block {
            InputBlock::Text(t) => &t.text,
            other => panic!("expected text block, got {other:?}"),
        }
    }

    #[test]
    fn wire_edge_cases_match_lenient_mcp_contract() {
        let (_dir, spill) = test_spill();
        let audio_b64 =
            base64::engine::general_purpose::STANDARD.encode(b"RIFF");
        let img_b64 = base64::engine::general_purpose::STANDARD.encode(b"PNG");
        let result = json!({
            "content": [
                {"type": "text", "text": 123},
                {"type": "image", "data": "aGk="},
                {"type": "image", "data": 42, "mimeType": "image/png"},
                {"type": "audio", "data": audio_b64, "mimeType": "audio/wav"},
                {"type": "audio", "data": "!!!not-base64!!!"},
                {"type": "audio"},
                {"type": "resource_link", "uri": "file:///x", "size": "not-a-u64"},
                {"type": "resource"},
                {"type": "resource", "resource": "not-an-object"},
                {"type": "resource", "resource": {"uri": "file:///p.png", "mimeType": "image/png", "blob": img_b64}},
                {"type": "future_block", "foo": "bar"},
                "raw-string-block"
            ],
            "isError": "not-a-bool"
        });
        let mapped = map_result("srv", "tool", &result, &spill);
        assert!(!mapped.is_error);
        let items = &mapped.output.content;
        assert_eq!(items.len(), 12);
        assert_eq!(text_of(&items[0]), "");
        assert_eq!(text_of(&items[1]), "[An image without data or type]");
        assert_eq!(text_of(&items[2]), "[An image without data or type]");
        assert!(text_of(&items[3]).starts_with("[Audio (audio/wav) saved to "));
        assert!(text_of(&items[3]).ends_with(".wav]"));
        assert_eq!(
            text_of(&items[4]),
            "[Audio (audio): its data is not valid base64]"
        );
        assert_eq!(text_of(&items[5]), "[Audio (audio): no data]");
        assert_eq!(
            text_of(&items[6]),
            "[Resource file:///x. Read it with read_mcp_resource (server \"srv\")]"
        );
        assert_eq!(
            text_of(&items[7]),
            "[Resource  (application/octet-stream): no data]"
        );
        assert_eq!(
            text_of(&items[8]),
            "[Resource  (application/octet-stream): no data]"
        );
        // Embedded resource images in tool results are saved to spill, not inlined.
        assert!(
            text_of(&items[9])
                .starts_with("[Resource file:///p.png (image/png) saved to ")
        );
        assert!(text_of(&items[9]).ends_with(".png]"));
        assert_eq!(
            text_of(&items[10]),
            json!({"type": "future_block", "foo": "bar"}).to_string()
        );
        assert_eq!(text_of(&items[11]), "\"raw-string-block\"");
    }

    #[test]
    fn structured_content_null_and_non_array_content_preserved() {
        let (_dir, spill) = test_spill();
        let result = json!({
            "content": "not-an-array",
            "structuredContent": null,
            "isError": false
        });
        let mapped = map_result("srv", "tool", &result, &spill);
        assert_eq!(mapped.output.content.len(), 1);
        assert_eq!(text_of(&mapped.output.content[0]), "null");
        assert_eq!(
            mapped.output.structured.unwrap(),
            json!({"content": [], "structuredContent": null, "isError": false})
        );
    }
}

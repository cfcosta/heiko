//! Symbolic Large-Input Handles (RLM Choice #1): automatically externalizes
//! oversized user inputs and tool outputs into `heiko-artifacts`, placing
//! compact, constant-size handle metadata (`art:<id>`) in the root context
//! instead of blowing up the model's context window.

use std::collections::HashMap;

use heiko_ai::message::{InputBlock, TextContent, UserContent};
use heiko_artifacts::{Artifact, Bytes, PublicationLease};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use tokio_util::sync::CancellationToken;

use crate::tool::ToolOutput;

/// Default byte threshold above which user inputs and tool outputs are
/// externalized into `heiko-artifacts` (16 KiB).
pub const DEFAULT_THRESHOLD_BYTES: usize = 16 * 1024;

/// How much of the output of a tool whose output must arrive whole
/// ([`crate::tool::AgentTool::whole`]) stays inline (64 KiB).
pub const WHOLE_LIMIT_BYTES: usize = 64 * 1024;

/// The most a model should read of an artifact at once. What a script
/// prints is JSON, which is longer than the text it holds, and must stay
/// under [`DEFAULT_THRESHOLD_BYTES`] or it is moved out again.
pub const READ_BYTES: usize = 12 * 1024;

/// Default head/tail preview bytes kept inline inside the handle notice.
pub const DEFAULT_PREVIEW_BYTES: usize = 512;

/// Plugin namespace used to persist externalized artifact handles in the run's
/// append-only store so forks and nested scripts inherit authorized metadata.
pub const RECORD_PLUGIN: &str = "heiko-symbolic-io";

/// Configuration for automatic symbolic I/O externalization on an [`crate::agent::Agent`].
#[derive(Debug, Clone)]
pub struct SymbolicIoConfig {
    pub store: Bytes,
    /// Payloads strictly larger than this byte count are externalized.
    pub threshold_bytes: usize,
    /// Maximum UTF-8 bytes kept in the inline head preview.
    pub head_preview_bytes: usize,
    /// Maximum UTF-8 bytes kept in the inline tail preview.
    pub tail_preview_bytes: usize,
}

impl SymbolicIoConfig {
    /// Creates a config backed by `store` with the 16 KiB default threshold
    /// and 512-byte head/tail previews.
    pub fn new(store: Bytes) -> Self {
        Self {
            store,
            threshold_bytes: DEFAULT_THRESHOLD_BYTES,
            head_preview_bytes: DEFAULT_PREVIEW_BYTES,
            tail_preview_bytes: DEFAULT_PREVIEW_BYTES,
        }
    }

    /// Overrides the byte threshold above which text is externalized.
    pub fn with_threshold_bytes(mut self, bytes: usize) -> Self {
        self.threshold_bytes = bytes;
        self
    }

    /// Overrides the bounded head and tail preview sizes (in bytes).
    pub fn with_preview_bytes(mut self, head: usize, tail: usize) -> Self {
        self.head_preview_bytes = head;
        self.tail_preview_bytes = tail;
        self
    }
}

/// Compact, constant-size metadata describing an externalized payload.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ExternalizedHandle {
    /// Opaque handle string (`art:<uuid-v7>`).
    pub handle: String,
    /// Immutable artifact metadata (`id`, `digest`, `size_bytes`).
    pub artifact: Artifact,
    /// Total line count (at least 1 for non-empty text, 0 for empty text).
    pub lines: usize,
    /// Provenance label (e.g. `"user_input"`, `"tool_output:read"`).
    pub source: String,
    /// Bounded UTF-8 head preview.
    pub head: String,
    /// Bounded UTF-8 tail preview.
    pub tail: String,
}

impl ExternalizedHandle {
    /// Formats a constant-size inline notice for the model's root context.
    pub fn render_notice(&self) -> String {
        let mut out = format!(
            "[Externalized {source}: {handle} | id={id} | size_bytes={size} | lines={lines}]\n\
             Print at most {READ_BYTES} bytes of it at a time in codemode, because \
             a longer output is moved out again: \
             `artifacts.read_range({handle:?}, offset, {READ_BYTES}).data` or \
             `tools.artifact_read({{ id = {id:?}, offset = 0, limit = {READ_BYTES} }})`.",
            source = self.source,
            handle = self.handle,
            id = self.artifact.id(),
            size = self.artifact.size_bytes(),
            lines = self.lines,
        );
        if !self.head.is_empty() || !self.tail.is_empty() {
            out.push_str("\n\n--- head preview ---\n");
            out.push_str(&self.head);
            out.push_str("\n--- tail preview ---\n");
            out.push_str(&self.tail);
        }
        out
    }

    /// Compact JSON metadata for tool details or structured records.
    pub fn to_metadata_json(&self) -> Value {
        json!({
            "handle": self.handle,
            "id": self.artifact.id(),
            "digest": self.artifact.digest(),
            "size_bytes": self.artifact.size_bytes(),
            "lines": self.lines,
            "source": self.source,
            "head": self.head,
            "tail": self.tail,
        })
    }
}

/// Counts lines in `text` (0 for empty, otherwise `lines().count().max(1)`).
pub fn line_count(text: &str) -> usize {
    if text.is_empty() {
        0
    } else {
        text.lines().count().max(1)
    }
}

/// Returns the longest valid UTF-8 prefix of `text` of at most `max_bytes`.
pub fn preview_head(text: &str, max_bytes: usize) -> &str {
    if max_bytes >= text.len() {
        return text;
    }
    &text[..text.floor_char_boundary(max_bytes)]
}

/// Returns the longest valid UTF-8 suffix of `text` of at most `max_bytes`.
pub fn preview_tail(text: &str, max_bytes: usize) -> &str {
    if max_bytes >= text.len() {
        return text;
    }
    let start = text.ceil_char_boundary(text.len() - max_bytes);
    &text[start..]
}

/// Unconditionally publishes `text` into the artifact store and returns an
/// [`ExternalizedHandle`], bypassing `config.threshold_bytes`.
pub fn publish_text(
    config: &SymbolicIoConfig,
    source: &str,
    text: &str,
    cancel: &CancellationToken,
) -> heiko_artifacts::Result<ExternalizedHandle> {
    let (handle, _lease) = publish_leased(config, source, text, cancel)?;
    Ok(handle)
}

fn publish_leased(
    config: &SymbolicIoConfig,
    source: &str,
    text: &str,
    cancel: &CancellationToken,
) -> heiko_artifacts::Result<(ExternalizedHandle, PublicationLease)> {
    let (artifact, lease) = config
        .store
        .publish_leased_reader(text.as_bytes(), cancel)?;
    let handle = artifact.handle();
    Ok((
        ExternalizedHandle {
            handle,
            artifact,
            lines: line_count(text),
            source: source.to_owned(),
            head: preview_head(text, config.head_preview_bytes).to_owned(),
            tail: preview_tail(text, config.tail_preview_bytes).to_owned(),
        },
        lease,
    ))
}

/// Hold the publication lock until the caller has committed the edit and
/// its grant together. A failed append leaves an unreferenced object.
pub(crate) async fn publish_archive(
    config: &SymbolicIoConfig,
    text: String,
    cancel: &CancellationToken,
) -> heiko_artifacts::Result<(ExternalizedHandle, PublicationLease)> {
    let config = config.clone();
    let cancel = cancel.clone();
    tokio::task::spawn_blocking(move || {
        publish_leased(&config, "context_archive", &text, &cancel)
    })
    .await
    .map_err(|error| heiko_artifacts::Error::Io(std::io::Error::other(error)))?
}

/// Externalizes `text` synchronously when `text.len() > config.threshold_bytes`.
/// Returns `Ok(None)` when `text` fits within the inline threshold.
pub fn externalize_text(
    config: &SymbolicIoConfig,
    source: &str,
    text: &str,
    cancel: &CancellationToken,
) -> heiko_artifacts::Result<Option<ExternalizedHandle>> {
    if text.len() <= config.threshold_bytes {
        return Ok(None);
    }
    publish_text(config, source, text, cancel).map(Some)
}

/// Async counterpart to [`externalize_text`], offloading artifact publication
/// onto a blocking thread so Tokio workers are never stalled.
pub async fn externalize_text_async(
    config: &SymbolicIoConfig,
    source: &str,
    text: &str,
    cancel: &CancellationToken,
) -> heiko_artifacts::Result<Option<ExternalizedHandle>> {
    if text.len() <= config.threshold_bytes {
        return Ok(None);
    }
    let config = config.clone();
    let source = source.to_owned();
    let text = text.to_owned();
    let cancel = cancel.clone();
    tokio::task::spawn_blocking(move || {
        externalize_text(&config, &source, &text, &cancel)
    })
    .await
    .map_err(|error| heiko_artifacts::Error::Io(std::io::Error::other(error)))?
}

/// Externalizes oversized text blocks inside `UserContent`, leaving images and
/// small text blocks untouched. On storage error, fails open by keeping the
/// original text so the run is not aborted.
pub async fn externalize_user_content(
    config: &SymbolicIoConfig,
    content: UserContent,
    cancel: &CancellationToken,
) -> (UserContent, Vec<ExternalizedHandle>) {
    externalize_user_content_skipping(config, content, 0, cancel).await
}

/// Like [`externalize_user_content`], but leaves the first `skip_leading_blocks`
/// entries of `UserContent::Blocks` untouched (used to preserve plugin-injected
/// run context such as the `codemode` tool catalog).
pub async fn externalize_user_content_skipping(
    config: &SymbolicIoConfig,
    content: UserContent,
    skip_leading_blocks: usize,
    cancel: &CancellationToken,
) -> (UserContent, Vec<ExternalizedHandle>) {
    let mut handles = Vec::new();
    match content {
        UserContent::Text(text) => {
            if let Ok(Some(handle)) =
                externalize_text_async(config, "user_input", &text, cancel)
                    .await
            {
                let notice = handle.render_notice();
                handles.push(handle);
                (UserContent::Text(notice), handles)
            } else {
                (UserContent::Text(text), handles)
            }
        }
        UserContent::Blocks(blocks) => {
            let mut out = Vec::with_capacity(blocks.len());
            for (index, block) in blocks.into_iter().enumerate() {
                if index < skip_leading_blocks {
                    out.push(block);
                    continue;
                }
                match block {
                    InputBlock::Text(TextContent {
                        text,
                        text_signature,
                    }) => {
                        if let Ok(Some(handle)) = externalize_text_async(
                            config,
                            "user_input",
                            &text,
                            cancel,
                        )
                        .await
                        {
                            let notice = handle.render_notice();
                            handles.push(handle);
                            out.push(InputBlock::Text(TextContent {
                                text: notice,
                                text_signature,
                            }));
                        } else {
                            out.push(InputBlock::Text(TextContent {
                                text,
                                text_signature,
                            }));
                        }
                    }
                    other => out.push(other),
                }
            }
            (UserContent::Blocks(out), handles)
        }
    }
}

/// Externalizes oversized text blocks inside a top-level [`ToolOutput`],
/// leaving images and compact outputs untouched, and one that must arrive
/// `whole` up to [`WHOLE_LIMIT_BYTES`].
pub async fn externalize_tool_output(
    config: &SymbolicIoConfig,
    tool_name: &str,
    whole: bool,
    mut output: ToolOutput,
    cancel: &CancellationToken,
) -> (ToolOutput, Vec<ExternalizedHandle>) {
    let mut handles = Vec::new();
    let source = format!("tool_output:{tool_name}");
    for block in &mut output.content {
        if let InputBlock::Text(TextContent { text, .. }) = block
            && !(whole && text.len() <= WHOLE_LIMIT_BYTES)
            && let Ok(Some(handle)) =
                externalize_text_async(config, &source, text, cancel).await
        {
            *text = handle.render_notice();
            handles.push(handle);
        }
    }
    (output, handles)
}

/// Folds persisted [`RECORD_PLUGIN`] records into a map from raw artifact ID
/// to its authorized [`ExternalizedHandle`]. Malformed records are skipped.
pub fn fold_handles(records: &[Value]) -> HashMap<String, ExternalizedHandle> {
    let mut map = HashMap::new();
    for record in records {
        if let Ok(handle) =
            serde_json::from_value::<ExternalizedHandle>(record.clone())
        {
            map.insert(handle.artifact.id().to_owned(), handle);
        }
    }
    map
}

#[cfg(test)]
mod tests {
    use hegel::{TestCase, generators as gs};
    use heiko_artifacts::Quotas;

    use super::*;

    fn test_config(
        threshold_bytes: usize,
    ) -> (tempfile::TempDir, SymbolicIoConfig) {
        let dir = tempfile::tempdir().unwrap();
        let store = Bytes::new(dir.path(), Quotas::default()).unwrap();
        let config =
            SymbolicIoConfig::new(store).with_threshold_bytes(threshold_bytes);
        (dir, config)
    }

    #[test]
    fn small_text_stays_inline_and_large_text_externalizes_round_trip() {
        let (_dir, config) = test_config(64);
        let cancel = CancellationToken::new();

        let small = "hello world";
        assert!(
            externalize_text(&config, "user_input", small, &cancel)
                .unwrap()
                .is_none()
        );

        let large = (1..=30)
            .map(|i| format!("line-{i:02}: payload"))
            .collect::<Vec<_>>()
            .join("\n");
        let handle = externalize_text(&config, "user_input", &large, &cancel)
            .unwrap()
            .expect("oversized text should externalize");

        assert!(handle.handle.starts_with("art:"));
        assert_eq!(handle.artifact.size_bytes(), large.len() as u64);
        assert_eq!(handle.lines, 30);
        assert!(handle.head.starts_with("line-01:"));
        assert!(handle.tail.ends_with("line-30: payload"));

        let restored = config
            .store
            .read_bytes(&handle.artifact, large.len() as u64, &cancel)
            .unwrap();
        assert_eq!(String::from_utf8(restored).unwrap(), large);

        let notice = handle.render_notice();
        assert!(notice.contains(&handle.handle));
        assert!(notice.contains("size_bytes="));
        assert!(notice.contains("lines=30"));
    }

    #[hegel::test(test_cases = 100)]
    fn externalize_respects_threshold_utf8_boundaries_and_exact_bytes(
        tc: TestCase,
    ) {
        let text = tc.draw(gs::text().max_size(600));
        let threshold =
            tc.draw(gs::integers::<usize>().min_value(1).max_value(200));
        let head_max =
            tc.draw(gs::integers::<usize>().min_value(0).max_value(64));
        let tail_max =
            tc.draw(gs::integers::<usize>().min_value(0).max_value(64));

        let (_dir, base) = test_config(threshold);
        let config = base.with_preview_bytes(head_max, tail_max);
        let cancel = CancellationToken::new();

        let result =
            externalize_text(&config, "prop_test", &text, &cancel).unwrap();
        if text.len() <= threshold {
            assert!(result.is_none());
        } else {
            let handle = result.expect("must externalize over threshold");
            assert_eq!(handle.artifact.size_bytes(), text.len() as u64);
            assert!(handle.head.len() <= head_max);
            assert!(handle.tail.len() <= tail_max);
            assert!(text.starts_with(&handle.head));
            assert!(text.ends_with(&handle.tail));
            let bytes = config
                .store
                .read_bytes(&handle.artifact, text.len() as u64, &cancel)
                .unwrap();
            assert_eq!(bytes, text.as_bytes());
        }
    }
}

//! Unified `heiko-artifacts` bridge for `heiko-codemode-host`.
//!
//! Replaces `$TMPDIR/heiko-codemode-<hex>.txt` truncation spills with opaque
//! `art:<id>` artifact handles, backs transparent `store`/`load` spilling for
//! large JSON values, and exposes `artifacts.write`, `artifacts.read_range`,
//! and `final_artifact` to Luau scripts.

use std::{
    collections::HashMap,
    sync::{Arc, Mutex, OnceLock},
};

use heiko_agent::{
    output::{Cut, cut, estimate_tokens},
    plugin::PluginCtx,
    symbolic_io::line_count,
};
use heiko_artifacts::{Artifact, Bytes, Encoding, Quotas, strip_handle};
use heiko_codemode::{
    Item,
    Outcome,
    Rendered,
    store::{ArtifactGrantRecord, ArtifactMeta, Record, fold_artifacts},
};
use heiko_luau::ArtifactHandle;
use serde_json::{Value, json};
use tokio_util::sync::CancellationToken;

/// Maximum byte size readable back into a Luau VM for a spilled `store`/`load`
/// value (matches `heiko_artifacts::Quotas::default().max_artifact_bytes`).
const MAX_STORE_ARTIFACT_BYTES: u64 = 64 * 1024 * 1024;

/// Returns a process-private default `heiko-artifacts` store when a caller
/// constructs `Codemode::new(...)` without an explicit `.with_artifacts(...)`.
pub fn default_store() -> Result<Bytes, String> {
    static DEFAULT: OnceLock<Result<Bytes, String>> = OnceLock::new();
    DEFAULT
        .get_or_init(|| {
            let dir = std::env::temp_dir().join(format!(
                "heiko-codemode-artifacts-{}",
                std::process::id()
            ));
            Bytes::new(dir, Quotas::default())
                .map_err(|error| error.to_string())
        })
        .clone()
}

/// Per-codemode-call bridge between the Luau sandbox, `heiko-artifacts`, and
/// the run's persisted plugin/symbolic-I/O records.
#[derive(Clone)]
pub struct ArtifactBridge {
    bytes: Bytes,
    plugin: PluginCtx,
    cancel: CancellationToken,
    store_inline_threshold: usize,
    local: Arc<Mutex<HashMap<String, Artifact>>>,
}

impl ArtifactBridge {
    pub fn new(
        bytes: Bytes,
        plugin: PluginCtx,
        cancel: CancellationToken,
        store_inline_threshold: usize,
    ) -> Self {
        Self {
            bytes,
            plugin,
            cancel,
            store_inline_threshold,
            local: Arc::new(Mutex::new(HashMap::new())),
        }
    }

    pub fn store_inline_threshold(&self) -> usize {
        self.store_inline_threshold
    }

    /// Publishes `data` to `heiko-artifacts`, records a durable grant on the
    /// codemode plugin (so later scripts and forks inherit access), and caches
    /// the authorized metadata for the current script.
    pub async fn write_artifact(
        &self,
        data: Vec<u8>,
        source: &str,
    ) -> Result<ArtifactHandle, String> {
        let lines = std::str::from_utf8(&data).map_or(0, line_count);
        let bytes = self.bytes.clone();
        let cancel = self.cancel.clone();
        let artifact = tokio::task::spawn_blocking(move || {
            bytes.publish_bytes(&data, &cancel)
        })
        .await
        .map_err(|error| format!("artifact write task failed: {error}"))?
        .map_err(|error| format!("artifact write failed: {error}"))?;

        let meta = ArtifactMeta {
            id: artifact.id().to_owned(),
            digest: artifact.digest().to_owned(),
            size_bytes: artifact.size_bytes(),
        };
        let record = Record::Artifact(ArtifactGrantRecord {
            artifact: meta.clone(),
            source: source.to_owned(),
        });
        self.plugin.try_publish(&record).await.map_err(|error| {
            format!("could not record artifact grant: {error}")
        })?;

        self.local
            .lock()
            .expect("not poisoned")
            .insert(artifact.id().to_owned(), artifact.clone());

        Ok(ArtifactHandle {
            handle: artifact.handle(),
            id: meta.id,
            digest: meta.digest,
            size_bytes: meta.size_bytes,
            lines,
        })
    }

    /// Resolves `handle_or_id` (`art:<id>` or `<id>`) strictly against
    /// artifacts authorized for this run (local writes, codemode artifact
    /// records along the fork chain, or `heiko-agent` symbolic I/O handles).
    pub async fn resolve(
        &self,
        handle_or_id: &str,
    ) -> Result<Artifact, String> {
        let id = strip_handle(handle_or_id);
        if let Some(artifact) =
            self.local.lock().expect("not poisoned").get(id).cloned()
        {
            return Ok(artifact);
        }
        let records = self.plugin.records().await.map_err(|error| {
            format!("could not read artifact records: {error}")
        })?;
        let grants = fold_artifacts(&records);
        if let Some(meta) = grants.get(id) {
            let artifact: Artifact = serde_json::from_value(
                serde_json::to_value(meta).map_err(|e| e.to_string())?,
            )
            .map_err(|error| format!("invalid artifact metadata: {error}"))?;
            return Ok(artifact);
        }
        let symbolic =
            self.plugin.symbolic_artifacts().await.map_err(|error| {
                format!("could not read symbolic artifact records: {error}")
            })?;
        if let Some(handle) =
            symbolic.into_iter().find(|entry| entry.artifact.id() == id)
        {
            return Ok(handle.artifact);
        }
        Err(format!(
            "artifact `{handle_or_id}` is not granted to this run"
        ))
    }

    /// Resolves `handle_or_id` into an [`ArtifactHandle`] for `final_artifact`.
    pub async fn resolve_handle(
        &self,
        handle_or_id: &str,
    ) -> Result<ArtifactHandle, String> {
        let artifact = self.resolve(handle_or_id).await?;
        Ok(ArtifactHandle {
            handle: artifact.handle(),
            id: artifact.id().to_owned(),
            digest: artifact.digest().to_owned(),
            size_bytes: artifact.size_bytes(),
            lines: 0,
        })
    }

    /// Reads a bounded byte range from an authorized artifact.
    pub async fn read_range(
        &self,
        handle_or_id: &str,
        offset: u64,
        limit: u32,
        encoding: &str,
    ) -> Result<Value, String> {
        let artifact = self.resolve(handle_or_id).await?;
        let encoding = match encoding {
            "utf8" => Encoding::Utf8,
            "base64" => Encoding::Base64,
            other => {
                return Err(format!(
                    "unsupported encoding `{other}`; expected \"utf8\" or \"base64\""
                ));
            }
        };
        let bytes = self.bytes.clone();
        let cancel = self.cancel.clone();
        let range = tokio::task::spawn_blocking(move || {
            bytes.read_range(&artifact, offset, limit, encoding, &cancel)
        })
        .await
        .map_err(|error| format!("artifact read task failed: {error}"))?
        .map_err(|error| error.to_string())?;

        Ok(json!({
            "id": range.id,
            "handle": format!("art:{}", range.id),
            "offset": range.offset,
            "next_offset": range.next_offset,
            "size_bytes": range.size_bytes,
            "encoding": range.encoding,
            "data": range.data,
            "eof": range.eof,
            "complete": range.complete,
        }))
    }

    /// Reads all bytes of an artifact from authorized immutable metadata
    /// (used by artifact-backed `store`/`load`).
    pub async fn read_bytes(
        &self,
        artifact_meta: &Value,
    ) -> Result<Vec<u8>, String> {
        let artifact: Artifact = serde_json::from_value(artifact_meta.clone())
            .map_err(|error| {
                format!("invalid stored artifact reference: {error}")
            })?;
        let bytes = self.bytes.clone();
        let cancel = self.cancel.clone();
        tokio::task::spawn_blocking(move || {
            bytes.read_bytes(&artifact, MAX_STORE_ARTIFACT_BYTES, &cancel)
        })
        .await
        .map_err(|error| format!("artifact read task failed: {error}"))?
        .map_err(|error| error.to_string())
    }
}

/// Formats a compact, constant-size truncation notice backed by an `art:<id>`
/// handle, replacing the legacy `$TMPDIR/heiko-codemode-<hex>.txt` spill file.
pub fn format_artifact_spill(
    full: &str,
    max_output_tokens: u64,
    saved: Result<&ArtifactHandle, &str>,
) -> String {
    let Cut::Cut {
        head,
        tail,
        original_tokens,
        removed_tokens,
    } = cut(full, max_output_tokens)
    else {
        return full.to_owned();
    };
    let lines = line_count(full);
    let footer = match saved {
        Ok(art) => format!(
            "[Full output artifact: {handle} | id={id} | size_bytes={size} | lines={lines} \
             (read via artifacts.read_range({handle:?}, offset, limit))]",
            handle = art.handle,
            id = art.id,
            size = art.size_bytes,
        ),
        Err(error) => format!("[Full output could not be saved: {error}]"),
    };
    format!(
        "Warning: truncated output (original token count: \
         {original_tokens})\nTotal output lines: {lines}\n\n{head}…\
         {removed_tokens} tokens truncated…{tail}\n\n{footer}"
    )
}

/// Renders a finished script [`Outcome`], spilling over-budget text into
/// `heiko-artifacts` via `bridge` instead of `$TMPDIR`.
pub async fn render_outcome(
    outcome: &Outcome,
    max_output_tokens: u64,
    bridge: &ArtifactBridge,
) -> Rendered {
    let mut text_items = Vec::new();
    for item in &outcome.items {
        if let Some(text) = item.text() {
            text_items.push(text.to_owned());
        }
    }
    if let Some(failure_text) = outcome.failure_text() {
        text_items.push(failure_text);
    }
    let total_tokens: u64 = text_items.iter().map(|t| estimate_tokens(t)).sum();

    let mut spill_meta: Option<ArtifactHandle> = None;
    let mut spill_error: Option<String> = None;
    if total_tokens > max_output_tokens {
        let joined = text_items.join("\n");
        if estimate_tokens(&joined) > max_output_tokens {
            match bridge
                .write_artifact(joined.into_bytes(), "codemode_output")
                .await
            {
                Ok(handle) => spill_meta = Some(handle),
                Err(error) => spill_error = Some(error),
            }
        }
    }

    let spill_handle_ref = spill_meta.as_ref();
    let spill_err_ref = spill_error.as_deref();
    let mut rendered = outcome.render_with_spill(max_output_tokens, |full| {
        let saved = match spill_handle_ref {
            Some(art) => Ok(art),
            None => Err(spill_err_ref.unwrap_or("artifact spill unavailable")),
        };
        format_artifact_spill(full, max_output_tokens, saved)
    });

    if let Some(art) = spill_meta
        && let Some(obj) = rendered.details.as_object_mut()
    {
        obj.insert(
            "spill_artifact".into(),
            json!({
                "handle": art.handle,
                "id": art.id,
                "digest": art.digest,
                "size_bytes": art.size_bytes,
                "lines": art.lines,
            }),
        );
    }

    if let Some(final_art) = &outcome.final_artifact {
        let notice = format!(
            "[Final artifact: {} | id={} | size_bytes={}]",
            final_art.handle, final_art.id, final_art.size_bytes
        );
        let already_present = rendered
            .content
            .iter()
            .filter_map(Item::text)
            .any(|t| t.contains(&final_art.handle));
        if !already_present {
            rendered.content.push(Item::Text(notice));
        }
    }

    rendered
}

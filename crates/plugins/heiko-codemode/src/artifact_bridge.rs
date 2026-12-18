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

use async_trait::async_trait;
use heiko_agent::{
    output::{Cut, cut, estimate_tokens},
    plugin::PluginCtx,
    symbolic_io::line_count,
};
use heiko_ai::message::Usage;
use heiko_artifacts::{Artifact, Bytes, Encoding, Quotas, strip_handle};
use heiko_decide::Decider;
use heiko_luau::{
    ArtifactHandle,
    Definition,
    Host,
    Namespace,
    ToolCall,
    ToolEntry,
    ToolReply,
};
use serde_json::{Value, json};
use tokio_util::sync::CancellationToken;

use crate::{
    Item,
    Outcome,
    Rendered,
    store::{ArtifactGrantRecord, ArtifactMeta, Record, fold_artifacts},
};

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

/// Wraps any [`Host`] to forward artifact-store operations to an optional
/// [`ArtifactBridge`].
pub(crate) struct ArtifactHost<H> {
    inner: H,
    artifacts: Option<ArtifactBridge>,
}

impl<H> ArtifactHost<H> {
    pub(crate) fn new(inner: H, artifacts: Option<ArtifactBridge>) -> Self {
        Self { inner, artifacts }
    }

    fn bridge(&self) -> Result<&ArtifactBridge, String> {
        self.artifacts
            .as_ref()
            .ok_or_else(|| "artifact store is not configured".into())
    }
}

#[async_trait]
impl<H: Host> Host for ArtifactHost<H> {
    fn output_byte_limit(&self) -> usize {
        self.inner.output_byte_limit()
    }

    fn tools(&self) -> Vec<ToolEntry> {
        self.inner.tools()
    }

    fn namespaces(&self) -> Vec<Namespace> {
        self.inner.namespaces()
    }

    async fn module(
        &self,
        name: &str,
        version: Option<&str>,
    ) -> Result<Option<Definition>, String> {
        self.inner.module(name, version).await
    }

    fn has_workspace_modules(&self) -> bool {
        self.inner.has_workspace_modules()
    }

    async fn workspace_module(
        &self,
        name: &str,
    ) -> Result<Option<String>, String> {
        self.inner.workspace_module(name).await
    }

    async fn call_tool(&self, call: ToolCall) -> Result<ToolReply, String> {
        self.inner.call_tool(call).await
    }

    fn decide(&self) -> Option<Arc<dyn Decider>> {
        self.inner.decide()
    }

    fn charge(&self, usage: &Usage) {
        self.inner.charge(usage)
    }

    fn update(&self, details: Value) {
        self.inner.update(details)
    }

    fn has_artifact_store(&self) -> bool {
        self.artifacts.is_some()
    }

    fn store_inline_threshold(&self) -> usize {
        self.artifacts.as_ref().map_or(
            heiko_agent::symbolic_io::DEFAULT_THRESHOLD_BYTES,
            ArtifactBridge::store_inline_threshold,
        )
    }

    async fn write_artifact(
        &self,
        bytes: Vec<u8>,
        source: &str,
    ) -> Result<ArtifactHandle, String> {
        self.bridge()?.write_artifact(bytes, source).await
    }

    async fn read_artifact_range(
        &self,
        handle: &str,
        offset: u64,
        limit: u32,
        encoding: &str,
    ) -> Result<Value, String> {
        self.bridge()?
            .read_range(handle, offset, limit, encoding)
            .await
    }

    async fn search_artifacts(
        &self,
        query: &str,
        handles: Option<Vec<String>>,
        limit: usize,
    ) -> Result<Value, String> {
        self.bridge()?.search_artifacts(query, handles, limit).await
    }

    async fn read_artifact_bytes(
        &self,
        artifact: &Value,
    ) -> Result<Vec<u8>, String> {
        self.bridge()?.read_bytes(artifact).await
    }

    async fn resolve_artifact(
        &self,
        handle: &str,
    ) -> Result<ArtifactHandle, String> {
        self.bridge()?.resolve_handle(handle).await
    }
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

    /// Collects all unique artifacts authorized for this run (local writes,
    /// persisted codemode grants, and symbolic I/O spills).
    async fn all_authorized(&self) -> Result<Vec<Artifact>, String> {
        let mut by_id: HashMap<String, Artifact> =
            self.local.lock().expect("not poisoned").clone();
        let records = self.plugin.records().await.map_err(|error| {
            format!("could not read artifact records: {error}")
        })?;
        for (id, meta) in fold_artifacts(&records) {
            if !by_id.contains_key(&id)
                && let Ok(val) = serde_json::to_value(&meta)
                && let Ok(artifact) = serde_json::from_value::<Artifact>(val)
            {
                by_id.insert(id, artifact);
            }
        }
        let symbolic =
            self.plugin.symbolic_artifacts().await.map_err(|error| {
                format!("could not read symbolic artifact records: {error}")
            })?;
        for entry in symbolic {
            by_id
                .entry(entry.artifact.id().to_owned())
                .or_insert(entry.artifact);
        }
        let mut out: Vec<Artifact> = by_id.into_values().collect();
        out.sort_by(|a, b| a.id().cmp(b.id()));
        Ok(out)
    }

    /// BM25 full-text search across authorized UTF-8 artifacts using Tantivy.
    /// Returns ranked hits with exact `(handle, start_line, end_line,
    /// byte_offset, byte_len, score, snippet)` for `artifacts.read_range`.
    pub async fn search_artifacts(
        &self,
        query: &str,
        handles: Option<Vec<String>>,
        limit: usize,
    ) -> Result<Value, String> {
        let query = query.trim().to_owned();
        if query.is_empty() {
            return Err("search query must not be empty".into());
        }
        let artifacts = match handles {
            Some(list) => {
                let mut resolved = Vec::with_capacity(list.len());
                for handle in list {
                    resolved.push(self.resolve(&handle).await?);
                }
                resolved
            }
            None => self.all_authorized().await?,
        };
        if artifacts.is_empty() {
            return Ok(json!([]));
        }
        let limit = limit.clamp(1, 50);
        let bytes = self.bytes.clone();
        let cancel = self.cancel.clone();
        tokio::task::spawn_blocking(move || {
            bm25_search_artifacts(&bytes, &artifacts, &query, limit, &cancel)
        })
        .await
        .map_err(|error| format!("artifact search task failed: {error}"))?
    }
}

/// Maximum bytes indexed per artifact in a single `artifacts.search` call.
const MAX_SEARCH_ARTIFACT_BYTES: u64 = 4 * 1024 * 1024;
/// Lines per BM25 chunk when indexing an artifact.
const SEARCH_CHUNK_LINES: usize = 40;
/// Maximum snippet characters returned per BM25 hit.
const SEARCH_SNIPPET_CHARS: usize = 280;

fn bm25_search_artifacts(
    store: &Bytes,
    artifacts: &[Artifact],
    query_text: &str,
    limit: usize,
    cancel: &CancellationToken,
) -> Result<Value, String> {
    use tantivy::{
        Index,
        TantivyDocument,
        collector::TopDocs,
        query::QueryParser,
        schema::{STORED, STRING, Schema, TEXT, Value as _},
    };

    let mut schema_builder = Schema::builder();
    let f_handle = schema_builder.add_text_field("handle", STRING | STORED);
    let f_start = schema_builder.add_u64_field("start_line", STORED);
    let f_end = schema_builder.add_u64_field("end_line", STORED);
    let f_offset = schema_builder.add_u64_field("byte_offset", STORED);
    let f_len = schema_builder.add_u64_field("byte_len", STORED);
    let f_body = schema_builder.add_text_field("body", TEXT | STORED);
    let schema = schema_builder.build();

    let index = Index::create_in_ram(schema);
    let mut writer = index
        .writer(15_000_000)
        .map_err(|e| format!("create tantivy writer: {e}"))?;

    let mut indexed_chunks = 0usize;
    for artifact in artifacts {
        if cancel.is_cancelled() {
            return Err("artifact search cancelled".into());
        }
        if artifact.size_bytes() == 0
            || artifact.size_bytes() > MAX_SEARCH_ARTIFACT_BYTES
        {
            continue;
        }
        let Ok(raw) =
            store.read_bytes(artifact, MAX_SEARCH_ARTIFACT_BYTES, cancel)
        else {
            continue;
        };
        if raw[..raw.len().min(8192)].contains(&0) {
            continue;
        }
        let Ok(text) = std::str::from_utf8(&raw) else {
            continue;
        };
        let handle = artifact.handle();
        let mut line_starts: Vec<(usize, usize)> = Vec::new();
        let mut pos = 0usize;
        for segment in text.split_inclusive('\n') {
            line_starts.push((pos, pos + segment.len()));
            pos += segment.len();
        }
        if line_starts.is_empty() && !text.is_empty() {
            line_starts.push((0, text.len()));
        }
        let mut i = 0usize;
        while i < line_starts.len() {
            let chunk_end_idx = (i + SEARCH_CHUNK_LINES).min(line_starts.len());
            let byte_offset = line_starts[i].0;
            let byte_end = line_starts[chunk_end_idx - 1].1;
            let chunk_text = &text[byte_offset..byte_end];
            let mut doc = TantivyDocument::default();
            doc.add_text(f_handle, &handle);
            doc.add_u64(f_start, (i + 1) as u64);
            doc.add_u64(f_end, chunk_end_idx as u64);
            doc.add_u64(f_offset, byte_offset as u64);
            doc.add_u64(f_len, (byte_end - byte_offset) as u64);
            doc.add_text(f_body, chunk_text);
            writer
                .add_document(doc)
                .map_err(|e| format!("index artifact chunk: {e}"))?;
            indexed_chunks += 1;
            i = chunk_end_idx;
        }
    }
    if indexed_chunks == 0 {
        return Ok(json!([]));
    }
    writer
        .commit()
        .map_err(|e| format!("commit tantivy index: {e}"))?;

    let reader = index
        .reader()
        .map_err(|e| format!("open tantivy reader: {e}"))?;
    let searcher = reader.searcher();
    let parser = QueryParser::for_index(&index, vec![f_body]);
    let (query, _errs) = parser.parse_query_lenient(query_text);
    let top_docs = searcher
        .search(&query, &TopDocs::with_limit(limit).order_by_score())
        .map_err(|e| format!("search artifacts: {e}"))?;

    let mut hits = Vec::with_capacity(top_docs.len());
    for (score, addr) in top_docs {
        let doc: TantivyDocument = searcher
            .doc(addr)
            .map_err(|e| format!("load tantivy doc: {e}"))?;
        let handle = doc
            .get_first(f_handle)
            .and_then(|v| v.as_str())
            .unwrap_or_default();
        let start_line =
            doc.get_first(f_start).and_then(|v| v.as_u64()).unwrap_or(0);
        let end_line =
            doc.get_first(f_end).and_then(|v| v.as_u64()).unwrap_or(0);
        let byte_offset = doc
            .get_first(f_offset)
            .and_then(|v| v.as_u64())
            .unwrap_or(0);
        let byte_len =
            doc.get_first(f_len).and_then(|v| v.as_u64()).unwrap_or(0);
        let body = doc
            .get_first(f_body)
            .and_then(|v| v.as_str())
            .unwrap_or_default();
        let snippet: String = body.chars().take(SEARCH_SNIPPET_CHARS).collect();
        hits.push(json!({
            "handle": handle,
            "start_line": start_line,
            "end_line": end_line,
            "byte_offset": byte_offset,
            "byte_len": byte_len,
            "score": score,
            "snippet": snippet,
        }));
    }
    Ok(Value::Array(hits))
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

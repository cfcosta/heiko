//! Full-text BM25 search for Luau plugins, backed by Tantivy.
//!
//! Modeled after [`crate::store`]: one Tantivy index per plugin and project
//! (plus [`crate::store::APP`] for app-wide data), persistent on disk in
//! production via `MmapDirectory` and RAM-backed (`Index::create_in_ram`) in
//! tests and `heiko-plugin test`.
//!
//! Documents have a string `id`, an optional `namespace` (default `""`), and
//! arbitrary structured `fields` (strings, numbers, booleans, string arrays, or
//! nested objects). Queries support BM25 ranking across all fields or a
//! specific subset (`fields`), exact metadata filtering (`filter`), namespace
//! scoping (`namespace`), result limits (`limit`), and matched text snippets.

use std::{
    collections::{BTreeMap, BTreeSet, HashMap},
    path::{Path, PathBuf},
    sync::{Arc, Mutex},
};

use serde_json::{Map, Value, json};
use tantivy::{
    Index,
    IndexReader,
    IndexWriter,
    ReloadPolicy,
    TantivyDocument,
    Term,
    collector::TopDocs,
    directory::MmapDirectory,
    query::{BooleanQuery, Occur, Query, TermQuery},
    schema::{
        Field,
        IndexRecordOption,
        JsonObjectOptions,
        STORED,
        STRING,
        Schema,
        TextFieldIndexing,
        TextOptions,
        Value as TantivyValue,
    },
    snippet::SnippetGenerator,
    tokenizer::{
        Language,
        LowerCaser,
        RemoveLongFilter,
        Stemmer,
        TextAnalyzer,
        Token,
        TokenStream,
        Tokenizer,
        TokenizerManager,
    },
};

/// Custom code-aware + English-stemmed tokenizer name registered on every
/// [`SearchIndex`]. Splits non-alphanumeric boundaries AND `camelCase` /
/// `PascalCase` / `HTTPServer` identifier boundaries, lowercases, and stems.
const CODE_TOKENIZER: &str = "heiko_code_en";

#[derive(Clone, Default)]
struct CodeTokenizer;

struct CodeTokenStream {
    tokens: Vec<Token>,
    index: usize,
}

impl TokenStream for CodeTokenStream {
    fn advance(&mut self) -> bool {
        if self.index < self.tokens.len() {
            self.index += 1;
            true
        } else {
            false
        }
    }

    fn token(&self) -> &Token {
        &self.tokens[self.index - 1]
    }

    fn token_mut(&mut self) -> &mut Token {
        &mut self.tokens[self.index - 1]
    }
}

impl Tokenizer for CodeTokenizer {
    type TokenStream<'a> = CodeTokenStream;

    fn token_stream<'a>(&'a mut self, text: &'a str) -> Self::TokenStream<'a> {
        let mut tokens = Vec::new();
        let mut position = 0usize;
        let chars: Vec<(usize, char)> = text.char_indices().collect();
        let len = chars.len();
        let mut i = 0usize;
        while i < len {
            while i < len && !chars[i].1.is_alphanumeric() {
                i += 1;
            }
            if i >= len {
                break;
            }
            let start_idx = i;
            let start_byte = chars[start_idx].0;
            i += 1;
            while i < len && chars[i].1.is_alphanumeric() {
                let prev = chars[i - 1].1;
                let curr = chars[i].1;
                let next = chars.get(i + 1).map(|(_, c)| *c);
                // Split `camel|Case` (`lower -> Upper`) and `HTTP|Server`
                // (`Upper -> Upper + lower`).
                let camel_split = prev.is_lowercase() && curr.is_uppercase();
                let acronym_split = prev.is_uppercase()
                    && curr.is_uppercase()
                    && next.is_some_and(char::is_lowercase);
                if camel_split || acronym_split {
                    break;
                }
                i += 1;
            }
            let end_byte = if i < len { chars[i].0 } else { text.len() };
            tokens.push(Token {
                offset_from: start_byte,
                offset_to: end_byte,
                position,
                text: text[start_byte..end_byte].to_owned(),
                position_length: 1,
            });
            position += 1;
        }
        CodeTokenStream { tokens, index: 0 }
    }
}

fn code_text_analyzer() -> TextAnalyzer {
    TextAnalyzer::builder(CodeTokenizer)
        .filter(RemoveLongFilter::limit(100))
        .filter(LowerCaser)
        .filter(Stemmer::new(Language::English))
        .build()
}

/// Maximum bytes in a document `id`.
pub const MAX_ID_BYTES: usize = 4 * 1024;

/// Maximum bytes in a `namespace` name.
pub const MAX_NAMESPACE_BYTES: usize = 256;

/// Maximum serialized JSON bytes in a single document's `fields`.
pub const MAX_DOC_BYTES: usize = 1024 * 1024;

/// Maximum bytes in a single query string.
pub const MAX_QUERY_BYTES: usize = 8 * 1024;

/// Default number of hits returned by `query` when `limit` is omitted.
pub const DEFAULT_SEARCH_LIMIT: usize = 20;

/// Maximum hits returned by a single `query` call.
pub const MAX_SEARCH_LIMIT: usize = 500;

/// Maximum documents accepted by a single `reindex` batch call.
pub const MAX_REINDEX_DOCS: usize = 50_000;

/// Maximum open Tantivy indexes cached in [`SearchIndexes`].
const MAX_OPEN_INDEXES: usize = 128;

/// Maximum bytes in a project id a search index is named by.
const MAX_PROJECT_ID_BYTES: usize = 128;

/// Single-threaded writer heap budget (Tantivy minimum is 15 MiB).
const WRITER_HEAP_BYTES: usize = 15 * 1024 * 1024;

/// Separator used inside composite exact-match terms (`doc_key`, `filter_kv`).
const SEP: char = '\0';

/// One search hit returned by [`SearchIndex::query`].
#[derive(Debug, Clone, PartialEq)]
pub struct SearchHit {
    pub id: String,
    pub score: f32,
    pub snippet: Option<String>,
}

impl SearchHit {
    pub fn to_json(&self) -> Value {
        let mut obj = Map::new();
        obj.insert("id".into(), Value::String(self.id.clone()));
        obj.insert("score".into(), json!(self.score));
        if let Some(snippet) = &self.snippet {
            obj.insert("snippet".into(), Value::String(snippet.clone()));
        }
        Value::Object(obj)
    }
}

impl Drop for SearchIndex {
    fn drop(&mut self) {
        if let Ok(mut guard) = self.writer.lock()
            && guard.dirty
        {
            let _ = guard.writer.commit();
            guard.dirty = false;
        }
    }
}

/// Options for [`SearchIndex::query`].
#[derive(Debug, Clone, Default)]
pub struct QueryOpts<'a> {
    pub limit: Option<usize>,
    pub namespace: Option<&'a str>,
    pub fields: Option<&'a [String]>,
    pub filter: Option<&'a Map<String, Value>>,
}

/// Document input for [`SearchIndex::reindex`].
#[derive(Debug, Clone)]
pub struct ReindexDoc {
    pub id: String,
    pub fields: Value,
}

#[derive(Clone, Copy)]
struct SchemaFields {
    doc_key: Field,
    namespace: Field,
    id: Field,
    body: Field,
    fields: Field,
    filter_kv: Field,
}

fn build_schema() -> (Schema, SchemaFields) {
    let mut builder = Schema::builder();
    let doc_key = builder.add_text_field("doc_key", STRING);
    let namespace = builder.add_text_field("namespace", STRING | STORED);
    let id = builder.add_text_field("id", STRING | STORED);
    let text_indexing = TextFieldIndexing::default()
        .set_tokenizer(CODE_TOKENIZER)
        .set_index_option(IndexRecordOption::WithFreqsAndPositions);
    let body = builder.add_text_field(
        "body",
        TextOptions::default()
            .set_indexing_options(text_indexing.clone())
            .set_stored(),
    );
    let json_opts = JsonObjectOptions::default()
        .set_indexing_options(text_indexing)
        .set_stored();
    let fields = builder.add_json_field("fields", json_opts);
    let filter_kv = builder.add_text_field("filter_kv", STRING);
    let schema = builder.build();
    (
        schema,
        SchemaFields {
            doc_key,
            namespace,
            id,
            body,
            fields,
            filter_kv,
        },
    )
}

struct WriterState {
    writer: IndexWriter,
    dirty: bool,
}

/// One Tantivy full-text BM25 search index (persistent or RAM-backed).
pub struct SearchIndex {
    index: Index,
    reader: IndexReader,
    schema: SchemaFields,
    writer: Mutex<WriterState>,
}

impl std::fmt::Debug for SearchIndex {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("SearchIndex").finish_non_exhaustive()
    }
}

impl SearchIndex {
    /// Opens or creates a persistent Tantivy index at `dir`.
    pub fn open(dir: &Path) -> Result<Self, String> {
        std::fs::create_dir_all(dir).map_err(|error| {
            format!(
                "cannot create search index directory {}: {error}",
                dir.display()
            )
        })?;
        let (schema, fields) = build_schema();
        let mmap = MmapDirectory::open(dir).map_err(|error| {
            format!("cannot open search index at {}: {error}", dir.display())
        })?;
        let index = Index::open_or_create(mmap, schema).map_err(|error| {
            format!(
                "cannot initialize search index at {}: {error}",
                dir.display()
            )
        })?;
        Self::from_index(index, fields)
    }

    /// Creates a fast, deterministic RAM-backed Tantivy index (`create_in_ram`).
    pub fn in_memory() -> Result<Self, String> {
        let (schema, fields) = build_schema();
        let index = Index::create_in_ram(schema);
        Self::from_index(index, fields)
    }

    fn from_index(index: Index, fields: SchemaFields) -> Result<Self, String> {
        index
            .tokenizers()
            .register(CODE_TOKENIZER, code_text_analyzer());
        let writer = index
            .writer_with_num_threads(1, WRITER_HEAP_BYTES)
            .map_err(|error| format!("cannot create search writer: {error}"))?;
        let reader = index
            .reader_builder()
            .reload_policy(ReloadPolicy::Manual)
            .try_into()
            .map_err(|error| format!("cannot create search reader: {error}"))?;
        Ok(Self {
            index,
            reader,
            schema: fields,
            writer: Mutex::new(WriterState {
                writer,
                dirty: false,
            }),
        })
    }

    fn body_tokenizer_name(&self) -> String {
        let schema = self.index.schema();
        match schema.get_field_entry(self.schema.body).field_type() {
            tantivy::schema::FieldType::Str(opts) => opts
                .get_indexing_options()
                .map(|idx| idx.tokenizer().to_owned())
                .unwrap_or_else(|| "default".to_owned()),
            _ => "default".to_owned(),
        }
    }

    /// Upserts document `id` (scoped to `namespace`, default `""`) with
    /// `fields` (a string or JSON object). Writes are buffered until
    /// [`Self::commit`] or the next [`Self::query`].
    pub fn upsert(
        &self,
        id: &str,
        fields: &Value,
        namespace: Option<&str>,
    ) -> Result<(), String> {
        let ns = validate_namespace(namespace)?;
        validate_id(id)?;
        let doc = build_document(self.schema, ns, id, fields)?;
        let composite = composite_key(ns, id);
        let mut guard = self.writer.lock().expect("search writer not poisoned");
        guard.writer.delete_term(Term::from_field_text(
            self.schema.doc_key,
            &composite,
        ));
        guard.writer.add_document(doc).map_err(|error| {
            format!("cannot index document `{id}`: {error}")
        })?;
        guard.dirty = true;
        Ok(())
    }

    /// Deletes document `id` (scoped to `namespace`, default `""`).
    pub fn delete(
        &self,
        id: &str,
        namespace: Option<&str>,
    ) -> Result<(), String> {
        let ns = validate_namespace(namespace)?;
        validate_id(id)?;
        let composite = composite_key(ns, id);
        let mut guard = self.writer.lock().expect("search writer not poisoned");
        guard.writer.delete_term(Term::from_field_text(
            self.schema.doc_key,
            &composite,
        ));
        guard.dirty = true;
        Ok(())
    }

    /// Clears either a single `namespace` (when `Some`) or the entire index
    /// (when `None`).
    pub fn clear(&self, namespace: Option<&str>) -> Result<(), String> {
        let mut guard = self.writer.lock().expect("search writer not poisoned");
        match namespace {
            Some(raw) => {
                let ns = validate_namespace(Some(raw))?;
                guard.writer.delete_term(Term::from_field_text(
                    self.schema.namespace,
                    ns,
                ));
            }
            None => {
                guard.writer.delete_all_documents().map_err(|error| {
                    format!("cannot clear search index: {error}")
                })?;
            }
        }
        guard.dirty = true;
        Ok(())
    }

    /// Atomically clears (scoped to `namespace` if `Some`, else the entire
    /// index) and indexes all `docs` in one batch.
    pub fn reindex(
        &self,
        docs: &[ReindexDoc],
        namespace: Option<&str>,
    ) -> Result<(), String> {
        if docs.len() > MAX_REINDEX_DOCS {
            return Err(format!(
                "search_reindex received {} documents; at most {MAX_REINDEX_DOCS}",
                docs.len()
            ));
        }
        let ns = validate_namespace(namespace)?;
        // Validate and build every document before mutating the index so a bad
        // document never leaves the index partially cleared.
        let mut built = Vec::with_capacity(docs.len());
        for item in docs {
            validate_id(&item.id)?;
            let doc = build_document(self.schema, ns, &item.id, &item.fields)?;
            built.push((item.id.as_str(), doc));
        }
        let mut guard = self.writer.lock().expect("search writer not poisoned");
        match namespace {
            Some(_) => {
                guard.writer.delete_term(Term::from_field_text(
                    self.schema.namespace,
                    ns,
                ));
            }
            None => {
                guard.writer.delete_all_documents().map_err(|error| {
                    format!("cannot clear search index: {error}")
                })?;
            }
        }
        for (id, doc) in built {
            let composite = composite_key(ns, id);
            guard.writer.delete_term(Term::from_field_text(
                self.schema.doc_key,
                &composite,
            ));
            guard.writer.add_document(doc).map_err(|error| {
                format!("cannot index document `{id}`: {error}")
            })?;
        }
        guard.dirty = true;
        Ok(())
    }

    /// Commits any buffered writes and reloads the reader so searches see them.
    pub fn commit(&self) -> Result<(), String> {
        let mut guard = self.writer.lock().expect("search writer not poisoned");
        if !guard.dirty {
            return Ok(());
        }
        guard
            .writer
            .commit()
            .map_err(|error| format!("cannot commit search index: {error}"))?;
        guard.dirty = false;
        drop(guard);
        self.reader
            .reload()
            .map_err(|error| format!("cannot reload search reader: {error}"))?;
        Ok(())
    }

    /// Runs a BM25 full-text query against the index. Automatically flushes
    /// buffered writes first so callers always read their own writes.
    pub fn query(
        &self,
        text: &str,
        opts: QueryOpts<'_>,
    ) -> Result<Vec<SearchHit>, String> {
        if text.len() > MAX_QUERY_BYTES {
            return Err(format!(
                "search query is {} bytes; at most {MAX_QUERY_BYTES}",
                text.len()
            ));
        }
        let ns_filter = match opts.namespace {
            Some(ns) => Some(validate_namespace(Some(ns))?),
            None => None,
        };
        let limit = opts
            .limit
            .unwrap_or(DEFAULT_SEARCH_LIMIT)
            .clamp(1, MAX_SEARCH_LIMIT);

        // Flush buffered writes so queries always see prior upserts/deletes.
        self.commit()?;

        let tokenizer_name = self.body_tokenizer_name();
        let tokens =
            tokenize_query(self.index.tokenizers(), &tokenizer_name, text);
        let has_filter = opts.filter.is_some_and(|f| !f.is_empty());
        if tokens.is_empty() && !has_filter {
            return Ok(Vec::new());
        }

        // Build the text-matching clause (when text tokens are present) and
        // combine with optional namespace and metadata filters.
        let mut clauses: Vec<(Occur, Box<dyn Query>)> = Vec::new();
        let snippet_query = if !tokens.is_empty() {
            let text_query =
                build_text_query(self.schema, &tokens, opts.fields);
            clauses.push((Occur::Must, text_query));
            Some(build_body_query(self.schema, &tokens))
        } else {
            None
        };

        if let Some(ns) = ns_filter {
            clauses.push((
                Occur::Must,
                Box::new(TermQuery::new(
                    Term::from_field_text(self.schema.namespace, ns),
                    IndexRecordOption::Basic,
                )),
            ));
        }

        if let Some(filter) = opts.filter {
            for (key, value) in filter {
                let Some(clause) =
                    build_filter_clause(self.schema.filter_kv, key, value)?
                else {
                    // Empty array filter (`tags = {}`) can match nothing.
                    return Ok(Vec::new());
                };
                clauses.push((Occur::Must, clause));
            }
        }

        let final_query = BooleanQuery::new(clauses);
        let searcher = self.reader.searcher();
        // Fetch slightly more than `limit` only when needed? No, TopDocs(limit)
        // is exact for top-k BM25 scores.
        let top_docs = searcher
            .search(&final_query, &TopDocs::with_limit(limit).order_by_score())
            .map_err(|error| format!("search query failed: {error}"))?;

        let snippet_gen = snippet_query.as_deref().and_then(|q| {
            SnippetGenerator::create(&searcher, q, self.schema.body).ok()
        });

        let mut hits = Vec::with_capacity(top_docs.len());
        for (score, address) in top_docs {
            let doc: TantivyDocument = searcher
                .doc(address)
                .map_err(|e| format!("cannot load matched document: {e}"))?;
            let id = doc
                .get_first(self.schema.id)
                .and_then(|v| v.as_str())
                .unwrap_or_default()
                .to_owned();
            if id.is_empty() {
                continue;
            }
            let snippet = snippet_gen.as_ref().and_then(|generator| {
                let s = generator.snippet_from_doc(&doc);
                let frag = s.fragment().trim();
                (!frag.is_empty()).then(|| frag.to_owned())
            });
            hits.push(SearchHit { id, score, snippet });
        }

        // Deterministic ordering: highest BM25 score first, then id ascending.
        hits.sort_by(|a, b| {
            b.score.total_cmp(&a.score).then_with(|| a.id.cmp(&b.id))
        });
        Ok(hits)
    }
}

fn validate_id(id: &str) -> Result<(), String> {
    if id.is_empty() {
        return Err("search document `id` must be non-empty".into());
    }
    if id.len() > MAX_ID_BYTES {
        return Err(format!(
            "search document `id` is {} bytes; at most {MAX_ID_BYTES}",
            id.len()
        ));
    }
    if id.contains(SEP) {
        return Err("search document `id` cannot contain NUL bytes".into());
    }
    Ok(())
}

fn validate_namespace(namespace: Option<&str>) -> Result<&str, String> {
    let ns = namespace.unwrap_or("");
    if ns.len() > MAX_NAMESPACE_BYTES {
        return Err(format!(
            "search `namespace` is {} bytes; at most {MAX_NAMESPACE_BYTES}",
            ns.len()
        ));
    }
    if ns.contains(SEP) {
        return Err("search `namespace` cannot contain NUL bytes".into());
    }
    Ok(ns)
}

fn composite_key(namespace: &str, id: &str) -> String {
    let mut out = String::with_capacity(namespace.len() + 1 + id.len());
    out.push_str(namespace);
    out.push(SEP);
    out.push_str(id);
    out
}

fn filter_kv_term(key: &str, value: &str) -> String {
    let mut out = String::with_capacity(key.len() + 1 + value.len());
    out.push_str(key);
    out.push(SEP);
    out.push_str(value);
    out
}

fn scalar_to_string(value: &Value) -> Option<String> {
    match value {
        Value::String(s) => Some(s.clone()),
        Value::Number(n) => Some(n.to_string()),
        Value::Bool(b) => Some(b.to_string()),
        _ => None,
    }
}

fn collect_field_value(
    key: &str,
    value: &Value,
    body_parts: &mut Vec<String>,
    field_text: &mut Vec<String>,
    filter_pairs: &mut Vec<String>,
    depth: usize,
) {
    if depth > 8 {
        return;
    }
    match value {
        Value::Null => {}
        Value::String(s) => {
            if !s.is_empty() {
                body_parts.push(s.clone());
                field_text.push(s.clone());
            }
            filter_pairs.push(filter_kv_term(key, s));
        }
        Value::Number(n) => {
            let s = n.to_string();
            body_parts.push(s.clone());
            field_text.push(s.clone());
            filter_pairs.push(filter_kv_term(key, &s));
        }
        Value::Bool(b) => {
            let s = b.to_string();
            filter_pairs.push(filter_kv_term(key, &s));
        }
        Value::Array(items) => {
            for item in items {
                collect_field_value(
                    key,
                    item,
                    body_parts,
                    field_text,
                    filter_pairs,
                    depth + 1,
                );
            }
        }
        Value::Object(map) => {
            let mut sorted: Vec<(&String, &Value)> = map.iter().collect();
            sorted.sort_by_key(|(k, _)| *k);
            for (sub, val) in sorted {
                let nested_key = format!("{key}.{sub}");
                collect_field_value(
                    &nested_key,
                    val,
                    body_parts,
                    field_text,
                    filter_pairs,
                    depth + 1,
                );
            }
        }
    }
}

fn build_document(
    schema: SchemaFields,
    namespace: &str,
    id: &str,
    fields: &Value,
) -> Result<TantivyDocument, String> {
    let encoded_len = serde_json::to_vec(fields)
        .map_err(|error| format!("cannot serialize search fields: {error}"))?
        .len();
    if encoded_len > MAX_DOC_BYTES {
        return Err(format!(
            "search document `{id}` is {encoded_len} bytes; at most {MAX_DOC_BYTES}"
        ));
    }

    let mut body_parts = Vec::new();
    let mut filter_pairs = Vec::new();
    let mut json_fields: BTreeMap<String, tantivy::schema::OwnedValue> =
        BTreeMap::new();

    match fields {
        Value::String(s) => {
            if !s.is_empty() {
                body_parts.push(s.clone());
            }
            filter_pairs.push(filter_kv_term("body", s));
            json_fields.insert(
                "body".to_owned(),
                tantivy::schema::OwnedValue::Str(s.clone()),
            );
        }
        Value::Object(map) => {
            let mut sorted: Vec<(&String, &Value)> = map.iter().collect();
            sorted.sort_by_key(|(k, _)| *k);
            for (key, value) in sorted {
                let mut field_text = Vec::new();
                collect_field_value(
                    key,
                    value,
                    &mut body_parts,
                    &mut field_text,
                    &mut filter_pairs,
                    0,
                );
                if !field_text.is_empty() {
                    json_fields.insert(
                        key.clone(),
                        tantivy::schema::OwnedValue::Str(field_text.join(" ")),
                    );
                }
            }
        }
        _ => {
            return Err(
                "search document `fields` must be a string or table".into()
            );
        }
    }

    let mut doc = TantivyDocument::new();
    doc.add_text(schema.doc_key, composite_key(namespace, id));
    doc.add_text(schema.namespace, namespace);
    doc.add_text(schema.id, id);
    doc.add_text(schema.body, body_parts.join("\n"));
    doc.add_object(schema.fields, json_fields);
    for kv in filter_pairs {
        doc.add_text(schema.filter_kv, kv);
    }
    Ok(doc)
}

fn tokenize_query(
    manager: &TokenizerManager,
    tokenizer_name: &str,
    text: &str,
) -> Vec<String> {
    let Some(mut analyzer) = manager.get(tokenizer_name) else {
        return Vec::new();
    };
    let mut stream = analyzer.token_stream(text);
    let mut unique = BTreeSet::new();
    while stream.advance() {
        let tok = stream.token().text.as_str();
        if !tok.is_empty() {
            unique.insert(tok.to_owned());
        }
    }
    unique.into_iter().collect()
}

fn build_body_query(schema: SchemaFields, tokens: &[String]) -> Box<dyn Query> {
    let clauses: Vec<(Occur, Box<dyn Query>)> = tokens
        .iter()
        .map(|tok| {
            let term = Term::from_field_text(schema.body, tok);
            (
                Occur::Should,
                Box::new(TermQuery::new(term, IndexRecordOption::WithFreqs))
                    as Box<dyn Query>,
            )
        })
        .collect();
    Box::new(BooleanQuery::new(clauses))
}

fn build_text_query(
    schema: SchemaFields,
    tokens: &[String],
    fields: Option<&[String]>,
) -> Box<dyn Query> {
    let Some(field_names) = fields.filter(|f| !f.is_empty()) else {
        return build_body_query(schema, tokens);
    };
    let mut clauses: Vec<(Occur, Box<dyn Query>)> =
        Vec::with_capacity(tokens.len() * field_names.len());
    for field_name in field_names {
        for tok in tokens {
            let mut term =
                Term::from_field_json_path(schema.fields, field_name, false);
            term.append_type_and_str(tok);
            clauses.push((
                Occur::Should,
                Box::new(TermQuery::new(term, IndexRecordOption::WithFreqs)),
            ));
        }
    }
    Box::new(BooleanQuery::new(clauses))
}

fn build_filter_clause(
    filter_field: Field,
    key: &str,
    value: &Value,
) -> Result<Option<Box<dyn Query>>, String> {
    match value {
        Value::Array(items) => {
            if items.is_empty() {
                return Ok(None);
            }
            let mut clauses: Vec<(Occur, Box<dyn Query>)> =
                Vec::with_capacity(items.len());
            for item in items {
                let s = scalar_to_string(item).ok_or_else(|| {
                    format!(
                        "search filter `{key}` array entries must be strings, numbers, or booleans"
                    )
                })?;
                let term = Term::from_field_text(
                    filter_field,
                    &filter_kv_term(key, &s),
                );
                clauses.push((
                    Occur::Should,
                    Box::new(TermQuery::new(term, IndexRecordOption::Basic)),
                ));
            }
            Ok(Some(Box::new(BooleanQuery::new(clauses))))
        }
        other => {
            let s = scalar_to_string(other).ok_or_else(|| {
                format!(
                    "search filter `{key}` must be a string, number, boolean, or list"
                )
            })?;
            let term =
                Term::from_field_text(filter_field, &filter_kv_term(key, &s));
            Ok(Some(Box::new(TermQuery::new(
                term,
                IndexRecordOption::Basic,
            ))))
        }
    }
}

/// Validates a project id segment for filesystem-backed search index paths.
fn safe_segment(name: &str, label: &str) -> Result<String, String> {
    if name.is_empty() || name.len() > MAX_PROJECT_ID_BYTES {
        return Err(format!("{label} `{name}` is not a valid search scope"));
    }
    if name == "." || name == ".." || name.contains('/') || name.contains('\\')
    {
        return Err(format!("{label} `{name}` cannot contain path separators"));
    }
    // Percent-encode anything outside safe filename characters, matching store.rs.
    let mut out = String::with_capacity(name.len());
    for byte in name.bytes() {
        if byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_' | b'.') {
            out.push(byte as char);
        } else {
            out.push_str(&format!("%{byte:02x}"));
        }
    }
    Ok(out)
}

/// Per-plugin, per-project Tantivy search index manager (persistent on disk or
/// RAM-backed for tests), parallel to [`crate::store::Stores`].
pub struct SearchIndexes {
    root: Option<PathBuf>,
    open: Mutex<HashMap<(String, String), Arc<SearchIndex>>>,
}

impl std::fmt::Debug for SearchIndexes {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("SearchIndexes")
            .field("root", &self.root)
            .finish_non_exhaustive()
    }
}

impl SearchIndexes {
    /// Persistent search indexes under `root/<plugin>/<project>/`.
    pub fn at(root: PathBuf) -> Self {
        Self {
            root: Some(root),
            open: Mutex::new(HashMap::new()),
        }
    }

    /// Ephemeral RAM-backed Tantivy indexes (for tests and `heiko-plugin test`).
    pub fn in_memory() -> Self {
        Self {
            root: None,
            open: Mutex::new(HashMap::new()),
        }
    }

    /// Returns (opening or creating on demand) `plugin`'s search index for
    /// `project` (or [`crate::store::APP`] for app-wide search).
    pub fn of(
        &self,
        plugin: &str,
        project: &str,
    ) -> Result<Arc<SearchIndex>, String> {
        let p_seg = safe_segment(plugin, "plugin")?;
        let proj_seg = safe_segment(project, "project")?;
        let key = (plugin.to_owned(), project.to_owned());

        let mut guard = self.open.lock().expect("search indexes not poisoned");
        if let Some(existing) = guard.get(&key) {
            return Ok(Arc::clone(existing));
        }

        // Evict one entry when at capacity (only for disk-backed indexes;
        // in-memory indexes hold ephemeral data that must not vanish).
        if self.root.is_some()
            && guard.len() >= MAX_OPEN_INDEXES
            && let Some(evict_key) = guard.keys().next().cloned()
        {
            guard.remove(&evict_key);
        }

        let index = match &self.root {
            Some(root) => {
                let dir = root.join(&p_seg).join(&proj_seg);
                Arc::new(SearchIndex::open(&dir)?)
            }
            None => Arc::new(SearchIndex::in_memory()?),
        };
        guard.insert(key, Arc::clone(&index));
        Ok(index)
    }
}

/// Dispatches a single search command (`upsert`, `delete`, `clear`, `reindex`,
/// `query`) against `index`. Used by production `PluginHost`, `JobReaches`,
/// and the RAM-backed `TestHost` in `heiko-plugin test`.
pub fn dispatch_op(
    index: &SearchIndex,
    op: &str,
    args: &Value,
    call_name: &str,
) -> Result<Value, String> {
    let text = |field: &str| -> Result<String, String> {
        args[field].as_str().map(str::to_owned).ok_or_else(|| {
            format!("`{call_name}` needs its `{field}`, a string")
        })
    };
    let namespace = args["namespace"].as_str();
    match op {
        "upsert" => {
            let id = text("id")?;
            let fields = &args["fields"];
            if fields.is_null() {
                return Err(format!(
                    "`{call_name}` needs `fields`, a string or table"
                ));
            }
            index.upsert(&id, fields, namespace)?;
            Ok(Value::Null)
        }
        "delete" => {
            let id = text("id")?;
            index.delete(&id, namespace)?;
            Ok(Value::Null)
        }
        "clear" => {
            index.clear(namespace)?;
            Ok(Value::Null)
        }
        "reindex" => {
            let arr = args["docs"].as_array().ok_or_else(|| {
                format!(
                    "`{call_name}` needs `docs`, a list of `{{ id, fields }}`"
                )
            })?;
            let mut docs = Vec::with_capacity(arr.len());
            for item in arr {
                let id = item["id"].as_str().ok_or_else(|| {
                    format!("`{call_name}` doc needs `id`, a string")
                })?;
                let fields = item["fields"].clone();
                if fields.is_null() {
                    return Err(format!(
                        "`{call_name}` doc `{id}` needs `fields`"
                    ));
                }
                docs.push(ReindexDoc {
                    id: id.to_owned(),
                    fields,
                });
            }
            index.reindex(&docs, namespace)?;
            Ok(Value::Null)
        }
        "query" => {
            let query_text = args["query"].as_str().unwrap_or_default();
            let limit = args["limit"].as_u64().map(|n| n as usize);
            let fields_vec: Option<Vec<String>> = match &args["fields"] {
                Value::Array(items) => {
                    let mut out = Vec::with_capacity(items.len());
                    for item in items {
                        let s = item.as_str().ok_or_else(|| {
                            format!(
                                "`{call_name}` `fields` entries must be strings"
                            )
                        })?;
                        out.push(s.to_owned());
                    }
                    Some(out)
                }
                Value::Null => None,
                _ => {
                    return Err(format!(
                        "`{call_name}` `fields` must be a list of field names"
                    ));
                }
            };
            let filter_map = match &args["filter"] {
                Value::Object(map) => Some(map),
                Value::Null => None,
                _ => {
                    return Err(format!(
                        "`{call_name}` `filter` must be a table of field filters"
                    ));
                }
            };
            let hits = index.query(
                query_text,
                QueryOpts {
                    limit,
                    namespace,
                    fields: fields_vec.as_deref(),
                    filter: filter_map,
                },
            )?;
            Ok(Value::Array(
                hits.into_iter().map(|hit| hit.to_json()).collect(),
            ))
        }
        _ => Err(format!("unknown search operation `{op}`")),
    }
}

#[cfg(test)]
mod tests {
    use std::collections::{BTreeMap, BTreeSet};

    use hegel::generators as gs;
    use serde_json::json;

    use super::*;

    #[test]
    fn upsert_update_delete_and_bm25_ranking() {
        let idx = SearchIndex::in_memory().unwrap();
        idx.upsert(
            "a",
            &json!({
                "title": "Rust guide",
                "body": "Rust ownership and borrowing basics."
            }),
            None,
        )
        .unwrap();
        idx.upsert(
            "b",
            &json!({
                "title": "Rust Rust Rust",
                "body": "Rust compiler, Rust borrow checker, Rust macros."
            }),
            None,
        )
        .unwrap();
        idx.upsert(
            "c",
            &json!({
                "title": "Python guide",
                "body": "Dynamic typing and virtual environments."
            }),
            None,
        )
        .unwrap();

        let hits = idx.query("rust", QueryOpts::default()).unwrap();
        let ids: Vec<&str> = hits.iter().map(|h| h.id.as_str()).collect();
        assert_eq!(ids, vec!["b", "a"], "higher TF doc ranks first");
        assert!(hits[0].score > hits[1].score);
        assert!(hits[0].snippet.is_some());

        // Updating "b" replaces its terms cleanly.
        idx.upsert(
            "b",
            &json!({
                "title": "Zig guide",
                "body": "Comptime evaluation."
            }),
            None,
        )
        .unwrap();
        let hits = idx.query("rust", QueryOpts::default()).unwrap();
        let ids: Vec<&str> = hits.iter().map(|h| h.id.as_str()).collect();
        assert_eq!(ids, vec!["a"]);

        let zig_hits = idx.query("comptime", QueryOpts::default()).unwrap();
        assert_eq!(zig_hits.len(), 1);
        assert_eq!(zig_hits[0].id, "b");

        // Deleting "a" removes it from results.
        idx.delete("a", None).unwrap();
        let hits = idx.query("rust", QueryOpts::default()).unwrap();
        assert!(hits.is_empty());
    }

    #[test]
    fn multi_field_filter_and_namespace_isolation() {
        let idx = SearchIndex::in_memory().unwrap();
        idx.upsert(
            "i-1",
            &json!({
                "title": "Crash on startup",
                "body": "Occurs when Tantivy directory is read-only.",
                "tags": ["bug", "search"],
                "status": "open",
                "priority": 1
            }),
            Some("issues"),
        )
        .unwrap();
        idx.upsert(
            "i-2",
            &json!({
                "title": "Tantivy startup tuning",
                "body": "Reduce heap size for small plugins.",
                "tags": ["perf", "search"],
                "status": "closed",
                "priority": 2
            }),
            Some("issues"),
        )
        .unwrap();
        idx.upsert(
            "s-1",
            &json!({
                "title": "Tantivy skill",
                "body": "How to configure startup indexing.",
                "tags": ["search"],
                "status": "open"
            }),
            Some("skills"),
        )
        .unwrap();

        // Field-restricted search: "Tantivy" is in title of i-2, body of i-1.
        let title_fields = vec!["title".to_owned()];
        let title_hits = idx
            .query(
                "tantivy",
                QueryOpts {
                    namespace: Some("issues"),
                    fields: Some(&title_fields),
                    ..Default::default()
                },
            )
            .unwrap();
        assert_eq!(title_hits.len(), 1);
        assert_eq!(title_hits[0].id, "i-2");

        // Exact metadata filter: status = open.
        let open_filter: Map<String, Value> =
            serde_json::from_value(json!({ "status": "open" })).unwrap();
        let open_hits = idx
            .query(
                "tantivy",
                QueryOpts {
                    namespace: Some("issues"),
                    filter: Some(&open_filter),
                    ..Default::default()
                },
            )
            .unwrap();
        assert_eq!(open_hits.len(), 1);
        assert_eq!(open_hits[0].id, "i-1");

        // Array IN-clause filter on tags.
        let tag_filter: Map<String, Value> =
            serde_json::from_value(json!({ "tags": ["perf", "docs"] }))
                .unwrap();
        let tag_hits = idx
            .query(
                "startup",
                QueryOpts {
                    namespace: Some("issues"),
                    filter: Some(&tag_filter),
                    ..Default::default()
                },
            )
            .unwrap();
        assert_eq!(tag_hits.len(), 1);
        assert_eq!(tag_hits[0].id, "i-2");

        // Clearing one namespace leaves the other intact.
        idx.clear(Some("issues")).unwrap();
        assert!(
            idx.query(
                "startup",
                QueryOpts {
                    namespace: Some("issues"),
                    ..Default::default()
                },
            )
            .unwrap()
            .is_empty()
        );
        let skills = idx
            .query(
                "startup",
                QueryOpts {
                    namespace: Some("skills"),
                    ..Default::default()
                },
            )
            .unwrap();
        assert_eq!(skills.len(), 1);
        assert_eq!(skills[0].id, "s-1");
    }

    #[test]
    fn empty_special_chars_and_unicode_queries_never_error() {
        let idx = SearchIndex::in_memory().unwrap();
        idx.upsert("u1", &json!("Café résumé src/search/bm25.rs"), None)
            .unwrap();

        for raw in [
            "",
            "   \t\n  ",
            "::: () [] \"unclosed",
            "+ - * ^ ~ ! && || NOT AND OR",
            "///\\\\\\",
        ] {
            let hits = idx.query(raw, QueryOpts::default()).unwrap();
            assert!(hits.is_empty(), "expected empty hits for {raw:?}");
        }

        let path_hits = idx
            .query("src/search/bm25.rs:42 (error)", QueryOpts::default())
            .unwrap();
        assert_eq!(path_hits.len(), 1);
        assert_eq!(path_hits[0].id, "u1");

        let unicode_hits = idx.query("café", QueryOpts::default()).unwrap();
        assert_eq!(unicode_hits.len(), 1);
        assert_eq!(unicode_hits[0].id, "u1");
    }

    #[test]
    fn persistent_index_survives_reopen() {
        let dir = tempfile::tempdir().unwrap();
        let index_dir = dir.path().join("plugin-mem").join("proj-1");

        {
            let idx = SearchIndex::open(&index_dir).unwrap();
            idx.upsert(
                "k1",
                &json!({ "title": "Persistent memory", "body": "WAL checkpointing" }),
                None,
            )
            .unwrap();
            idx.upsert(
                "k2",
                &json!({ "title": "Temporary note", "body": "To be deleted" }),
                None,
            )
            .unwrap();
            idx.commit().unwrap();
        }

        // Reopen from disk and verify both documents are searchable.
        {
            let idx = SearchIndex::open(&index_dir).unwrap();
            let hits =
                idx.query("checkpointing", QueryOpts::default()).unwrap();
            assert_eq!(hits.len(), 1);
            assert_eq!(hits[0].id, "k1");

            idx.delete("k2", None).unwrap();
            idx.commit().unwrap();
        }

        // Reopen again and confirm deletion persisted.
        {
            let idx = SearchIndex::open(&index_dir).unwrap();
            assert!(
                idx.query("deleted", QueryOpts::default())
                    .unwrap()
                    .is_empty()
            );
            assert_eq!(
                idx.query("Persistent", QueryOpts::default()).unwrap().len(),
                1
            );
        }
    }

    #[hegel::test(test_cases = 40)]
    fn ram_index_matches_reference_model(tc: hegel::TestCase) {
        const VOCAB: &[&str] = &[
            "alpha", "beta", "gamma", "delta", "epsilon", "zeta", "rust",
            "luau",
        ];
        const IDS: &[&str] = &["d0", "d1", "d2", "d3", "d4", "d5"];
        const NSS: &[&str] = &["", "ns_a", "ns_b"];

        let idx = SearchIndex::in_memory().unwrap();
        let mut model: BTreeMap<(String, String), BTreeSet<String>> =
            BTreeMap::new();

        let steps = tc.draw(gs::integers::<usize>().min_value(1).max_value(20));
        for _ in 0..steps {
            let op = tc.draw(gs::integers::<u8>().min_value(0).max_value(3));
            let ns = NSS[tc.draw(
                gs::integers::<usize>()
                    .min_value(0)
                    .max_value(NSS.len() - 1),
            )];
            match op {
                0 => {
                    // Upsert
                    let id = IDS[tc.draw(
                        gs::integers::<usize>()
                            .min_value(0)
                            .max_value(IDS.len() - 1),
                    )];
                    let n_words = tc.draw(
                        gs::integers::<usize>().min_value(1).max_value(4),
                    );
                    let mut words = Vec::with_capacity(n_words);
                    for _ in 0..n_words {
                        let w = VOCAB[tc.draw(
                            gs::integers::<usize>()
                                .min_value(0)
                                .max_value(VOCAB.len() - 1),
                        )];
                        words.push(w);
                    }
                    let text = words.join(" ");
                    idx.upsert(id, &json!({ "body": text }), Some(ns)).unwrap();
                    model.insert(
                        (ns.to_owned(), id.to_owned()),
                        words.into_iter().map(str::to_owned).collect(),
                    );
                }
                1 => {
                    // Delete
                    let id = IDS[tc.draw(
                        gs::integers::<usize>()
                            .min_value(0)
                            .max_value(IDS.len() - 1),
                    )];
                    idx.delete(id, Some(ns)).unwrap();
                    model.remove(&(ns.to_owned(), id.to_owned()));
                }
                2 => {
                    // Clear namespace
                    idx.clear(Some(ns)).unwrap();
                    model.retain(|(k_ns, _), _| k_ns != ns);
                }
                _ => {
                    // Query
                    let q_word = VOCAB[tc.draw(
                        gs::integers::<usize>()
                            .min_value(0)
                            .max_value(VOCAB.len() - 1),
                    )];
                    let hits = idx
                        .query(
                            q_word,
                            QueryOpts {
                                namespace: Some(ns),
                                limit: Some(50),
                                ..Default::default()
                            },
                        )
                        .unwrap();
                    let got: BTreeSet<String> =
                        hits.into_iter().map(|h| h.id).collect();
                    let expected: BTreeSet<String> = model
                        .iter()
                        .filter(|((k_ns, _), words)| {
                            k_ns == ns && words.contains(q_word)
                        })
                        .map(|((_, id), _)| id.clone())
                        .collect();
                    assert_eq!(got, expected);
                }
            }
        }
    }

    #[test]
    fn drop_commits_buffered_writes_to_disk() {
        let dir = tempfile::tempdir().unwrap();
        {
            let idx = SearchIndex::open(dir.path()).unwrap();
            idx.upsert(
                "mem-1",
                &json!({ "headline": "persisted on drop" }),
                Some("log"),
            )
            .unwrap();
            // Intentionally drop without calling query() or commit().
        }
        let reopened = SearchIndex::open(dir.path()).unwrap();
        let hits = reopened
            .query(
                "persisted",
                QueryOpts {
                    namespace: Some("log"),
                    ..Default::default()
                },
            )
            .unwrap();
        assert_eq!(hits.len(), 1);
        assert_eq!(hits[0].id, "mem-1");
    }

    #[test]
    fn code_tokenizer_splits_camelcase_and_stems_english() {
        let idx = SearchIndex::in_memory().unwrap();
        idx.upsert(
            "d1",
            &json!({ "headline": "RunWorkspace HTTPServer caching" }),
            None,
        )
        .unwrap();
        for q in ["workspace", "server", "http", "cached", "caches"] {
            let hits = idx.query(q, QueryOpts::default()).unwrap();
            assert_eq!(hits.len(), 1, "expected match for query `{q}`");
            assert_eq!(hits[0].id, "d1");
        }
    }

    #[test]
    fn filter_only_query_with_empty_text_returns_matching_docs() {
        let idx = SearchIndex::in_memory().unwrap();
        idx.upsert(
            "m1",
            &json!({ "headline": "one", "files": ["src/a.rs", "src/b.rs"] }),
            Some("log"),
        )
        .unwrap();
        idx.upsert(
            "m2",
            &json!({ "headline": "two", "files": ["src/c.rs"] }),
            Some("log"),
        )
        .unwrap();
        let mut filter = Map::new();
        filter.insert("files".into(), json!("src/b.rs"));
        let hits = idx
            .query(
                "",
                QueryOpts {
                    namespace: Some("log"),
                    filter: Some(&filter),
                    ..Default::default()
                },
            )
            .unwrap();
        assert_eq!(hits.len(), 1);
        assert_eq!(hits[0].id, "m1");
    }
}

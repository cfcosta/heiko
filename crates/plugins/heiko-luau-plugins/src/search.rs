//! Full-text BM25 search for Luau plugins, backed by Tantivy.
//!
//! Modeled after [`crate::store`]: one Tantivy index per plugin and owner
//! (plus [`crate::Scope::App`] for app-wide data), persistent on disk in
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

use serde::Deserialize;
use serde_json::{Map, Value};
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
    },
};

use crate::command_op::SearchOp;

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
        let tokens = heiko_luau::search::split_code_tokens(text)
            .into_iter()
            .enumerate()
            .map(|(position, (start_byte, end_byte))| Token {
                offset_from: start_byte,
                offset_to: end_byte,
                position,
                text: text[start_byte..end_byte].to_owned(),
                position_length: 1,
            })
            .collect();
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

/// Single-threaded writer heap budget (Tantivy minimum is 15 MiB).
const WRITER_HEAP_BYTES: usize = 15 * 1024 * 1024;

/// Separator used inside composite exact-match terms (`doc_key`, `filter_kv`).
const SEP: char = '\0';

#[derive(Debug, PartialEq, serde::Serialize)]
struct SearchHit {
    id: String,
    score: f32,
    #[serde(skip_serializing_if = "Option::is_none")]
    snippet: Option<String>,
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

#[derive(Default)]
struct QueryOpts<'a> {
    pub limit: Option<usize>,
    pub namespace: Option<&'a str>,
    pub fields: Option<&'a [String]>,
    pub filter: Option<&'a Map<String, Value>>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Document {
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
    reader: IndexReader,
    schema: SchemaFields,
    writer: Mutex<WriterState>,
    // Only the most recent derived view is retained, without its writer.
    snapshot: Mutex<Option<(Revision, tantivy::Searcher)>>,
}

impl std::fmt::Debug for SearchIndex {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("SearchIndex").finish_non_exhaustive()
    }
}

fn parse<T: serde::de::DeserializeOwned>(data: Value) -> Result<T, String> {
    serde_json::from_value(data).map_err(|e| e.to_string())
}

pub(crate) enum SearchCall {
    Replace {
        remove: Option<Term>,
        documents: Vec<TantivyDocument>,
    },
    Read(Source, Option<Read>),
}

#[derive(PartialEq, Eq)]
pub(crate) struct Revision {
    namespace: String,
    number: u64,
}

pub(crate) enum Source {
    Index,
    Snapshot {
        revision: Revision,
        documents: Option<Vec<TantivyDocument>>,
    },
}

pub(crate) struct Read {
    query: BooleanQuery,
    snippet_query: Option<Box<dyn Query>>,
    limit: usize,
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
            reader,
            schema: fields,
            snapshot: Mutex::default(),
            writer: Mutex::new(WriterState {
                writer,
                dirty: false,
            }),
        })
    }

    /// Build the complete operation before the batch writes anything.
    /// A replacement removes either its document, its namespace or the
    /// whole index. Deleting and clearing add no documents afterwards.
    pub(crate) fn prepare(
        &self,
        kind: SearchOp,
        args: &Value,
    ) -> Result<SearchCall, String> {
        #[derive(Deserialize)]
        struct Target {
            namespace: Option<String>,
            #[serde(rename = "owner")]
            _owner: Option<serde::de::IgnoredAny>,
            #[serde(flatten)]
            data: Map<String, Value>,
        }
        #[derive(Deserialize)]
        #[serde(deny_unknown_fields)]
        struct Delete {
            id: String,
        }
        #[derive(Deserialize)]
        #[serde(deny_unknown_fields)]
        struct Reindex {
            docs: Vec<Document>,
        }
        #[derive(Deserialize)]
        #[serde(deny_unknown_fields)]
        struct Empty {}
        #[derive(Deserialize)]
        #[serde(deny_unknown_fields)]
        struct Snapshot {
            revision: u64,
            docs: Option<Vec<Document>>,
        }
        #[derive(Deserialize)]
        #[serde(deny_unknown_fields)]
        struct Terms {
            snapshot: Option<Snapshot>,
            query: String,
            limit: Option<std::num::NonZeroUsize>,
            fields: Option<Vec<String>>,
            filter: Option<Map<String, Value>>,
        }

        let Target {
            namespace, data, ..
        } = Target::deserialize(args).map_err(|e| e.to_string())?;
        let namespace = namespace.as_deref();
        let ns = validate_namespace(namespace)?;
        let key = |id: &str| {
            Term::from_field_text(self.schema.doc_key, &composite_key(ns, id))
        };
        let all = || {
            namespace.map(|ns| Term::from_field_text(self.schema.namespace, ns))
        };
        let data = Value::Object(data);
        let (remove, docs) = match kind {
            SearchOp::Upsert => {
                let doc: Document = parse(data)?;
                (Some(key(&doc.id)), vec![doc])
            }
            SearchOp::Delete => {
                let Delete { id } = parse(data)?;
                validate_id(&id)?;
                (Some(key(&id)), vec![])
            }
            SearchOp::Clear => {
                let Empty {} = parse(data)?;
                (all(), vec![])
            }
            SearchOp::Reindex => {
                let Reindex { docs } = parse(data)?;
                (all(), docs)
            }
            SearchOp::Query => {
                let Terms {
                    query,
                    limit,
                    fields,
                    filter,
                    snapshot,
                } = parse(data)?;
                let source = match snapshot {
                    None => Source::Index,
                    Some(Snapshot { revision, docs }) => Source::Snapshot {
                        revision: Revision {
                            namespace: ns.to_owned(),
                            number: revision,
                        },
                        documents: docs
                            .map(|docs| self.documents(ns, &docs))
                            .transpose()?,
                    },
                };
                return self
                    .plan(
                        &query,
                        QueryOpts {
                            limit: limit.map(Into::into),
                            namespace,
                            fields: fields.as_deref(),
                            filter: filter.as_ref(),
                        },
                    )
                    .map(|query| SearchCall::Read(source, query));
            }
        };
        let documents = self.documents(ns, &docs)?;
        Ok(SearchCall::Replace { remove, documents })
    }

    fn documents(
        &self,
        ns: &str,
        docs: &[Document],
    ) -> Result<Vec<TantivyDocument>, String> {
        if docs.len() > MAX_REINDEX_DOCS {
            return Err(format!(
                "search_reindex received {} documents; at most {MAX_REINDEX_DOCS}",
                docs.len()
            ));
        }
        let mut ids = BTreeSet::new();
        docs.iter()
            .map(|doc| {
                validate_id(&doc.id)?;
                if !ids.insert(&doc.id) {
                    return Err(format!(
                        "duplicate search document `{}`",
                        doc.id
                    ));
                }
                build_document(self.schema, ns, &doc.id, &doc.fields)
            })
            .collect()
    }

    pub(crate) fn apply(
        &self,
        call: SearchCall,
    ) -> Result<Option<Value>, String> {
        match call {
            SearchCall::Read(source, query) => {
                let Some(reader) = self.reader_for(source)? else {
                    // A cache miss asks the plugin for this revision's documents.
                    return Ok(Some(Value::Null));
                };
                let hits = self.hits(reader, query)?;
                serde_json::to_value(hits)
                    .map(Some)
                    .map_err(|e| e.to_string())
            }
            SearchCall::Replace { remove, documents } => {
                self.replace(remove, documents)?;
                Ok(None)
            }
        }
    }

    fn reader_for(
        &self,
        source: Source,
    ) -> Result<Option<tantivy::Searcher>, String> {
        let Source::Snapshot {
            revision,
            documents,
        } = source
        else {
            self.commit()?;
            return Ok(Some(self.reader.searcher()));
        };
        let mut cached =
            self.snapshot.lock().expect("search cache not poisoned");
        if let Some((key, reader)) = cached.as_ref()
            && *key == revision
        {
            return Ok(Some(reader.clone()));
        }
        let Some(docs) = documents else {
            return Ok(None);
        };
        // Pin one immutable reader. Another caller can replace the cached
        // reader without changing what this query sees or the durable index.
        let staging = Self::in_memory()?;
        staging.replace(None, docs)?;
        staging.commit()?;
        let reader = staging.reader.searcher();
        *cached = Some((revision, reader.clone()));
        Ok(Some(reader))
    }

    fn replace(
        &self,
        remove: Option<Term>,
        documents: Vec<TantivyDocument>,
    ) -> Result<(), String> {
        let mut guard = self.writer.lock().expect("search writer not poisoned");
        if let Some(term) = remove {
            guard.writer.delete_term(term);
        } else {
            guard
                .writer
                .delete_all_documents()
                .map_err(|e| format!("cannot clear search index: {e}"))?;
        }
        for doc in documents {
            guard
                .writer
                .add_document(doc)
                .map_err(|e| format!("cannot index document: {e}"))?;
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
        // Publish the refreshed reader before another query can observe
        // a clean writer. A failed reload leaves the refresh pending.
        self.reader
            .reload()
            .map_err(|error| format!("cannot reload search reader: {error}"))?;
        guard.dirty = false;
        Ok(())
    }

    fn plan(
        &self,
        text: &str,
        opts: QueryOpts<'_>,
    ) -> Result<Option<Read>, String> {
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

        let tokens = tokenize_query(text);
        let has_filter = opts.filter.is_some_and(|f| !f.is_empty());
        if tokens.is_empty() && !has_filter {
            return Ok(None);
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
                    return Ok(None);
                };
                clauses.push((Occur::Must, clause));
            }
        }

        Ok(Some(Read {
            query: BooleanQuery::new(clauses),
            snippet_query,
            limit,
        }))
    }

    fn hits(
        &self,
        searcher: tantivy::Searcher,
        query: Option<Read>,
    ) -> Result<Vec<SearchHit>, String> {
        let Some(Read {
            query: final_query,
            snippet_query,
            limit,
        }) = query
        else {
            return Ok(Vec::new());
        };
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

fn tokenize_query(text: &str) -> Vec<String> {
    let mut analyzer = code_text_analyzer();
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

/// Per-plugin, per-owner Tantivy search index manager (persistent on disk or
/// RAM-backed for tests), parallel to [`crate::store::Stores`].
pub struct SearchIndexes {
    root: Option<PathBuf>,
    open: Mutex<HashMap<(String, crate::Scope), Arc<SearchIndex>>>,
}

impl std::fmt::Debug for SearchIndexes {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("SearchIndexes")
            .field("root", &self.root)
            .finish_non_exhaustive()
    }
}

impl SearchIndexes {
    /// Persistent search indexes under `root/<plugin>/<scope>/`.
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
    /// the owner (or [`crate::Scope::App`] for app-wide search).
    pub fn of(
        &self,
        plugin: &str,
        scope: impl Into<crate::Scope>,
    ) -> Result<Arc<SearchIndex>, String> {
        let folder = heiko_ui_plugin::luau::Manifest::folder(plugin)?;
        let scope = scope.into();
        let key = (plugin.to_owned(), scope);

        let mut guard = self.open.lock().expect("search indexes not poisoned");
        if let Some(existing) = guard.get(&key) {
            return Ok(Arc::clone(existing));
        }

        // Evict one entry when at capacity (only for disk-backed indexes;
        // in-memory indexes hold ephemeral data that must not vanish).
        if self.root.is_some() && guard.len() >= MAX_OPEN_INDEXES {
            let idle = guard
                .iter()
                .find(|(_, index)| Arc::strong_count(index) == 1)
                .map(|(key, _)| key.clone())
                .ok_or("too many plugin search indexes are in use")?;
            guard.remove(&idle);
        }

        let index = match &self.root {
            Some(root) => {
                let dir = root.join(folder).join(scope.to_string());
                Arc::new(SearchIndex::open(&dir)?)
            }
            None => Arc::new(SearchIndex::in_memory()?),
        };
        guard.insert(key, Arc::clone(&index));
        Ok(index)
    }
}

#[cfg(test)]
mod tests {
    impl SearchIndex {
        fn upsert(
            &self,
            id: &str,
            fields: &Value,
            namespace: Option<&str>,
        ) -> Result<(), String> {
            self.apply(self.prepare(
                SearchOp::Upsert,
                &json!({"namespace":namespace,"id":id,"fields":fields}),
            )?)
            .map(drop)
        }
        fn delete(
            &self,
            id: &str,
            namespace: Option<&str>,
        ) -> Result<(), String> {
            self.apply(self.prepare(
                SearchOp::Delete,
                &json!({"namespace":namespace,"id":id}),
            )?)
            .map(drop)
        }
        fn clear(&self, namespace: Option<&str>) -> Result<(), String> {
            self.apply(
                self.prepare(SearchOp::Clear, &json!({"namespace":namespace}))?,
            )
            .map(drop)
        }
        fn query(
            &self,
            text: &str,
            opts: QueryOpts<'_>,
        ) -> Result<Vec<SearchHit>, String> {
            let query = self.plan(text, opts)?;
            self.commit()?;
            self.hits(self.reader.searcher(), query)
        }
    }

    use std::collections::{BTreeMap, BTreeSet};

    use hegel::generators as gs;
    use serde_json::json;

    use super::*;

    #[test]
    fn replacing_a_cached_revision_does_not_replace_a_readers_snapshot() {
        let index = SearchIndex::in_memory().unwrap();
        let snapshot = |revision, id| {
            let request = json!({"query":"orchard","namespace":"issues","snapshot":{
                "revision":revision,"docs":[{"id":id,"fields":"orchard"}]
            }});
            let SearchCall::Read(source, query) =
                index.prepare(SearchOp::Query, &request).unwrap()
            else {
                unreachable!()
            };
            (index.reader_for(source).unwrap().unwrap(), query)
        };
        let (first, query) = snapshot(1, "old");
        let (second, changed) = snapshot(2, "new");
        assert_eq!(index.hits(second, changed).unwrap()[0].id, "new");
        assert_eq!(index.hits(first, query).unwrap()[0].id, "old");
        assert!(
            index
                .query("orchard", QueryOpts::default())
                .unwrap()
                .is_empty()
        );
    }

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
    fn search_indexes_keep_the_app_person_and_agent_apart_after_reopening() {
        use crate::Scope;
        let home = tempfile::tempdir().unwrap();
        let scopes = [
            Scope::App,
            Scope::Owner(heiko_ui_plugin::OwnerId::Personal),
            Scope::Owner(heiko_ui_plugin::agents::AgentId::allocate().scope()),
        ];
        {
            let indexes = SearchIndexes::at(home.path().to_owned());
            for scope in scopes {
                let index = indexes.of("notes", scope).unwrap();
                index
                    .upsert(
                        &scope.to_string(),
                        &json!({"title":"morning"}),
                        None,
                    )
                    .unwrap();
                index.commit().unwrap();
            }
        }
        let indexes = SearchIndexes::at(home.path().to_owned());
        for scope in scopes {
            let hits = indexes
                .of("notes", scope)
                .unwrap()
                .query("morning", QueryOpts::default())
                .unwrap();
            assert_eq!(hits.len(), 1);
            assert_eq!(hits[0].id, scope.to_string());
        }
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

//! Host-managed GitHub API transport (ADR 0095).
//!
//! Centralizes token injection from `heiko-github`'s secret store, host
//! pinning to `api.github.com`, conditional-request (`ETag` / `304`) caching,
//! primary/secondary rate-limit coordination, background poll serialization,
//! and single-hop auth-stripped redirects for GitHub Actions job logs.

use std::{
    collections::{BTreeMap, VecDeque},
    fmt,
    sync::{Arc, Mutex},
    time::{Duration, SystemTime, UNIX_EPOCH},
};

use reqwest::Method;
use serde_json::{Value, json};
use tokio::sync::Semaphore;
use tokio_util::sync::CancellationToken;

use crate::{
    http::{
        ABORTED,
        DEFAULT_TIMEOUT,
        INLINE_BODY_BYTES,
        MAX_BODY_BYTES,
        MAX_JSON_BYTES,
        MAX_TIMEOUT,
        client,
        error_text,
        scrub_headers,
    },
    secrets::{Scrub, SecretStore},
};

/// Production GitHub REST/GraphQL base URL.
pub const DEFAULT_API_BASE: &str = "https://api.github.com";

/// Pinned GitHub REST API version header.
pub const API_VERSION: &str = "2022-11-28";

/// Default secret name kept by `heiko-github`.
pub const DEFAULT_SECRET_NAME: &str = "github";

/// Default trailing lines returned inline by [`GithubTransport::download_log`].
pub const DEFAULT_TAIL_LINES: usize = 150;

/// Maximum trailing lines allowed inline by [`GithubTransport::download_log`].
pub const MAX_TAIL_LINES: usize = 2_000;

/// Maximum raw log bytes downloaded for one Actions job.
pub const MAX_LOG_BYTES: usize = 8 * 1024 * 1024;

/// Maximum entries retained in the in-memory ETag cache.
pub const MAX_CACHE_ENTRIES: usize = 512;

/// Largest response body eligible for ETag caching.
pub const MAX_CACHED_BODY_BYTES: usize = 256 * 1024;

/// Allowed HTTP methods for GitHub API requests.
const METHODS: [&str; 6] = ["GET", "HEAD", "POST", "PUT", "PATCH", "DELETE"];

/// Headers that must never be copied from a cached entry into a `304` reply,
/// because they reflect live quota or backoff state from the latest response.
const TRANSIENT_HEADERS: [&str; 5] = [
    "x-ratelimit-remaining",
    "x-ratelimit-reset",
    "x-ratelimit-limit",
    "retry-after",
    "x-poll-interval",
];

/// Headers a caller may not override on a GitHub API request.
const RESERVED_REQUEST_HEADERS: [&str; 2] = ["authorization", "host"];

/// Rate-limit metadata extracted from GitHub response headers.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct RateLimit {
    pub remaining: Option<u64>,
    pub reset: Option<i64>,
    pub poll_interval: Option<u64>,
}

impl RateLimit {
    pub fn from_headers(headers: &BTreeMap<String, String>) -> Self {
        let parse_u64 = |name: &str| {
            headers.get(name).and_then(|v| v.trim().parse::<u64>().ok())
        };
        let parse_i64 = |name: &str| {
            headers.get(name).and_then(|v| v.trim().parse::<i64>().ok())
        };
        Self {
            remaining: parse_u64("x-ratelimit-remaining"),
            reset: parse_i64("x-ratelimit-reset"),
            poll_interval: parse_u64("x-poll-interval"),
        }
    }

    pub fn to_json(&self) -> Value {
        json!({
            "remaining": self.remaining,
            "reset": self.reset,
            "poll_interval": self.poll_interval,
        })
    }
}

/// A parsed request to GitHub's API.
#[derive(Debug, Clone, PartialEq)]
pub struct GithubRequest {
    pub method: String,
    pub path: String,
    pub query: BTreeMap<String, String>,
    pub headers: BTreeMap<String, String>,
    pub body: Option<Value>,
    pub cache: bool,
    pub background: bool,
    pub timeout: Duration,
}

impl GithubRequest {
    /// Parses a Luau/JSON table `{ method?, path, query?, headers?, body?,
    /// cache?, background?, timeout? }`.
    pub fn parse(args: &Value) -> Result<Self, GithubError> {
        let table = args.as_object().ok_or_else(|| {
            GithubError::InvalidRequest("request must be an object".into())
        })?;
        let method = match table.get("method") {
            None | Some(Value::Null) => "GET".to_owned(),
            Some(Value::String(text)) => text.to_ascii_uppercase(),
            Some(_) => {
                return Err(GithubError::InvalidRequest(
                    "`method` must be a string".into(),
                ));
            }
        };
        if !METHODS.contains(&method.as_str()) {
            return Err(GithubError::InvalidRequest(format!(
                "unsupported GitHub HTTP method `{method}`"
            )));
        }
        let path =
            table.get("path").and_then(Value::as_str).ok_or_else(|| {
                GithubError::InvalidRequest("`path` must be a string".into())
            })?;
        validate_path(path)?;

        let mut query = BTreeMap::new();
        if let Some(raw_query) = table.get("query")
            && !raw_query.is_null()
        {
            let map = raw_query.as_object().ok_or_else(|| {
                GithubError::InvalidRequest("`query` must be an object".into())
            })?;
            for (k, v) in map {
                if v.is_null() {
                    continue;
                }
                let text = match v {
                    Value::String(s) => s.clone(),
                    Value::Number(n) => n.to_string(),
                    Value::Bool(b) => b.to_string(),
                    _ => {
                        return Err(GithubError::InvalidRequest(format!(
                            "`query.{k}` must be a string, number, or boolean"
                        )));
                    }
                };
                query.insert(k.clone(), text);
            }
        }

        let mut headers = BTreeMap::new();
        if let Some(raw_headers) = table.get("headers")
            && !raw_headers.is_null()
        {
            let map = raw_headers.as_object().ok_or_else(|| {
                GithubError::InvalidRequest(
                    "`headers` must be an object".into(),
                )
            })?;
            for (k, v) in map {
                let lower = k.to_ascii_lowercase();
                if RESERVED_REQUEST_HEADERS.contains(&lower.as_str()) {
                    return Err(GithubError::InvalidRequest(format!(
                        "header `{k}` is managed by the host"
                    )));
                }
                let text = v.as_str().ok_or_else(|| {
                    GithubError::InvalidRequest(format!(
                        "`headers.{k}` must be a string"
                    ))
                })?;
                headers.insert(lower, text.to_owned());
            }
        }

        let body = match table.get("body") {
            None | Some(Value::Null) => None,
            Some(value) => Some(value.clone()),
        };

        let cache = match table.get("cache") {
            None | Some(Value::Null) => method == "GET",
            Some(Value::Bool(flag)) => *flag && method == "GET",
            Some(_) => {
                return Err(GithubError::InvalidRequest(
                    "`cache` must be a boolean".into(),
                ));
            }
        };

        let background = match table.get("background") {
            None | Some(Value::Null) => false,
            Some(Value::Bool(flag)) => *flag,
            Some(_) => {
                return Err(GithubError::InvalidRequest(
                    "`background` must be a boolean".into(),
                ));
            }
        };

        let timeout = match table.get("timeout") {
            None | Some(Value::Null) => DEFAULT_TIMEOUT,
            Some(Value::Number(n)) => {
                let secs = n.as_f64().ok_or_else(|| {
                    GithubError::InvalidRequest(
                        "`timeout` must be a positive number".into(),
                    )
                })?;
                if !secs.is_finite() || secs <= 0.0 {
                    return Err(GithubError::InvalidRequest(
                        "`timeout` must be a positive number".into(),
                    ));
                }
                Duration::from_secs_f64(secs).min(MAX_TIMEOUT)
            }
            Some(_) => {
                return Err(GithubError::InvalidRequest(
                    "`timeout` must be a number".into(),
                ));
            }
        };

        Ok(Self {
            method,
            path: path.to_owned(),
            query,
            headers,
            body,
            cache,
            background,
            timeout,
        })
    }

    /// Canonical path + sorted query string used both for the wire URL and as
    /// the ETag cache key.
    pub fn canonical_path(&self) -> String {
        if self.query.is_empty() {
            return self.path.clone();
        }
        let join = if self.path.contains('?') { '&' } else { '?' };
        let encoded: Vec<String> = self
            .query
            .iter()
            .map(|(k, v)| {
                format!("{}={}", percent_encode(k), percent_encode(v))
            })
            .collect();
        format!("{}{join}{}", self.path, encoded.join("&"))
    }
}

/// Request to fetch and tail a GitHub Actions job log.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LogRequest {
    pub repo: String,
    pub job_id: u64,
    pub tail_lines: usize,
    pub timeout: Duration,
}

impl LogRequest {
    pub fn parse(args: &Value) -> Result<Self, GithubError> {
        let table = args.as_object().ok_or_else(|| {
            GithubError::InvalidRequest("log request must be an object".into())
        })?;
        let repo =
            table.get("repo").and_then(Value::as_str).ok_or_else(|| {
                GithubError::InvalidRequest(
                    "`repo` must be `owner/name`".into(),
                )
            })?;
        validate_repo(repo)?;
        let job_id = table
            .get("job_id")
            .and_then(Value::as_u64)
            .filter(|id| *id > 0)
            .ok_or_else(|| {
                GithubError::InvalidRequest(
                    "`job_id` must be a positive integer".into(),
                )
            })?;
        let tail_lines = match table.get("tail_lines") {
            None | Some(Value::Null) => DEFAULT_TAIL_LINES,
            Some(Value::Number(n)) => {
                let count = n.as_u64().ok_or_else(|| {
                    GithubError::InvalidRequest(
                        "`tail_lines` must be a positive integer".into(),
                    )
                })?;
                if count == 0 {
                    return Err(GithubError::InvalidRequest(
                        "`tail_lines` must be at least 1".into(),
                    ));
                }
                (count as usize).min(MAX_TAIL_LINES)
            }
            Some(_) => {
                return Err(GithubError::InvalidRequest(
                    "`tail_lines` must be a positive integer".into(),
                ));
            }
        };
        let timeout = match table.get("timeout") {
            None | Some(Value::Null) => DEFAULT_TIMEOUT,
            Some(Value::Number(n)) => {
                let secs = n.as_f64().unwrap_or(0.0);
                if !secs.is_finite() || secs <= 0.0 {
                    return Err(GithubError::InvalidRequest(
                        "`timeout` must be a positive number".into(),
                    ));
                }
                Duration::from_secs_f64(secs).min(MAX_TIMEOUT)
            }
            Some(_) => {
                return Err(GithubError::InvalidRequest(
                    "`timeout` must be a number".into(),
                ));
            }
        };
        Ok(Self {
            repo: repo.to_owned(),
            job_id,
            tail_lines,
            timeout,
        })
    }
}

/// Answer returned by [`GithubTransport::request`].
#[derive(Debug, Clone, PartialEq)]
pub struct GithubResponse {
    pub status: u16,
    pub headers: BTreeMap<String, String>,
    pub body: String,
    pub json: Value,
    pub truncated: bool,
    pub cached: bool,
    pub rate_limit: RateLimit,
}

impl GithubResponse {
    pub fn to_json(&self) -> Value {
        json!({
            "status": self.status,
            "headers": self.headers,
            "body": self.body,
            "json": self.json,
            "truncated": self.truncated,
            "cached": self.cached,
            "rate_limit": self.rate_limit.to_json(),
        })
    }
}

/// Answer returned by [`GithubTransport::download_log`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LogResponse {
    pub text: String,
    pub total_lines: usize,
    pub truncated: bool,
    pub full_bytes: Vec<u8>,
}

/// Structured failure from [`GithubTransport`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum GithubError {
    NotSignedIn,
    RateLimited { retry_at: i64, reason: String },
    InvalidRequest(String),
    Http(String),
    Cancelled,
}

impl GithubError {
    pub fn to_json(&self) -> Value {
        match self {
            Self::NotSignedIn => json!({
                "kind": "not_signed_in",
                "message": self.to_string(),
            }),
            Self::RateLimited { retry_at, reason } => json!({
                "kind": "rate_limited",
                "retry_at": retry_at,
                "message": reason,
            }),
            Self::InvalidRequest(msg) => json!({
                "kind": "invalid_request",
                "message": msg,
            }),
            Self::Http(msg) => json!({
                "kind": "http",
                "message": msg,
            }),
            Self::Cancelled => json!({
                "kind": "cancelled",
                "message": ABORTED,
            }),
        }
    }
}

impl fmt::Display for GithubError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::NotSignedIn => f.write_str(
                "GitHub is not signed in: connect GitHub in settings first",
            ),
            Self::RateLimited { retry_at, reason } => {
                write!(
                    f,
                    "GitHub rate limit reached (retry after {retry_at}): {reason}"
                )
            }
            Self::InvalidRequest(msg) => f.write_str(msg),
            Self::Http(msg) => f.write_str(msg),
            Self::Cancelled => f.write_str(ABORTED),
        }
    }
}

impl std::error::Error for GithubError {}

/// One cached `GET` response stored under its `(scope, canonical_path)` key.
#[derive(Debug, Clone, PartialEq)]
pub struct CachedEntry {
    pub etag: String,
    pub status: u16,
    pub headers: BTreeMap<String, String>,
    pub body: String,
    pub json: Value,
    pub truncated: bool,
}

/// Pure, deterministic ETag cache and rate-limit state machine.
///
/// Takes explicit `now_unix` timestamps so property tests can explore
/// arbitrary interleavings of `200`, `304`, `403`, `429`, and `5xx` responses
/// without sleeping or touching wall-clock time.
#[derive(Debug, Clone)]
pub struct GithubState {
    max_entries: usize,
    max_body_bytes: usize,
    entries: BTreeMap<(String, String), CachedEntry>,
    order: VecDeque<(String, String)>,
    blocked_until: Option<i64>,
    block_reason: Option<String>,
    last_rate_limit: RateLimit,
}

impl Default for GithubState {
    fn default() -> Self {
        Self::new(MAX_CACHE_ENTRIES, MAX_CACHED_BODY_BYTES)
    }
}

/// Live response details fed into [`GithubState::observe_response`].
#[derive(Debug, Clone, Copy)]
pub struct ObservedResponse<'a> {
    pub scope: &'a str,
    pub canonical_path: &'a str,
    pub cacheable: bool,
    pub status: u16,
    pub headers: &'a BTreeMap<String, String>,
    pub body: &'a str,
    pub json: &'a Value,
    pub truncated: bool,
}

impl GithubState {
    pub fn new(max_entries: usize, max_body_bytes: usize) -> Self {
        Self {
            max_entries: max_entries.max(1),
            max_body_bytes,
            entries: BTreeMap::new(),
            order: VecDeque::new(),
            blocked_until: None,
            block_reason: None,
            last_rate_limit: RateLimit::default(),
        }
    }

    pub fn cache_len(&self) -> usize {
        self.entries.len()
    }

    pub fn blocked_until(&self) -> Option<i64> {
        self.blocked_until
    }

    pub fn last_rate_limit(&self) -> &RateLimit {
        &self.last_rate_limit
    }

    /// Rejects requests while inside an active rate-limit backoff window.
    pub fn check_limit(&self, now_unix: i64) -> Result<(), GithubError> {
        if let Some(until) = self.blocked_until
            && now_unix < until
        {
            return Err(GithubError::RateLimited {
                retry_at: until,
                reason: self
                    .block_reason
                    .clone()
                    .unwrap_or_else(|| "GitHub rate limit active".into()),
            });
        }
        Ok(())
    }

    /// Looks up a cached entry for `(scope, canonical_path)`.
    pub fn lookup(
        &self,
        scope: &str,
        canonical_path: &str,
    ) -> Option<&CachedEntry> {
        self.entries
            .get(&(scope.to_owned(), canonical_path.to_owned()))
    }

    /// Records a live response's rate-limit headers and (when eligible) caches
    /// its ETag and body.
    ///
    /// - Never caches error statuses (`>= 400`).
    /// - Strips transient `x-ratelimit-*`, `retry-after`, and `x-poll-interval`
    ///   headers before storing so `304` hits never resurrect stale quota data.
    /// - On `429` or rate-limit `403`, advances `blocked_until` to the later
    ///   of the current block and the server's requested retry time.
    pub fn observe_response(
        &mut self,
        now_unix: i64,
        observed: ObservedResponse<'_>,
    ) -> RateLimit {
        let ObservedResponse {
            scope,
            canonical_path,
            cacheable,
            status,
            headers,
            body,
            json,
            truncated,
        } = observed;
        let rate_limit = RateLimit::from_headers(headers);
        if rate_limit.remaining.is_some()
            || rate_limit.reset.is_some()
            || rate_limit.poll_interval.is_some()
        {
            self.last_rate_limit = rate_limit.clone();
        }

        let retry_after = headers
            .get("retry-after")
            .and_then(|v| v.trim().parse::<i64>().ok())
            .filter(|secs| *secs > 0);

        let is_rate_limited = status == 429
            || (status == 403
                && (rate_limit.remaining == Some(0) || retry_after.is_some()));

        if is_rate_limited {
            let retry_at = retry_after
                .map(|secs| now_unix.saturating_add(secs))
                .or_else(|| rate_limit.reset.filter(|reset| *reset > now_unix))
                .unwrap_or_else(|| now_unix.saturating_add(60));
            let next_until = self
                .blocked_until
                .map_or(retry_at, |prev| prev.max(retry_at));
            self.blocked_until = Some(next_until);
            self.block_reason = Some(if retry_after.is_some() {
                "secondary rate limit (Retry-After)".into()
            } else {
                "primary rate limit exhausted".into()
            });
            return rate_limit;
        }

        if status != 304
            && self.blocked_until.is_some_and(|until| now_unix >= until)
        {
            self.blocked_until = None;
            self.block_reason = None;
        }

        if !cacheable
            || !(200..300).contains(&status)
            || body.len() > self.max_body_bytes
        {
            return rate_limit;
        }

        let Some(etag) = headers
            .get("etag")
            .map(|v| v.trim())
            .filter(|v| !v.is_empty())
        else {
            return rate_limit;
        };

        let stored_headers: BTreeMap<String, String> = headers
            .iter()
            .filter(|(k, _)| !TRANSIENT_HEADERS.contains(&k.as_str()))
            .map(|(k, v)| (k.clone(), v.clone()))
            .collect();

        let key = (scope.to_owned(), canonical_path.to_owned());
        if !self.entries.contains_key(&key) {
            while self.entries.len() >= self.max_entries {
                if let Some(oldest) = self.order.pop_front() {
                    self.entries.remove(&oldest);
                } else {
                    break;
                }
            }
            self.order.push_back(key.clone());
        }
        self.entries.insert(
            key,
            CachedEntry {
                etag: etag.to_owned(),
                status,
                headers: stored_headers,
                body: body.to_owned(),
                json: json.clone(),
                truncated,
            },
        );
        rate_limit
    }

    /// Merges a `304 Not Modified` response's live headers with the cached
    /// entry's body and non-transient headers.
    pub fn materialize_304(
        &self,
        scope: &str,
        canonical_path: &str,
        live_headers: &BTreeMap<String, String>,
        rate_limit: RateLimit,
    ) -> Option<GithubResponse> {
        let entry = self.lookup(scope, canonical_path)?;
        let mut merged_headers = entry.headers.clone();
        for (k, v) in live_headers {
            merged_headers.insert(k.clone(), v.clone());
        }
        Some(GithubResponse {
            status: entry.status,
            headers: merged_headers,
            body: entry.body.clone(),
            json: entry.json.clone(),
            truncated: entry.truncated,
            cached: true,
            rate_limit,
        })
    }
}

/// Host-managed GitHub transport shared across plugins and agent runs.
#[derive(Clone)]
pub struct GithubTransport {
    base_url: String,
    secret_name: String,
    secrets: Option<SecretStore>,
    state: Arc<Mutex<GithubState>>,
    poll_gate: Arc<Semaphore>,
    client: reqwest::Client,
}

impl fmt::Debug for GithubTransport {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("GithubTransport")
            .field("base_url", &self.base_url)
            .field("secret_name", &self.secret_name)
            .field("has_secrets", &self.secrets.is_some())
            .finish()
    }
}

impl GithubTransport {
    /// Production transport targeting `https://api.github.com`.
    pub fn new(secrets: Option<SecretStore>) -> Self {
        Self::with_base(DEFAULT_API_BASE, secrets)
    }

    /// Transport targeting `base_url` (used by tests with a local fake GitHub).
    pub fn with_base(
        base_url: impl Into<String>,
        secrets: Option<SecretStore>,
    ) -> Self {
        let base_url = base_url.into().trim_end_matches('/').to_owned();
        Self {
            base_url,
            secret_name: DEFAULT_SECRET_NAME.to_owned(),
            secrets,
            state: Arc::new(Mutex::new(GithubState::default())),
            poll_gate: Arc::new(Semaphore::new(1)),
            client: client(),
        }
    }

    pub fn base_url(&self) -> &str {
        &self.base_url
    }

    pub fn state(&self) -> &Arc<Mutex<GithubState>> {
        &self.state
    }

    async fn read_token(&self) -> Result<String, GithubError> {
        let Some(store) = &self.secrets else {
            return Err(GithubError::NotSignedIn);
        };
        let secrets = store.read().await.map_err(|error| {
            GithubError::Http(format!("cannot read GitHub secret: {error}"))
        })?;
        secrets
            .get(&self.secret_name)
            .filter(|v| !v.is_empty())
            .cloned()
            .ok_or(GithubError::NotSignedIn)
    }

    /// Sends one GitHub REST or GraphQL request under `scope`.
    pub async fn request(
        &self,
        scope: &str,
        request: &GithubRequest,
        cancel: &CancellationToken,
    ) -> Result<GithubResponse, GithubError> {
        let _poll_permit = if request.background {
            Some(tokio::select! {
                biased;
                () = cancel.cancelled() => return Err(GithubError::Cancelled),
                permit = self.poll_gate.acquire() => permit.map_err(|_| GithubError::Cancelled)?,
            })
        } else {
            None
        };

        let now = now_unix();
        let canonical = request.canonical_path();
        let cached_etag = {
            let state = self.state.lock().expect("github state lock");
            state.check_limit(now)?;
            if request.cache {
                state.lookup(scope, &canonical).map(|e| e.etag.clone())
            } else {
                None
            }
        };

        let token = self.read_token().await?;
        let scrub = scrub_for_token(&self.secret_name, &token);

        let url = format!("{}{canonical}", self.base_url);
        let method = Method::from_bytes(request.method.as_bytes())
            .map_err(|e| GithubError::InvalidRequest(e.to_string()))?;

        let mut builder = self
            .client
            .request(method, &url)
            .timeout(request.timeout)
            .header("accept", "application/vnd.github+json")
            .header("x-github-api-version", API_VERSION)
            .header("authorization", format!("Bearer {token}"));

        if let Some(etag) = &cached_etag {
            builder = builder.header("if-none-match", etag);
        }
        for (k, v) in &request.headers {
            builder = builder.header(k.as_str(), v.as_str());
        }
        if let Some(body) = &request.body {
            let encoded = serde_json::to_string(body)
                .map_err(|e| GithubError::InvalidRequest(e.to_string()))?;
            if !request.headers.contains_key("content-type") {
                builder = builder.header("content-type", "application/json");
            }
            builder = builder.body(encoded);
        }

        let response = tokio::select! {
            biased;
            () = cancel.cancelled() => return Err(GithubError::Cancelled),
            sent = builder.send() => sent.map_err(|e| GithubError::Http(scrub.text(&error_text(e))))?,
        };

        let status = response.status().as_u16();
        let headers = collect_headers(response.headers(), &scrub);

        if status == 304 {
            let mut state = self.state.lock().expect("github state lock");
            let rate_limit = state.observe_response(
                now_unix(),
                ObservedResponse {
                    scope,
                    canonical_path: &canonical,
                    cacheable: false,
                    status,
                    headers: &headers,
                    body: "",
                    json: &Value::Null,
                    truncated: false,
                },
            );
            if let Some(hit) = state.materialize_304(
                scope,
                &canonical,
                &headers,
                rate_limit.clone(),
            ) {
                return Ok(hit);
            }
            return Ok(GithubResponse {
                status,
                headers,
                body: String::new(),
                json: Value::Null,
                truncated: false,
                cached: true,
                rate_limit,
            });
        }

        let (bytes, cut) =
            read_bounded(response, MAX_BODY_BYTES, &scrub, cancel).await?;
        let raw_body = scrub.text(&String::from_utf8_lossy(&bytes));
        let parsed_json = if bytes.len() <= MAX_JSON_BYTES && !cut {
            serde_json::from_str::<Value>(&raw_body).unwrap_or(Value::Null)
        } else {
            Value::Null
        };
        let (body, truncated) = if raw_body.len() > INLINE_BODY_BYTES {
            (truncate_utf8(&raw_body, INLINE_BODY_BYTES).to_owned(), true)
        } else {
            (raw_body, cut)
        };

        let rate_limit = {
            let mut state = self.state.lock().expect("github state lock");
            let rl = state.observe_response(
                now_unix(),
                ObservedResponse {
                    scope,
                    canonical_path: &canonical,
                    cacheable: request.cache,
                    status,
                    headers: &headers,
                    body: &body,
                    json: &parsed_json,
                    truncated,
                },
            );
            state.check_limit(now_unix())?;
            rl
        };

        Ok(GithubResponse {
            status,
            headers,
            body,
            json: parsed_json,
            truncated,
            cached: false,
            rate_limit,
        })
    }

    /// Downloads a GitHub Actions job log, following at most one redirect
    /// **without** forwarding the `Authorization` header, then tails it to
    /// `request.tail_lines`.
    pub async fn download_log(
        &self,
        request: &LogRequest,
        cancel: &CancellationToken,
    ) -> Result<LogResponse, GithubError> {
        let now = now_unix();
        {
            let state = self.state.lock().expect("github state lock");
            state.check_limit(now)?;
        }

        let token = self.read_token().await?;
        let scrub = scrub_for_token(&self.secret_name, &token);

        let url = format!(
            "{}/repos/{}/actions/jobs/{}/logs",
            self.base_url, request.repo, request.job_id
        );
        let first = tokio::select! {
            biased;
            () = cancel.cancelled() => return Err(GithubError::Cancelled),
            sent = self.client
                .get(&url)
                .timeout(request.timeout)
                .header("accept", "application/vnd.github+json")
                .header("x-github-api-version", API_VERSION)
                .header("authorization", format!("Bearer {token}"))
                .send() => sent.map_err(|e| GithubError::Http(scrub.text(&error_text(e))))?,
        };

        let status = first.status().as_u16();
        let headers = collect_headers(first.headers(), &scrub);

        let final_response = if matches!(status, 301 | 302 | 303 | 307 | 308) {
            let location = first
                .headers()
                .get(reqwest::header::LOCATION)
                .and_then(|v| v.to_str().ok())
                .ok_or_else(|| {
                    GithubError::Http(
                        "GitHub log redirect missing Location header".into(),
                    )
                })?;
            validate_log_redirect(location, &self.base_url)?;
            // Never forward `Authorization` to the signed blob storage host.
            tokio::select! {
                biased;
                () = cancel.cancelled() => return Err(GithubError::Cancelled),
                sent = self.client
                    .get(location)
                    .timeout(request.timeout)
                    .send() => sent.map_err(|e| GithubError::Http(scrub.text(&error_text(e))))?,
            }
        } else {
            if !(200..300).contains(&status) {
                let mut state = self.state.lock().expect("github state lock");
                state.observe_response(
                    now_unix(),
                    ObservedResponse {
                        scope: "_log",
                        canonical_path: &url,
                        cacheable: false,
                        status,
                        headers: &headers,
                        body: "",
                        json: &Value::Null,
                        truncated: false,
                    },
                );
                state.check_limit(now_unix())?;
                return Err(GithubError::Http(format!(
                    "GitHub answered {status} for job {} logs",
                    request.job_id
                )));
            }
            first
        };

        let final_status = final_response.status().as_u16();
        if !(200..300).contains(&final_status) {
            return Err(GithubError::Http(format!(
                "GitHub log download answered {final_status} for job {}",
                request.job_id
            )));
        }

        let (bytes, cut) =
            read_bounded(final_response, MAX_LOG_BYTES, &scrub, cancel).await?;
        let scrubbed = scrub.text(&String::from_utf8_lossy(&bytes));
        let (text, total_lines, tail_cut) =
            tail_lines_of(&scrubbed, request.tail_lines);
        Ok(LogResponse {
            text,
            total_lines,
            truncated: cut || tail_cut,
            full_bytes: scrubbed.into_bytes(),
        })
    }
}

/// Returns `(tail_text, total_lines, was_truncated)` for the last `max_lines`
/// lines of `text`.
pub fn tail_lines_of(text: &str, max_lines: usize) -> (String, usize, bool) {
    if text.is_empty() {
        return (String::new(), 0, false);
    }
    let lines: Vec<&str> = text.lines().collect();
    let total = lines.len();
    if total <= max_lines {
        return (lines.join("\n"), total, false);
    }
    let start = total - max_lines;
    (lines[start..].join("\n"), total, true)
}

fn validate_path(path: &str) -> Result<(), GithubError> {
    if !path.starts_with('/') {
        return Err(GithubError::InvalidRequest(
            "`path` must start with `/`".into(),
        ));
    }
    if path.starts_with("//")
        || path.contains("://")
        || path.chars().any(char::is_whitespace)
        || path.split(['/', '?']).any(|seg| seg == "..")
    {
        return Err(GithubError::InvalidRequest(
            "`path` must be a relative GitHub API path".into(),
        ));
    }
    Ok(())
}

fn validate_repo(repo: &str) -> Result<(), GithubError> {
    let Some((owner, name)) = repo.split_once('/') else {
        return Err(GithubError::InvalidRequest(
            "`repo` must have the form `owner/name`".into(),
        ));
    };
    let valid_part = |s: &str| {
        !s.is_empty()
            && s != "."
            && s != ".."
            && s.bytes().all(|b| {
                b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.')
            })
    };
    if !valid_part(owner) || !valid_part(name) || name.contains('/') {
        return Err(GithubError::InvalidRequest(format!(
            "invalid GitHub repository `{repo}`"
        )));
    }
    Ok(())
}

fn validate_log_redirect(
    location: &str,
    base_url: &str,
) -> Result<(), GithubError> {
    let parsed = reqwest::Url::parse(location).map_err(|_| {
        GithubError::Http("invalid GitHub log redirect URL".into())
    })?;
    let is_local_test = base_url.starts_with("http://127.0.0.1")
        || base_url.starts_with("http://localhost");
    match parsed.scheme() {
        "https" => Ok(()),
        "http"
            if is_local_test
                && matches!(
                    parsed.host_str(),
                    Some("127.0.0.1" | "localhost")
                ) =>
        {
            Ok(())
        }
        _ => Err(GithubError::Http(
            "refused non-HTTPS GitHub log redirect".into(),
        )),
    }
}

async fn read_bounded(
    mut response: reqwest::Response,
    limit: usize,
    scrub: &Scrub,
    cancel: &CancellationToken,
) -> Result<(Vec<u8>, bool), GithubError> {
    let mut out = Vec::new();
    let mut cut = false;
    loop {
        let next = tokio::select! {
            biased;
            () = cancel.cancelled() => return Err(GithubError::Cancelled),
            chunk = response.chunk() => chunk.map_err(|e| GithubError::Http(scrub.text(&error_text(e))))?,
        };
        let Some(chunk) = next else {
            break;
        };
        let remaining = limit.saturating_sub(out.len());
        if chunk.len() > remaining {
            out.extend_from_slice(&chunk[..remaining]);
            cut = true;
            break;
        }
        out.extend_from_slice(&chunk);
    }
    Ok((out, cut))
}

fn truncate_utf8(s: &str, max_bytes: usize) -> &str {
    if s.len() <= max_bytes {
        return s;
    }
    let mut idx = max_bytes;
    while idx > 0 && !s.is_char_boundary(idx) {
        idx -= 1;
    }
    &s[..idx]
}

fn percent_encode(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    for byte in input.bytes() {
        if byte.is_ascii_alphanumeric()
            || matches!(byte, b'-' | b'_' | b'.' | b'~')
        {
            out.push(byte as char);
        } else {
            out.push_str(&format!("%{byte:02X}"));
        }
    }
    out
}

fn scrub_for_token(secret_name: &str, token: &str) -> Scrub {
    let mut map = BTreeMap::new();
    map.insert(secret_name.to_owned(), token.to_owned());
    Scrub::new(&map)
}

fn collect_headers(
    headers: &reqwest::header::HeaderMap,
    scrub: &Scrub,
) -> BTreeMap<String, String> {
    let mut raw = BTreeMap::new();
    for (name, value) in headers {
        if let Ok(text) = value.to_str() {
            raw.insert(name.as_str().to_ascii_lowercase(), text.to_owned());
        }
    }
    scrub_headers(scrub, &raw)
}

fn now_unix() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn headers(pairs: &[(&str, &str)]) -> BTreeMap<String, String> {
        pairs
            .iter()
            .map(|(k, v)| ((*k).to_owned(), (*v).to_owned()))
            .collect()
    }

    #[test]
    fn etag_cache_serves_304_with_fresh_rate_limit_headers() {
        let mut state = GithubState::default();
        let initial_headers = headers(&[
            ("etag", "\"v1\""),
            ("content-type", "application/json"),
            ("x-ratelimit-remaining", "4999"),
            ("x-ratelimit-reset", "1800000000"),
        ]);
        state.observe_response(
            1_700_000_000,
            ObservedResponse {
                scope: "plugin-a",
                canonical_path: "/repos/acme/api/issues",
                cacheable: true,
                status: 200,
                headers: &initial_headers,
                body: r#"[{"number":1}]"#,
                json: &json!([{"number": 1}]),
                truncated: false,
            },
        );

        let cached = state
            .lookup("plugin-a", "/repos/acme/api/issues")
            .expect("cached entry");
        assert_eq!(cached.etag, "\"v1\"");
        assert!(
            !cached.headers.contains_key("x-ratelimit-remaining"),
            "transient rate-limit headers must not be stored in cache"
        );

        let live_304_headers = headers(&[
            ("etag", "\"v1\""),
            ("x-ratelimit-remaining", "4500"),
            ("x-ratelimit-reset", "1800000000"),
        ]);
        let rl = state.observe_response(
            1_700_000_010,
            ObservedResponse {
                scope: "plugin-a",
                canonical_path: "/repos/acme/api/issues",
                cacheable: false,
                status: 304,
                headers: &live_304_headers,
                body: "",
                json: &Value::Null,
                truncated: false,
            },
        );
        let reply = state
            .materialize_304(
                "plugin-a",
                "/repos/acme/api/issues",
                &live_304_headers,
                rl,
            )
            .expect("304 materialized");
        assert_eq!(reply.status, 200);
        assert!(reply.cached);
        assert_eq!(reply.json, json!([{"number": 1}]));
        assert_eq!(reply.rate_limit.remaining, Some(4500));
        assert_eq!(
            reply
                .headers
                .get("x-ratelimit-remaining")
                .map(String::as_str),
            Some("4500")
        );
    }

    #[test]
    fn errors_are_never_cached_and_rate_limits_block_until_retry_at() {
        let mut state = GithubState::default();
        let h_429 = headers(&[("etag", "\"err\""), ("retry-after", "30")]);
        state.observe_response(
            1_000,
            ObservedResponse {
                scope: "p",
                canonical_path: "/repos/a/b",
                cacheable: true,
                status: 429,
                headers: &h_429,
                body: "slow down",
                json: &Value::Null,
                truncated: false,
            },
        );
        assert!(state.lookup("p", "/repos/a/b").is_none());
        assert_eq!(
            state.check_limit(1_010),
            Err(GithubError::RateLimited {
                retry_at: 1_030,
                reason: "secondary rate limit (Retry-After)".into(),
            })
        );
        assert!(state.check_limit(1_030).is_ok());
    }

    #[test]
    fn primary_403_with_zero_remaining_blocks_until_reset() {
        let mut state = GithubState::default();
        let h_403 = headers(&[
            ("x-ratelimit-remaining", "0"),
            ("x-ratelimit-reset", "2500"),
        ]);
        state.observe_response(
            2_000,
            ObservedResponse {
                scope: "p",
                canonical_path: "/user",
                cacheable: true,
                status: 403,
                headers: &h_403,
                body: "API rate limit exceeded",
                json: &Value::Null,
                truncated: false,
            },
        );
        assert_eq!(state.blocked_until(), Some(2_500));
        assert!(state.check_limit(2_499).is_err());
        assert!(state.check_limit(2_500).is_ok());
    }

    #[test]
    fn permission_403_with_remaining_quota_does_not_block() {
        let mut state = GithubState::default();
        let h_403 = headers(&[("x-ratelimit-remaining", "4990")]);
        state.observe_response(
            2_000,
            ObservedResponse {
                scope: "p",
                canonical_path: "/repos/private/repo",
                cacheable: true,
                status: 403,
                headers: &h_403,
                body: "Resource not accessible by integration",
                json: &Value::Null,
                truncated: false,
            },
        );
        assert_eq!(state.blocked_until(), None);
        assert!(state.check_limit(2_000).is_ok());
    }

    #[test]
    fn cache_evicts_oldest_when_full() {
        let mut state = GithubState::new(2, 1024);
        let h = headers(&[("etag", "\"e\"")]);
        for i in 0..3 {
            let path = format!("/r/{i}");
            state.observe_response(
                100 + i,
                ObservedResponse {
                    scope: "p",
                    canonical_path: &path,
                    cacheable: true,
                    status: 200,
                    headers: &h,
                    body: "{}",
                    json: &json!({}),
                    truncated: false,
                },
            );
        }
        assert_eq!(state.cache_len(), 2);
        assert!(state.lookup("p", "/r/0").is_none());
        assert!(state.lookup("p", "/r/1").is_some());
        assert!(state.lookup("p", "/r/2").is_some());
    }

    #[test]
    fn request_parse_rejects_reserved_headers_and_bad_paths() {
        assert!(
            GithubRequest::parse(&json!({
                "path": "https://evil.example/repos"
            }))
            .is_err()
        );
        assert!(
            GithubRequest::parse(&json!({
                "path": "//evil.example/repos"
            }))
            .is_err()
        );
        assert!(
            GithubRequest::parse(&json!({
                "path": "/repos/a/../b"
            }))
            .is_err()
        );
        assert!(
            GithubRequest::parse(&json!({
                "path": "/user",
                "headers": { "Authorization": "Bearer spoof" }
            }))
            .is_err()
        );
    }

    #[test]
    fn tail_lines_counts_and_truncates_cleanly() {
        let (text, total, trunc) = tail_lines_of("a\nb\nc\nd\n", 2);
        assert_eq!(text, "c\nd");
        assert_eq!(total, 4);
        assert!(trunc);

        let (text, total, trunc) = tail_lines_of("a\nb", 5);
        assert_eq!(text, "a\nb");
        assert_eq!(total, 2);
        assert!(!trunc);
    }

    #[hegel::test]
    fn github_state_invariants(tc: hegel::TestCase) {
        let cap: usize =
            tc.draw(hegel::generators::integers().min_value(1).max_value(8));
        let mut state = GithubState::new(cap, 64);
        let mut now: i64 = 10_000;
        let steps: usize =
            tc.draw(hegel::generators::integers().min_value(1).max_value(40));

        for _ in 0..steps {
            let dt: i64 = tc.draw(
                hegel::generators::integers().min_value(0).max_value(120),
            );
            now += dt;
            let scope_idx: u8 = tc
                .draw(hegel::generators::integers().min_value(0).max_value(2));
            let path_idx: u8 = tc
                .draw(hegel::generators::integers().min_value(0).max_value(5));
            let scope = format!("s{scope_idx}");
            let path = format!("/p/{path_idx}");
            let status: u16 = tc.draw(hegel::generators::sampled_from(vec![
                200, 201, 304, 403, 404, 429, 500,
            ]));
            let cacheable: bool = tc.draw(hegel::generators::booleans());
            let has_etag: bool = tc.draw(hegel::generators::booleans());
            let remaining_zero: bool = tc.draw(hegel::generators::booleans());
            let has_retry_after: bool = tc.draw(hegel::generators::booleans());
            let big_body: bool = tc.draw(hegel::generators::booleans());

            let mut h = BTreeMap::new();
            if has_etag {
                h.insert("etag".into(), format!("\"e-{now}\""));
            }
            if remaining_zero {
                h.insert("x-ratelimit-remaining".into(), "0".into());
                h.insert("x-ratelimit-reset".into(), (now + 45).to_string());
            } else {
                h.insert("x-ratelimit-remaining".into(), "4000".into());
            }
            if has_retry_after {
                h.insert("retry-after".into(), "20".into());
            }

            let body = if big_body {
                "x".repeat(128)
            } else {
                r#"{"ok":true}"#.to_owned()
            };
            let prev_blocked = state.blocked_until();

            state.observe_response(
                now,
                ObservedResponse {
                    scope: &scope,
                    canonical_path: &path,
                    cacheable,
                    status,
                    headers: &h,
                    body: &body,
                    json: &json!({"ok": true}),
                    truncated: false,
                },
            );

            // Invariant 1: cache size never exceeds cap.
            assert!(state.cache_len() <= cap);

            // Invariant 2: no cached entry ever stores error status or transient headers.
            if let Some(entry) = state.lookup(&scope, &path) {
                assert!((200..300).contains(&entry.status));
                assert!(entry.body.len() <= 64);
                for transient in TRANSIENT_HEADERS {
                    assert!(!entry.headers.contains_key(transient));
                }
            }

            // Invariant 3: 429 or rate-limited 403 must block at `now` and never shorten an active block.
            let should_block = status == 429
                || (status == 403 && (remaining_zero || has_retry_after));
            if should_block {
                assert!(state.check_limit(now).is_err());
                if let Some(prev) = prev_blocked {
                    assert!(state.blocked_until().unwrap() >= prev);
                }
            }
        }
    }
}

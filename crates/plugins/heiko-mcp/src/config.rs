//! Server configuration (`docs/reference/mcp.md`, "Configuration"):
//! the `mcpServers` format, its validation, the merge of the three
//! places servers come from, `${VAR}` and `~/` expansion, and the
//! approval of a repository's servers, given per project.
//!
//! Nothing here touches the network or the file system but
//! [`Sources::load`], which reads the two documented files.

use std::{
    collections::{BTreeMap, BTreeSet},
    fmt,
    net::{IpAddr, Ipv4Addr},
    num::NonZeroU16,
    ops::Deref,
    path::Path,
    sync::Arc,
    time::Duration,
};

#[cfg(feature = "host")]
use futures_util::future::BoxFuture;
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value, json};
use sha2::{Digest, Sha256};
#[cfg(feature = "host")]
use tokio::io::{AsyncRead, AsyncWrite};

/// Seconds a call may take when an entry does not say.
pub const DEFAULT_TIMEOUT_SECS: f64 = 60.0;

/// The refusal of `type: "sse"`.
pub const SSE_REFUSED: &str =
    "SSE servers are not supported; use the server's streamable HTTP endpoint";

/// The user's file, under the user's configuration directory
/// (`~/.config/heiko`).
pub const USER_FILE: &str = "mcp.json";

/// A repository's file, under the repository's directory.
pub const REPO_FILE: &str = ".heiko/mcp.json";

/// Who sees a server's or a tool's tools.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum Exposure {
    /// Declared to the model from a run's start, and callable from
    /// Codemode.
    #[default]
    Direct,
    /// Callable from Codemode only.
    Codemode,
    /// Neither.
    Hidden,
}

impl Exposure {
    /// Every exposure, in the order the format lists them.
    pub const ALL: [Self; 3] = [Self::Direct, Self::Codemode, Self::Hidden];

    /// The exposure a config value names.
    pub fn parse(text: &str) -> Option<Self> {
        match text {
            "direct" => Some(Self::Direct),
            "codemode" => Some(Self::Codemode),
            "hidden" => Some(Self::Hidden),
            _ => None,
        }
    }

    /// The name the format uses.
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Direct => "direct",
            Self::Codemode => "codemode",
            Self::Hidden => "hidden",
        }
    }
}

impl fmt::Display for Exposure {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

/// A stdio server: a process heiko starts.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct StdioConfig {
    /// One executable, not a shell line. `~/` is expanded.
    pub command: String,
    /// `~/` is expanded in each.
    pub args: Vec<String>,
    /// Values expand `${VAR}`.
    pub env: Vec<(String, String)>,
    /// Relative to the repository. `~/` is expanded.
    pub cwd: Option<String>,
}

/// A non-empty string, validated at construction.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct NonEmptyString(String);

impl NonEmptyString {
    /// Returns `None` if `value` is empty.
    pub fn new(value: impl Into<String>) -> Option<Self> {
        let value = value.into();
        (!value.is_empty()).then_some(Self(value))
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl Deref for NonEmptyString {
    type Target = str;

    fn deref(&self) -> &str {
        &self.0
    }
}

/// An `http://` or `https://` URL, validated at construction.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct HttpUrl(String);

impl HttpUrl {
    /// Parses `text` as an `http` or `https` URL, preserving the written text.
    pub fn parse(text: &str) -> Result<Self, String> {
        match url::Url::parse(text) {
            Ok(parsed) if matches!(parsed.scheme(), "http" | "https") => {
                Ok(Self(text.to_owned()))
            }
            _ => Err("must be an http or https URL".into()),
        }
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl fmt::Display for HttpUrl {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

fn has_authorization_header(headers: &[(String, String)]) -> bool {
    headers
        .iter()
        .any(|(name, _)| name.eq_ignore_ascii_case("authorization"))
}

/// Request headers validated to contain no `Authorization` header.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct NonAuthHeaders(Vec<(String, String)>);

impl NonAuthHeaders {
    pub fn new(headers: Vec<(String, String)>) -> Result<Self, String> {
        if has_authorization_header(&headers) {
            return Err("`oauth` is for a server without an `Authorization` \
                 header: give one or the other"
                .into());
        }
        Ok(Self(headers))
    }

    pub fn as_slice(&self) -> &[(String, String)] {
        &self.0
    }
}

/// Request headers validated to contain a static `Authorization` header.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AuthHeaders(Vec<(String, String)>);

impl AuthHeaders {
    pub fn as_slice(&self) -> &[(String, String)] {
        &self.0
    }
}

/// How an HTTP server authenticates.
///
/// An `oauth` block and a static `Authorization` header are mutually
/// exclusive by construction: [`Self::OAuth`] holds only [`NonAuthHeaders`],
/// while [`Self::StaticHeaders`] holds [`AuthHeaders`] and cannot carry an
/// [`OAuthConfig`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum HttpAuth {
    /// No static `Authorization` header; OAuth applies (with default dynamic
    /// registration when `config` is `None`).
    OAuth {
        /// Non-`Authorization` headers; values expand `${VAR}`.
        headers: NonAuthHeaders,
        config: Option<OAuthConfig>,
    },
    /// Static headers containing an `Authorization` header; OAuth does not
    /// apply. Values expand `${VAR}`.
    StaticHeaders(AuthHeaders),
}

impl Default for HttpAuth {
    fn default() -> Self {
        Self::OAuth {
            headers: NonAuthHeaders::default(),
            config: None,
        }
    }
}

/// A streamable HTTP server.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct HttpConfig {
    /// http or https.
    pub url: String,
    /// Authentication mode and request headers.
    pub auth: HttpAuth,
}

impl HttpConfig {
    /// An HTTP server with no static headers and default OAuth.
    pub fn new(url: impl Into<String>) -> Self {
        Self {
            url: url.into(),
            auth: HttpAuth::default(),
        }
    }

    /// An HTTP server with an explicit `oauth` block and no static headers.
    pub fn with_oauth(url: impl Into<String>, oauth: OAuthConfig) -> Self {
        Self {
            url: url.into(),
            auth: HttpAuth::OAuth {
                headers: NonAuthHeaders::default(),
                config: Some(oauth),
            },
        }
    }

    /// An HTTP server with static headers and no explicit `oauth` block.
    /// If `headers` contains `Authorization`, OAuth is disabled; otherwise
    /// OAuth remains enabled with default settings.
    pub fn with_headers(
        url: impl Into<String>,
        headers: Vec<(String, String)>,
    ) -> Self {
        let auth = if has_authorization_header(&headers) {
            HttpAuth::StaticHeaders(AuthHeaders(headers))
        } else {
            HttpAuth::OAuth {
                headers: NonAuthHeaders(headers),
                config: None,
            }
        };
        Self {
            url: url.into(),
            auth,
        }
    }

    /// Validates `headers` and `oauth` together at the config boundary.
    pub fn from_parts(
        url: String,
        headers: Vec<(String, String)>,
        oauth: Option<OAuthConfig>,
    ) -> Result<Self, String> {
        let auth = if has_authorization_header(&headers) {
            if oauth.is_some() {
                return Err(
                    "`oauth` is for a server without an `Authorization` \
                     header: give one or the other"
                        .into(),
                );
            }
            HttpAuth::StaticHeaders(AuthHeaders(headers))
        } else {
            HttpAuth::OAuth {
                headers: NonAuthHeaders(headers),
                config: oauth,
            }
        };
        Ok(Self { url, auth })
    }

    /// All configured request headers, whether OAuth or static auth is used.
    pub fn headers(&self) -> &[(String, String)] {
        match &self.auth {
            HttpAuth::OAuth { headers, .. } => headers.as_slice(),
            HttpAuth::StaticHeaders(headers) => headers.as_slice(),
        }
    }

    /// Whether OAuth applies: the entry sends no `Authorization` header
    /// of its own.
    pub fn uses_oauth(&self) -> bool {
        matches!(self.auth, HttpAuth::OAuth { .. })
    }

    /// The explicit `oauth` block, when configured.
    pub fn oauth(&self) -> Option<&OAuthConfig> {
        match &self.auth {
            HttpAuth::OAuth { config, .. } => config.as_ref(),
            HttpAuth::StaticHeaders(_) => None,
        }
    }
}

/// Which OAuth client an HTTP server signs in as.
///
/// A `clientSecret` is only representable alongside a non-empty `clientId`.
#[derive(Clone, PartialEq, Eq)]
pub enum OAuthClient {
    /// Dynamic client registration (RFC 7591).
    Dynamic {
        /// The name a registered client goes by; `heiko` by default.
        client_name: Option<NonEmptyString>,
    },
    /// A client registered with the authorization server beforehand.
    Registered {
        client_id: NonEmptyString,
        /// The registered client's secret. Expands `${VAR}`; never printed
        /// by `Debug`.
        client_secret: Option<NonEmptyString>,
    },
}

impl Default for OAuthClient {
    fn default() -> Self {
        Self::Dynamic { client_name: None }
    }
}

impl OAuthClient {
    pub fn client_id(&self) -> Option<&str> {
        match self {
            Self::Dynamic { .. } => None,
            Self::Registered { client_id, .. } => Some(client_id.as_str()),
        }
    }

    pub fn client_secret(&self) -> Option<&str> {
        match self {
            Self::Dynamic { .. } => None,
            Self::Registered { client_secret, .. } => client_secret.as_deref(),
        }
    }

    pub fn is_dynamic(&self) -> bool {
        matches!(self, Self::Dynamic { .. })
    }
}

impl fmt::Debug for OAuthClient {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Dynamic { client_name } => f
                .debug_struct("Dynamic")
                .field("client_name", client_name)
                .finish(),
            Self::Registered {
                client_id,
                client_secret,
            } => f
                .debug_struct("Registered")
                .field("client_id", client_id)
                .field(
                    "client_secret",
                    &client_secret.as_ref().map(|_| "[redacted]"),
                )
                .finish(),
        }
    }
}

/// An HTTP server's `oauth` block (`docs/reference/mcp.md`, "Signing
/// in"). Every field is optional in JSON; an empty string or `null` is
/// the same as leaving it out.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct OAuthConfig {
    /// Dynamic registration or a pre-registered client.
    pub client: OAuthClient,
    /// Where the browser comes back to after signing in.
    pub callback: LoopbackCallback,
    /// The scopes to ask for, separated by spaces; without them, the
    /// ones the server names.
    pub scope: Option<NonEmptyString>,
    /// The authorization server's metadata, when discovery from the
    /// server cannot find it.
    pub auth_server_metadata_url: Option<HttpUrl>,
}

/// The path the browser comes back to when `callbackUrl` does not name
/// one.
pub const CALLBACK_PATH: &str = "/callback";

/// A validated plain-HTTP loopback callback URL with a non-zero port.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CallbackUrl {
    ip: IpAddr,
    port: NonZeroU16,
    host: String,
    path: String,
}

impl CallbackUrl {
    /// Parses a plain `http://` URL on a loopback host (`127.0.0.0/8`,
    /// `localhost` or `[::1]`) with no user, query or fragment, and a
    /// non-zero port (from the URL, `callback_port`, or both agreeing).
    pub fn parse(
        text: &str,
        callback_port: Option<u16>,
    ) -> Result<Self, String> {
        let url = url::Url::parse(text)
            .map_err(|error| format!("`callbackUrl` is not a URL: {error}"))?;
        if url.scheme() != "http" {
            return Err(
                "`callbackUrl` must be an http:// URL: heiko listens on \
                 it without TLS"
                    .into(),
            );
        }
        if !url.username().is_empty() || url.password().is_some() {
            return Err(
                "`callbackUrl` must not carry a user or password".into()
            );
        }
        if url.query().is_some() || url.fragment().is_some() {
            return Err(
                "`callbackUrl` must not carry a query or fragment".into()
            );
        }
        let (ip, host): (IpAddr, String) = match url.host() {
            Some(url::Host::Ipv4(ip)) if ip.is_loopback() => {
                (ip.into(), ip.to_string())
            }
            Some(url::Host::Ipv6(ip)) if ip.is_loopback() => {
                (ip.into(), format!("[{ip}]"))
            }
            Some(url::Host::Domain(domain))
                if domain.eq_ignore_ascii_case("localhost") =>
            {
                (Ipv4Addr::LOCALHOST.into(), "localhost".into())
            }
            _ => {
                return Err("`callbackUrl` must be on a loopback host: \
                     127.0.0.1, localhost or [::1]"
                    .into());
            }
        };
        // `Url` drops the port when it is http's default, 80.
        let url_port = url.port().or_else(|| {
            let authority = text.split_once("://")?.1.split('/').next()?;
            authority.ends_with(":80").then_some(80)
        });
        let raw_port = match (url_port, callback_port) {
            (Some(a), Some(b)) if a != b => {
                return Err(format!(
                    "`callbackUrl` says port {a} and `callbackPort` says {b}"
                ));
            }
            (Some(port), _) | (None, Some(port)) => port,
            (None, None) => {
                return Err("`callbackUrl` must name its port, or give \
                     `callbackPort`"
                    .into());
            }
        };
        let port = NonZeroU16::new(raw_port).ok_or_else(|| {
            "`callbackUrl` port must be a port, 1 to 65535".to_owned()
        })?;
        Ok(Self {
            ip,
            port,
            host,
            path: url.path().to_owned(),
        })
    }

    /// The canonical `http://<host>:<port><path>` URL.
    pub fn as_url(&self) -> String {
        format!("http://{}:{}{}", self.host, self.port, self.path)
    }
}

/// Where the browser comes back to after signing in: a validated
/// loopback address heiko listens on, and the redirect URI it registers.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum LoopbackCallback {
    /// `http://127.0.0.1:<port>/callback`; any free port when `port` is `None`.
    Default { port: Option<NonZeroU16> },
    /// An explicit validated loopback `callbackUrl`.
    Url(CallbackUrl),
}

impl Default for LoopbackCallback {
    fn default() -> Self {
        Self::Default { port: None }
    }
}

impl LoopbackCallback {
    /// Parses `callbackUrl` and `callbackPort` into a validated loopback
    /// callback. Rejects non-loopback hosts, non-`http` schemes, userinfo,
    /// query/fragment, port 0, missing port on `callbackUrl`, and disagreeing
    /// ports.
    pub fn parse(
        callback_url: Option<&str>,
        callback_port: Option<u16>,
    ) -> Result<Self, String> {
        match callback_url {
            Some(text) => {
                Ok(Self::Url(CallbackUrl::parse(text, callback_port)?))
            }
            None => {
                let port = match callback_port {
                    None => None,
                    Some(raw) => {
                        Some(NonZeroU16::new(raw).ok_or_else(|| {
                            "`callbackPort` must be a port, 1 to 65535"
                                .to_owned()
                        })?)
                    }
                };
                Ok(Self::Default { port })
            }
        }
    }

    /// Default loopback (`127.0.0.1`, `/callback`) on a specific non-zero port.
    pub fn with_port(port: NonZeroU16) -> Self {
        Self::Default { port: Some(port) }
    }

    /// What to listen on: `127.0.0.1` (or another `127.0.0.0/8`), or `::1`.
    pub fn ip(&self) -> IpAddr {
        match self {
            Self::Default { .. } => Ipv4Addr::LOCALHOST.into(),
            Self::Url(url) => url.ip,
        }
    }

    /// 0 for any free port.
    pub fn port(&self) -> u16 {
        match self {
            Self::Default { port } => port.map_or(0, NonZeroU16::get),
            Self::Url(url) => url.port.get(),
        }
    }

    /// As the redirect URI writes it: `127.0.0.1`, `localhost` or `[::1]`.
    pub fn host(&self) -> &str {
        match self {
            Self::Default { .. } => "127.0.0.1",
            Self::Url(url) => &url.host,
        }
    }

    /// Starts with `/`.
    pub fn path(&self) -> &str {
        match self {
            Self::Default { .. } => CALLBACK_PATH,
            Self::Url(url) => &url.path,
        }
    }

    /// The redirect URI once listening on `port`.
    pub fn redirect_uri(&self, port: u16) -> String {
        format!("http://{}:{port}{}", self.host(), self.path())
    }
}

/// A byte stream to a server, for [`Transport::Stream`].
#[cfg(feature = "host")]
pub trait ServerStream:
    AsyncRead + AsyncWrite + Send + Unpin + 'static
{
}

#[cfg(feature = "host")]
impl<T: AsyncRead + AsyncWrite + Send + Unpin + 'static> ServerStream for T {}

/// What [`Dial::open`] gives.
#[cfg(feature = "host")]
pub type OpenStream =
    BoxFuture<'static, std::io::Result<Box<dyn ServerStream>>>;

/// Opens a new stream to a server, once per connection: an in-process
/// server's end of a `tokio::io::duplex`, for example.
#[cfg(feature = "host")]
#[derive(Clone)]
pub struct Dial(Arc<dyn Fn() -> OpenStream + Send + Sync>);

#[cfg(feature = "host")]
impl Dial {
    pub fn new<F, Fut, S>(open: F) -> Self
    where
        F: Fn() -> Fut + Send + Sync + 'static,
        Fut: Future<Output = std::io::Result<S>> + Send + 'static,
        S: ServerStream,
    {
        Self(Arc::new(move || {
            let future = open();
            Box::pin(async move {
                future
                    .await
                    .map(|stream| Box::new(stream) as Box<dyn ServerStream>)
            })
        }))
    }

    /// Opens a stream.
    pub fn open(&self) -> OpenStream {
        (self.0)()
    }
}

#[cfg(feature = "host")]
impl PartialEq for Dial {
    fn eq(&self, other: &Self) -> bool {
        Arc::ptr_eq(&self.0, &other.0)
    }
}

/// How heiko reaches a server.
#[derive(Clone, PartialEq)]
pub enum Transport {
    Stdio(StdioConfig),
    Http(HttpConfig),
    /// A stream the host opens itself, such as an in-process server's.
    /// Never read from or written to a file: [`McpConfig::to_value`]
    /// leaves these servers out.
    #[cfg(feature = "host")]
    Stream(Dial),
}

impl fmt::Debug for Transport {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Stdio(stdio) => f.debug_tuple("Stdio").field(stdio).finish(),
            Self::Http(http) => f.debug_tuple("Http").field(http).finish(),
            #[cfg(feature = "host")]
            Self::Stream(_) => f.write_str("Stream"),
        }
    }
}

/// One `mcpServers` entry, validated.
#[derive(Debug, Clone, PartialEq)]
pub struct ServerConfig {
    /// Matches `^[A-Za-z0-9_-]+$`.
    pub name: String,
    pub transport: Transport,
    pub exposure: Exposure,
    /// Tool name or `*` glob to exposure, in the file's order.
    pub tool_exposure: Vec<(String, Exposure)>,
    pub description: Option<String>,
    pub enabled: bool,
    /// Seconds per call; a progress notification starts it again.
    pub timeout: f64,
}

impl ServerConfig {
    /// An enabled, `direct` server with the default timeout.
    pub fn new(name: impl Into<String>, transport: Transport) -> Self {
        Self {
            name: name.into(),
            transport,
            exposure: Exposure::Direct,
            tool_exposure: Vec::new(),
            description: None,
            enabled: true,
            timeout: DEFAULT_TIMEOUT_SECS,
        }
    }

    /// The exposure of the server's tool `tool`: an exact name in
    /// `toolExposure`, else the first pattern that matches, in order,
    /// else the server's.
    pub fn exposure_of(&self, tool: &str) -> Exposure {
        exposure_of(&self.tool_exposure, self.exposure, tool)
    }

    /// Whether any of the server's tools can be `direct`, before it has
    /// listed them.
    pub fn may_have_direct(&self) -> bool {
        self.exposure == Exposure::Direct
            || self
                .tool_exposure
                .iter()
                .any(|(_, exposure)| *exposure == Exposure::Direct)
    }

    /// Whether the server depends on the repository it runs for: a
    /// stdio server whose `cwd` is relative (not absolute, not `~/`)
    /// starts in the repository. Such a server from the user's file or
    /// the settings runs once per repository; any other is shared by
    /// all of them.
    pub fn per_repo(&self) -> bool {
        match &self.transport {
            Transport::Stdio(StdioConfig { cwd: Some(cwd), .. }) => {
                !cwd.starts_with('~') && Path::new(cwd).is_relative()
            }
            _ => false,
        }
    }

    /// The time a call may take.
    pub fn timeout(&self) -> Duration {
        Duration::from_secs_f64(self.timeout)
    }

    /// The server's namespace, `mcp__<name with - as _>`.
    pub fn namespace(&self) -> String {
        format!("mcp__{}", self.name.replace('-', "_"))
    }

    /// The entry as the format writes it, defaults left out; `None` for
    /// a [`Transport::Stream`] server.
    pub fn to_entry(&self) -> Option<Value> {
        let mut entry = Map::new();
        match &self.transport {
            Transport::Stdio(stdio) => {
                entry.insert("command".into(), json!(stdio.command));
                if !stdio.args.is_empty() {
                    entry.insert("args".into(), json!(stdio.args));
                }
                if !stdio.env.is_empty() {
                    entry.insert("env".into(), pairs_to_object(&stdio.env));
                }
                if let Some(cwd) = &stdio.cwd {
                    entry.insert("cwd".into(), json!(cwd));
                }
            }
            Transport::Http(http) => {
                entry.insert("url".into(), json!(http.url));
                let headers = http.headers();
                if !headers.is_empty() {
                    entry.insert("headers".into(), pairs_to_object(headers));
                }
                if let Some(oauth) = http.oauth() {
                    entry.insert("oauth".into(), oauth_to_value(oauth));
                }
            }
            #[cfg(feature = "host")]
            Transport::Stream(_) => return None,
        }
        if self.exposure != Exposure::Direct {
            entry.insert("exposure".into(), json!(self.exposure.as_str()));
        }
        if !self.tool_exposure.is_empty() {
            let map: Map<String, Value> = self
                .tool_exposure
                .iter()
                .map(|(tool, exposure)| {
                    (tool.clone(), json!(exposure.as_str()))
                })
                .collect();
            entry.insert("toolExposure".into(), Value::Object(map));
        }
        if let Some(description) = &self.description {
            entry.insert("description".into(), json!(description));
        }
        if !self.enabled {
            entry.insert("enabled".into(), json!(false));
        }
        if self.timeout != DEFAULT_TIMEOUT_SECS {
            entry.insert("timeout".into(), json!(self.timeout));
        }
        Some(Value::Object(entry))
    }

    /// The hash a repository server's approval is saved under: the
    /// SHA-256, in hex, of the name, a NUL and the entry as
    /// [`Self::to_entry`] prints it. Any change to the entry changes it;
    /// formatting the file does not.
    pub fn approval_hash(&self) -> String {
        let mut entry = self.to_entry().unwrap_or(Value::Null);
        // A file lists `env` and `headers` in any order, and each order
        // means the same, so they are hashed sorted. `args` and
        // `toolExposure` keep theirs: there the order means something.
        for key in ["env", "headers"] {
            if let Some(Value::Object(pairs)) = entry.get_mut(key) {
                pairs.sort_keys();
            }
        }
        let mut hasher = Sha256::new();
        hasher.update(self.name.as_bytes());
        hasher.update([0]);
        hasher.update(entry.to_string().as_bytes());
        hex(&hasher.finalize())
    }
}

fn oauth_to_value(oauth: &OAuthConfig) -> Value {
    let mut object = Map::new();
    match &oauth.client {
        OAuthClient::Dynamic { client_name } => {
            if let Some(name) = client_name {
                object.insert("clientName".into(), json!(name.as_str()));
            }
        }
        OAuthClient::Registered {
            client_id,
            client_secret,
        } => {
            object.insert("clientId".into(), json!(client_id.as_str()));
            if let Some(secret) = client_secret {
                object.insert("clientSecret".into(), json!(secret.as_str()));
            }
        }
    }
    match &oauth.callback {
        LoopbackCallback::Default { port: Some(port) } => {
            object.insert("callbackPort".into(), json!(port.get()));
        }
        LoopbackCallback::Default { port: None } => {}
        LoopbackCallback::Url(url) => {
            object.insert("callbackUrl".into(), json!(url.as_url()));
        }
    }
    if let Some(scope) = &oauth.scope {
        object.insert("scope".into(), json!(scope.as_str()));
    }
    if let Some(url) = &oauth.auth_server_metadata_url {
        object.insert("authServerMetadataUrl".into(), json!(url.as_str()));
    }
    Value::Object(object)
}

fn pairs_to_object(pairs: &[(String, String)]) -> Value {
    Value::Object(
        pairs
            .iter()
            .map(|(key, value)| (key.clone(), json!(value)))
            .collect(),
    )
}

/// The exposure of `tool` under `rules`: an exact name wins, then the
/// first pattern with a `*` that matches, in order, then `default`.
pub fn exposure_of(
    rules: &[(String, Exposure)],
    default: Exposure,
    tool: &str,
) -> Exposure {
    if let Some((_, exposure)) = rules.iter().find(|(key, _)| key == tool) {
        return *exposure;
    }
    rules
        .iter()
        .find(|(key, _)| key.contains('*') && glob_matches(key, tool))
        .map_or(default, |(_, exposure)| *exposure)
}

/// Whether `pattern`, where `*` stands for any run of characters,
/// matches all of `text`.
pub fn glob_matches(pattern: &str, text: &str) -> bool {
    let mut parts = pattern.split('*');
    let first = parts.next().unwrap_or_default();
    let Some(mut rest) = text.strip_prefix(first) else {
        return false;
    };
    let parts: Vec<&str> = parts.collect();
    let Some((last, middle)) = parts.split_last() else {
        // No `*`: the whole text must be the pattern.
        return rest.is_empty();
    };
    for part in middle {
        match rest.find(part) {
            Some(at) => rest = &rest[at + part.len()..],
            None => return false,
        }
    }
    rest.len() >= last.len() && rest.ends_with(last)
}

/// Where a server's entry came from, in merge order.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum Origin {
    /// The user's file, `~/.config/heiko/mcp.json`.
    User,
    /// The plugin's settings, which heiko-ui's page edits.
    Settings,
    /// A file of one of the project's repositories,
    /// `<repository>/.heiko/mcp.json`. Its servers wait for the user's
    /// approval, given per project.
    Repo,
}

impl fmt::Display for Origin {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::User => "user file",
            Self::Settings => "settings",
            Self::Repo => "repository file",
        })
    }
}

/// An entry or a file that was skipped, and why.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ConfigError {
    pub origin: Option<Origin>,
    /// The server, when one entry is at fault.
    pub server: Option<String>,
    pub message: String,
}

impl ConfigError {
    fn server(server: &str, message: impl Into<String>) -> Self {
        Self {
            origin: None,
            server: Some(server.to_owned()),
            message: message.into(),
        }
    }

    fn file(message: impl Into<String>) -> Self {
        Self {
            origin: None,
            server: None,
            message: message.into(),
        }
    }
}

impl fmt::Display for ConfigError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        if let Some(origin) = self.origin {
            write!(f, "{origin}: ")?;
        }
        if let Some(server) = &self.server {
            write!(f, "server `{server}`: ")?;
        }
        f.write_str(&self.message)
    }
}

impl std::error::Error for ConfigError {}

/// Whether `name` is a valid server name: `^[A-Za-z0-9_-]+$`.
pub fn valid_name(name: &str) -> bool {
    !name.is_empty()
        && name.bytes().all(|byte| {
            byte.is_ascii_alphanumeric() || byte == b'_' || byte == b'-'
        })
}

/// A set of servers: one file's, or the settings'.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct McpConfig {
    pub servers: Vec<ServerConfig>,
}

impl McpConfig {
    /// Reads a file's text. A file that is not JSON is one error and no
    /// servers; an invalid entry is an error and is skipped, and the
    /// others are kept.
    pub fn parse(text: &str) -> (Self, Vec<ConfigError>) {
        match serde_json::from_str::<Value>(text) {
            Ok(value) => Self::from_value(&value),
            Err(error) => (
                Self::default(),
                vec![ConfigError::file(format!("not valid JSON: {error}"))],
            ),
        }
    }

    /// Reads `{ "mcpServers": { ... } }`. No `mcpServers` is no servers.
    pub fn from_value(value: &Value) -> (Self, Vec<ConfigError>) {
        let mut errors = Vec::new();
        let Some(object) = value.as_object() else {
            return (
                Self::default(),
                vec![ConfigError::file("the file must hold a JSON object")],
            );
        };
        let servers = match object.get("mcpServers") {
            None | Some(Value::Null) => return (Self::default(), errors),
            Some(Value::Object(servers)) => servers,
            Some(_) => {
                return (
                    Self::default(),
                    vec![ConfigError::file("`mcpServers` must be an object")],
                );
            }
        };
        let mut config = Self::default();
        for (name, entry) in servers {
            match parse_entry(name, entry) {
                Ok(server) => config.servers.push(server),
                Err(message) => errors.push(ConfigError::server(name, message)),
            }
        }
        (config, errors)
    }

    /// `{ "mcpServers": { ... } }`, every server but the
    /// [`Transport::Stream`] ones.
    pub fn to_value(&self) -> Value {
        let servers: Map<String, Value> = self
            .servers
            .iter()
            .filter_map(|server| {
                Some((server.name.clone(), server.to_entry()?))
            })
            .collect();
        json!({ "mcpServers": servers })
    }

    /// [`Self::to_value`], pretty-printed.
    pub fn to_json(&self) -> String {
        serde_json::to_string_pretty(&self.to_value())
            .expect("a JSON value always prints")
    }
}

fn parse_entry(name: &str, entry: &Value) -> Result<ServerConfig, String> {
    if !valid_name(name) {
        return Err(
            "a server name may hold only letters, digits, `-` and `_`".into()
        );
    }
    let Some(entry) = entry.as_object() else {
        return Err("the entry must be an object".into());
    };
    let kind = match entry.get("type") {
        None | Some(Value::Null) => None,
        Some(Value::String(kind)) => Some(kind.as_str()),
        Some(_) => return Err("`type` must be a string".into()),
    };
    let has_command = entry.contains_key("command");
    let has_url = entry.contains_key("url");
    let transport = match kind {
        Some("sse") => return Err(SSE_REFUSED.into()),
        Some("stdio") => stdio(entry)?,
        Some("http" | "streamable-http") => http(entry)?,
        Some(other) => {
            return Err(format!(
                "unknown `type` `{other}`; use `stdio`, `http` or `streamable-http`"
            ));
        }
        None => match (has_command, has_url) {
            (true, true) => {
                return Err("give either `command` or `url`, not both".into());
            }
            (true, false) => stdio(entry)?,
            (false, true) => http(entry)?,
            (false, false) => {
                return Err("give `command` for a stdio server or `url` for an HTTP one".into());
            }
        },
    };
    let exposure = match entry.get("exposure") {
        None | Some(Value::Null) => Exposure::Direct,
        Some(value) => exposure_value(value, "`exposure`")?,
    };
    let tool_exposure = match entry.get("toolExposure") {
        None | Some(Value::Null) => Vec::new(),
        Some(Value::Object(map)) => map
            .iter()
            .map(|(tool, value)| {
                Ok((
                    tool.clone(),
                    exposure_value(value, &format!("`toolExposure.{tool}`"))?,
                ))
            })
            .collect::<Result<_, String>>()?,
        Some(_) => return Err("`toolExposure` must be an object".into()),
    };
    let description = optional_string(entry, "description")?;
    let enabled = match entry.get("enabled") {
        None | Some(Value::Null) => true,
        Some(Value::Bool(enabled)) => *enabled,
        Some(_) => return Err("`enabled` must be true or false".into()),
    };
    let timeout = match entry.get("timeout") {
        None | Some(Value::Null) => DEFAULT_TIMEOUT_SECS,
        Some(value) => match value.as_f64() {
            Some(secs) if secs > 0.0 && secs.is_finite() && secs <= 1e9 => secs,
            _ => {
                return Err(
                    "`timeout` must be a positive number of seconds".into()
                );
            }
        },
    };
    Ok(ServerConfig {
        name: name.to_owned(),
        transport,
        exposure,
        tool_exposure,
        description,
        enabled,
        timeout,
    })
}

fn exposure_value(value: &Value, what: &str) -> Result<Exposure, String> {
    value.as_str().and_then(Exposure::parse).ok_or_else(|| {
        format!("{what} must be `direct`, `codemode` or `hidden`")
    })
}

fn optional_string(
    entry: &Map<String, Value>,
    key: &str,
) -> Result<Option<String>, String> {
    match entry.get(key) {
        None | Some(Value::Null) => Ok(None),
        Some(Value::String(text)) => Ok(Some(text.clone())),
        Some(_) => Err(format!("`{key}` must be a string")),
    }
}

fn string_map(
    entry: &Map<String, Value>,
    key: &str,
) -> Result<Vec<(String, String)>, String> {
    match entry.get(key) {
        None | Some(Value::Null) => Ok(Vec::new()),
        Some(Value::Object(map)) => map
            .iter()
            .map(|(name, value)| match value {
                Value::String(value) => Ok((name.clone(), value.clone())),
                _ => Err(format!("`{key}.{name}` must be a string")),
            })
            .collect(),
        Some(_) => Err(format!("`{key}` must be an object of strings")),
    }
}

fn stdio(entry: &Map<String, Value>) -> Result<Transport, String> {
    if entry.contains_key("url") {
        return Err("a stdio server takes `command`, not `url`".into());
    }
    let command = match entry.get("command") {
        Some(Value::String(command)) if !command.trim().is_empty() => {
            command.clone()
        }
        _ => return Err("`command` must be a non-empty string".into()),
    };
    let args = match entry.get("args") {
        None | Some(Value::Null) => Vec::new(),
        Some(Value::Array(args)) => args
            .iter()
            .map(|arg| {
                arg.as_str().map(str::to_owned).ok_or_else(|| {
                    "`args` must be an array of strings".to_owned()
                })
            })
            .collect::<Result<_, _>>()?,
        Some(_) => return Err("`args` must be an array of strings".into()),
    };
    Ok(Transport::Stdio(StdioConfig {
        command,
        args,
        env: string_map(entry, "env")?,
        cwd: optional_string(entry, "cwd")?,
    }))
}

fn http(entry: &Map<String, Value>) -> Result<Transport, String> {
    if entry.contains_key("command") {
        return Err("an HTTP server takes `url`, not `command`".into());
    }
    let url = match entry.get("url") {
        Some(Value::String(url)) => url.clone(),
        _ => return Err("`url` must be a string".into()),
    };
    let lower = url.to_ascii_lowercase();
    let rest = lower
        .strip_prefix("https://")
        .or_else(|| lower.strip_prefix("http://"));
    if rest.is_none_or(str::is_empty) {
        return Err("`url` must be an http or https URL".into());
    }
    let headers = string_map(entry, "headers")?;
    let oauth = match entry.get("oauth") {
        None | Some(Value::Null) => None,
        Some(Value::Object(block)) => Some(oauth(block)?),
        Some(_) => return Err("`oauth` must be an object".into()),
    };
    let config = HttpConfig::from_parts(url, headers, oauth)?;
    Ok(Transport::Http(config))
}

/// An `oauth` block, checked. Empty strings and nulls are absent.
fn oauth(block: &Map<String, Value>) -> Result<OAuthConfig, String> {
    let text = |key: &str| -> Result<Option<NonEmptyString>, String> {
        match block.get(key) {
            None | Some(Value::Null) => Ok(None),
            Some(Value::String(text)) => Ok(NonEmptyString::new(text.clone())),
            Some(_) => Err(format!("`oauth.{key}` must be a string")),
        }
    };
    let callback_port = match block.get("callbackPort") {
        None | Some(Value::Null) => None,
        Some(value) => match value.as_u64() {
            Some(port @ 1..=65535) => Some(port as u16),
            _ => {
                return Err(
                    "`oauth.callbackPort` must be a port, 1 to 65535".into()
                );
            }
        },
    };
    let client_id = text("clientId")?;
    let client_secret = text("clientSecret")?;
    let client_name = text("clientName")?;
    let client = match (client_id, client_secret) {
        (Some(client_id), client_secret) => OAuthClient::Registered {
            client_id,
            client_secret,
        },
        (None, Some(_)) => {
            return Err("`oauth.clientSecret` needs `oauth.clientId`".into());
        }
        (None, None) => OAuthClient::Dynamic { client_name },
    };
    let callback_url = text("callbackUrl")?;
    let callback =
        LoopbackCallback::parse(callback_url.as_deref(), callback_port)
            .map_err(|error| format!("`oauth`: {error}"))?;
    let scope = text("scope")?;
    let auth_server_metadata_url = text("authServerMetadataUrl")?
        .map(|url| {
            HttpUrl::parse(&url)
                .map_err(|msg| format!("`oauth.authServerMetadataUrl` {msg}"))
        })
        .transpose()?;
    Ok(OAuthConfig {
        client,
        callback,
        scope,
        auth_server_metadata_url,
    })
}

/// Servers merged from every place they come from, in order, a later
/// entry replacing an earlier one of the same name in its place. A name
/// that differs from an earlier one only in `-` and `_` clashes with it:
/// it is reported and skipped.
pub fn merge(
    layers: &[(Origin, &McpConfig)],
) -> (Vec<(Origin, ServerConfig)>, Vec<ConfigError>) {
    let mut merged: Vec<(Origin, ServerConfig)> = Vec::new();
    for (origin, config) in layers {
        for server in &config.servers {
            match merged.iter().position(|(_, kept)| kept.name == server.name) {
                Some(at) => merged[at] = (*origin, server.clone()),
                None => merged.push((*origin, server.clone())),
            }
        }
    }
    let mut kept: Vec<(Origin, ServerConfig)> = Vec::new();
    let mut errors = Vec::new();
    for (origin, server) in merged {
        let namespace = server.namespace();
        match kept.iter().find(|(_, other)| other.namespace() == namespace) {
            Some((_, other)) => errors.push(ConfigError {
                origin: Some(origin),
                server: Some(server.name.clone()),
                message: format!(
                    "clashes with server `{}`: names that differ only in `-` and `_` share the namespace `{namespace}`",
                    other.name
                ),
            }),
            None => kept.push((origin, server)),
        }
    }
    (kept, errors)
}

/// The plugin's settings, which heiko-ui's page edits: the servers added
/// there, the repository servers the user approved in each project, by
/// the project's id and [`ServerConfig::approval_hash`], and the servers
/// the page turned off.
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
pub struct Settings {
    #[serde(
        rename = "mcpServers",
        default,
        skip_serializing_if = "Map::is_empty"
    )]
    pub servers: Map<String, Value>,
    #[serde(
        rename = "approvedServers",
        default,
        skip_serializing_if = "BTreeMap::is_empty"
    )]
    pub approved: BTreeMap<String, BTreeSet<String>>,
    /// The repository servers the user left for later in each project,
    /// as the approvals are kept: they wait on the page, out of the
    /// project's inbox.
    #[serde(
        rename = "laterServers",
        default,
        skip_serializing_if = "BTreeMap::is_empty"
    )]
    pub later: BTreeMap<String, BTreeSet<String>>,
    #[serde(
        rename = "disabledServers",
        default,
        skip_serializing_if = "Disabled::is_empty"
    )]
    pub disabled: Disabled,
}

impl Settings {
    /// The settings' servers, validated.
    pub fn config(&self) -> (McpConfig, Vec<ConfigError>) {
        McpConfig::from_value(&json!({ "mcpServers": self.servers }))
    }

    /// Whether the user approved the entry hashed `hash` in `project`:
    /// an approval holds in the project it was given in, and no other.
    pub fn is_approved(&self, project: &str, hash: &str) -> bool {
        self.approved
            .get(project)
            .is_some_and(|hashes| hashes.contains(hash))
    }

    /// Approves the entry hashed `hash` in `project`: it is left for
    /// later no more.
    pub fn approve(&mut self, project: &str, hash: &str) {
        self.approved
            .entry(project.to_owned())
            .or_default()
            .insert(hash.to_owned());
        if let Some(hashes) = self.later.get_mut(project) {
            hashes.remove(hash);
        }
        self.later.retain(|_, hashes| !hashes.is_empty());
    }

    /// Whether the user left the entry hashed `hash` for later in
    /// `project`: it waits for approval still, and asks no more. An
    /// entry that changes has another hash, so it asks again.
    pub fn is_later(&self, project: &str, hash: &str) -> bool {
        self.later
            .get(project)
            .is_some_and(|hashes| hashes.contains(hash))
    }

    /// Leaves the entry hashed `hash` for later in `project`; one that
    /// is approved there stays approved.
    pub fn leave_for_later(&mut self, project: &str, hash: &str) {
        if self.is_approved(project, hash) {
            return;
        }
        self.later
            .entry(project.to_owned())
            .or_default()
            .insert(hash.to_owned());
    }
}

/// The servers the page turned off, by name, without touching their
/// entries: `user` for the user's servers (the user's file's, the
/// settings') in every project, and `projects`, keyed by the project's
/// id, for any server in that project alone.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct Disabled {
    #[serde(default, skip_serializing_if = "BTreeSet::is_empty")]
    pub user: BTreeSet<String>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub projects: BTreeMap<String, BTreeSet<String>>,
}

impl Disabled {
    pub fn is_empty(&self) -> bool {
        self.user.is_empty() && self.projects.is_empty()
    }

    /// Whether `name` is turned off in `project` (its id), or for the
    /// user's servers everywhere without one.
    pub fn is_off(&self, project: Option<&str>, name: &str) -> bool {
        match project {
            None => self.user.contains(name),
            Some(project) => self
                .projects
                .get(project)
                .is_some_and(|names| names.contains(name)),
        }
    }

    /// Turns `name` off, or on again, in `project` or everywhere. A
    /// project left with nothing turned off is forgotten.
    pub fn set(&mut self, project: Option<&str>, name: &str, off: bool) {
        let names = match project {
            None => &mut self.user,
            Some(project) => {
                self.projects.entry(project.to_owned()).or_default()
            }
        };
        if off {
            names.insert(name.to_owned());
        } else {
            names.remove(name);
        }
        self.projects.retain(|_, names| !names.is_empty());
    }

    /// Why the server `name` from `origin`, whose entry says `enabled`,
    /// is off in `project` (its id), or in the user's servers alone
    /// without one; `None` when it is on. Its entry's `enabled: false`
    /// comes first, then the user's servers turned off everywhere (which
    /// a repository's own server ignores), then the project's.
    pub fn off(
        &self,
        origin: Origin,
        name: &str,
        enabled: bool,
        project: Option<&str>,
    ) -> Option<Off> {
        if !enabled {
            Some(Off::Entry)
        } else if origin != Origin::Repo && self.is_off(None, name) {
            Some(Off::Everywhere)
        } else if project.is_some() && self.is_off(project, name) {
            Some(Off::Project)
        } else {
            None
        }
    }
}

/// Why a server is off.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Off {
    /// Its entry says `enabled: false`; only editing it turns it on.
    Entry,
    /// The page turned one of the user's servers off for every
    /// project.
    Everywhere,
    /// The page turned it off in this project.
    Project,
}

/// A repository server waiting for the user's approval.
#[derive(Debug, Clone, PartialEq)]
pub struct PendingApproval {
    pub server: ServerConfig,
    /// What to approve in the project to approve it
    /// ([`Settings::approve`]).
    pub hash: String,
    /// The user left it for later in the project
    /// ([`Settings::leave_for_later`]): it waits, and asks no more.
    pub later: bool,
}

/// Every server heiko would connect to, after merging and approval.
#[derive(Debug, Clone, Default)]
pub struct Sources {
    /// The servers to run, enabled or not, in merge order.
    pub servers: Vec<(Origin, ServerConfig)>,
    /// Entries and files that were skipped.
    pub errors: Vec<ConfigError>,
    /// Repository servers that are not connected until approved.
    pub pending: Vec<PendingApproval>,
    /// Why each server that is off is off, by name.
    pub off: BTreeMap<String, Off>,
    /// Which repository's file each repository server comes from,
    /// waiting or not, by name: its place in the project's order. The
    /// server runs in that repository.
    pub defined_in: BTreeMap<String, usize>,
}

impl Sources {
    /// Merges the layers: the user's file, the settings, then the file
    /// of each repository of the project `project` (its id), in the
    /// project's order, so a project's servers are those of all its
    /// repositories' files. `user` and `repos` are the files' parsed
    /// contents, where they exist. A repository server connects once
    /// approved in `project`; the user's servers alone have neither.
    pub fn merge(
        user: Option<&McpConfig>,
        settings: &Settings,
        project: Option<&str>,
        repos: &[Option<&McpConfig>],
    ) -> Self {
        let (settings_config, mut errors) = settings.config();
        for error in &mut errors {
            error.origin = Some(Origin::Settings);
        }
        let empty = McpConfig::default();
        let mut layers = vec![
            (Origin::User, user.unwrap_or(&empty)),
            (Origin::Settings, &settings_config),
        ];
        layers.extend(
            repos
                .iter()
                .map(|repo| (Origin::Repo, repo.unwrap_or(&empty))),
        );
        let (merged, merge_errors) = merge(&layers);
        errors.extend(merge_errors);
        let mut servers = Vec::new();
        let mut pending = Vec::new();
        let mut defined_in = BTreeMap::new();
        for (origin, server) in merged {
            if origin != Origin::Repo {
                servers.push((origin, server));
                continue;
            }
            // The last repository to name it: its entry is the one kept.
            let from = repos.iter().rposition(|repo| {
                repo.is_some_and(|repo| {
                    repo.servers.iter().any(|other| other.name == server.name)
                })
            });
            defined_in.extend(from.map(|from| (server.name.clone(), from)));
            let hash = server.approval_hash();
            let approved = project
                .is_some_and(|project| settings.is_approved(project, &hash));
            if approved {
                servers.push((origin, server));
            } else {
                let later = project
                    .is_some_and(|project| settings.is_later(project, &hash));
                pending.push(PendingApproval {
                    server,
                    hash,
                    later,
                });
            }
        }
        Self {
            servers,
            errors,
            pending,
            off: BTreeMap::new(),
            defined_in,
        }
    }

    /// Approves every repository server: a repository no person attends,
    /// an agent's, connects its servers without asking (ADR 0037).
    pub fn trust_repo(&mut self) {
        for pending in std::mem::take(&mut self.pending) {
            self.servers.push((Origin::Repo, pending.server));
        }
    }

    /// Turns off the servers the settings turn off in `project` (its
    /// id), or in the user's servers alone without one
    /// ([`Disabled::off`]): a server is on when its entry says so and
    /// nothing turned it off. Run after every server is added, once: a
    /// server it turned off reads as one whose entry is off. Approvals
    /// are not touched.
    pub fn disable(&mut self, settings: &Settings, project: Option<&str>) {
        self.off.clear();
        for (origin, server) in &mut self.servers {
            let off = settings.disabled.off(
                *origin,
                &server.name,
                server.enabled,
                project,
            );
            server.enabled = off.is_none();
            if let Some(off) = off {
                self.off.insert(server.name.clone(), off);
            }
        }
    }

    /// Reads `<user_dir>/mcp.json` and, for the project `project` (its
    /// id), each `<repo>/.heiko/mcp.json` of `repos`, where they exist,
    /// and merges them with the settings' servers.
    pub fn load(
        user_dir: Option<&Path>,
        settings: &Settings,
        project: Option<&str>,
        repos: &[&Path],
    ) -> Self {
        let repos: Vec<Read> =
            repos.iter().map(|repo| Read::repo(repo)).collect();
        Self::from_reads(&Read::user(user_dir), settings, project, &repos)
    }

    /// [`Self::merge`] of files already read, their errors first.
    pub fn from_reads(
        user: &Read,
        settings: &Settings,
        project: Option<&str>,
        repos: &[Read],
    ) -> Self {
        let configs: Vec<Option<&McpConfig>> =
            repos.iter().map(|repo| repo.config.as_ref()).collect();
        let mut sources =
            Self::merge(user.config.as_ref(), settings, project, &configs);
        let mut errors: Vec<ConfigError> = user
            .errors
            .iter()
            .chain(repos.iter().flat_map(|repo| &repo.errors))
            .cloned()
            .collect();
        errors.append(&mut sources.errors);
        sources.errors = errors;
        sources
    }

    /// Adds `server` after every file and the settings, replacing one of
    /// the same name, as the settings'. A name that clashes with another
    /// server's namespace is reported and skipped.
    pub fn add(&mut self, server: ServerConfig) {
        let namespace = server.namespace();
        let clash = self.servers.iter().find(|(_, other)| {
            other.name != server.name && other.namespace() == namespace
        });
        if let Some((_, other)) = clash {
            self.errors.push(ConfigError {
                origin: Some(Origin::Settings),
                server: Some(server.name.clone()),
                message: format!(
                    "clashes with server `{}`: names that differ only in `-` and `_` share the namespace `{namespace}`",
                    other.name
                ),
            });
            return;
        }
        self.pending
            .retain(|pending| pending.server.name != server.name);
        self.defined_in.remove(&server.name);
        match self.servers.iter().position(|(_, s)| s.name == server.name) {
            Some(at) => self.servers[at] = (Origin::Settings, server),
            None => self.servers.push((Origin::Settings, server)),
        }
    }
}

/// A file of servers as read: its servers, when it exists, and what was
/// wrong with it.
#[derive(Debug, Clone, Default)]
pub struct Read {
    pub config: Option<McpConfig>,
    pub errors: Vec<ConfigError>,
}

impl Read {
    /// Parses the result of reading `path`, marking errors as `origin`'s.
    /// A missing file (`NotFound`) yields no servers and no error.
    pub fn from_result(
        path: &Path,
        origin: Origin,
        result: std::io::Result<String>,
    ) -> Self {
        let text = match result {
            Ok(text) => text,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                return Self::default();
            }
            Err(error) => {
                return Self {
                    config: None,
                    errors: vec![ConfigError {
                        origin: Some(origin),
                        server: None,
                        message: format!(
                            "cannot read {}: {error}",
                            path.display()
                        ),
                    }],
                };
            }
        };
        let (config, errors) = McpConfig::parse(&text);
        Self {
            config: Some(config),
            errors: errors
                .into_iter()
                .map(|mut error| {
                    error.origin = Some(origin);
                    error
                })
                .collect(),
        }
    }

    /// Reads `path`, its errors marked as `origin`'s. A file that is not
    /// there is no servers and no error.
    pub fn file(path: &Path, origin: Origin) -> Self {
        Self::from_result(path, origin, std::fs::read_to_string(path))
    }

    /// `<user_dir>/mcp.json`, when there is a user directory.
    pub fn user(user_dir: Option<&Path>) -> Self {
        user_dir.map_or_else(Self::default, |dir| {
            Self::file(&dir.join(USER_FILE), Origin::User)
        })
    }

    /// `<repo>/.heiko/mcp.json`.
    pub fn repo(repo: &Path) -> Self {
        Self::file(&repo.join(REPO_FILE), Origin::Repo)
    }
}

/// Looks a variable up in heiko's environment.
pub type EnvLookup = Arc<dyn Fn(&str) -> Option<String> + Send + Sync>;

/// The process's environment.
pub fn process_env() -> EnvLookup {
    Arc::new(|name| std::env::var(name).ok())
}

/// Replaces each `${NAME}` (`NAME` a letter or `_`, then letters, digits
/// and `_`) with the variable's value. Anything else, a lone `$` or an
/// unclosed `${` included, stays as it is. A variable that is not set
/// is the error, by name.
pub fn expand_vars(
    text: &str,
    lookup: &dyn Fn(&str) -> Option<String>,
) -> Result<String, String> {
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(at) = rest.find("${") {
        out.push_str(&rest[..at]);
        let after = &rest[at + 2..];
        let name_len = after
            .bytes()
            .take_while(|byte| byte.is_ascii_alphanumeric() || *byte == b'_')
            .count();
        let name = &after[..name_len];
        let valid = !name.is_empty()
            && !name.as_bytes()[0].is_ascii_digit()
            && after[name_len..].starts_with('}');
        if valid {
            out.push_str(&lookup(name).ok_or_else(|| name.to_owned())?);
            rest = &after[name_len + 1..];
        } else {
            out.push_str("${");
            rest = after;
        }
    }
    out.push_str(rest);
    Ok(out)
}

/// `~/` at the start of `text` becomes `home/`; `~` alone becomes
/// `home`. Without a home, the text stays as it is.
pub fn expand_home(text: &str, home: Option<&Path>) -> String {
    let Some(home) = home else {
        return text.to_owned();
    };
    if text == "~" {
        return home.display().to_string();
    }
    match text.strip_prefix("~/") {
        Some(rest) => home.join(rest).display().to_string(),
        None => text.to_owned(),
    }
}

/// Fingerprint of the saved settings entry for a conditional removal.
pub fn entry_hash(entry: &Value) -> String {
    hex(&Sha256::digest(entry.to_string().as_bytes()))
}

pub fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|byte| format!("{byte:02x}")).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn missing_variable_is_named() {
        let lookup = |name: &str| (name == "A").then(|| "1".to_owned());
        assert_eq!(expand_vars("x${A}y", &lookup).unwrap(), "x1y");
        assert_eq!(expand_vars("${B}", &lookup).unwrap_err(), "B");
        assert_eq!(expand_vars("${1A} ${", &lookup).unwrap(), "${1A} ${");
    }

    #[test]
    fn home_is_expanded() {
        let home = Path::new("/h");
        assert_eq!(expand_home("~/bin/x", Some(home)), "/h/bin/x");
        assert_eq!(expand_home("a~/x", Some(home)), "a~/x");
        assert_eq!(expand_home("~/x", None), "~/x");
    }
}

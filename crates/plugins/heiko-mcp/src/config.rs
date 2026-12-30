//! Resolve MCP servers from Heiko's configuration file and settings.
//! The host adds any in-process connections before applying switches.

use std::{
    collections::{BTreeMap, BTreeSet},
    fmt,
    net::{IpAddr, Ipv4Addr},
    num::NonZeroU16,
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

/// The user's file, under the user's configuration directory (`~/.config/heiko`).
pub const USER_FILE: &str = "mcp.json";

/// Who sees a server's or a tool's tools.
#[derive(
    Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize,
)]
#[serde(rename_all = "snake_case")]
pub enum Exposure {
    #[default]
    Direct,
    Codemode,
    Hidden,
}

impl Exposure {
    pub const ALL: [Self; 3] = [Self::Direct, Self::Codemode, Self::Hidden];

    pub fn parse(text: &str) -> Option<Self> {
        match text {
            "direct" => Some(Self::Direct),
            "codemode" => Some(Self::Codemode),
            "hidden" => Some(Self::Hidden),
            _ => None,
        }
    }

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
    pub command: String,
    pub args: Vec<String>,
    pub env: Vec<(String, String)>,
    pub cwd: Option<String>,
}

fn has_authorization_header(headers: &[(String, String)]) -> bool {
    headers
        .iter()
        .any(|(name, _)| name.eq_ignore_ascii_case("authorization"))
}

fn non_empty(value: Option<String>) -> Option<String> {
    value.filter(|s| !s.is_empty())
}

fn validate_http_url(text: &str) -> Result<(), String> {
    match url::Url::parse(text) {
        Ok(p) if matches!(p.scheme(), "http" | "https") => Ok(()),
        _ => Err("must be an http or https URL".into()),
    }
}

/// A streamable HTTP server.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct HttpConfig {
    pub url: String,
    pub headers: Vec<(String, String)>,
    pub oauth: Option<OAuthConfig>,
}

impl HttpConfig {
    pub fn new(url: impl Into<String>) -> Self {
        Self {
            url: url.into(),
            headers: Vec::new(),
            oauth: None,
        }
    }

    pub fn with_oauth(url: impl Into<String>, oauth: OAuthConfig) -> Self {
        Self {
            url: url.into(),
            headers: Vec::new(),
            oauth: Some(oauth),
        }
    }

    pub fn with_headers(
        url: impl Into<String>,
        headers: Vec<(String, String)>,
    ) -> Self {
        Self {
            url: url.into(),
            headers,
            oauth: None,
        }
    }

    pub fn from_parts(
        url: String,
        headers: Vec<(String, String)>,
        oauth: Option<OAuthConfig>,
    ) -> Result<Self, String> {
        if has_authorization_header(&headers) && oauth.is_some() {
            return Err("`oauth` is for a server without an `Authorization` \
                 header: give one or the other"
                .into());
        }
        Ok(Self {
            url,
            headers,
            oauth,
        })
    }

    pub fn headers(&self) -> &[(String, String)] {
        &self.headers
    }

    pub fn uses_oauth(&self) -> bool {
        !has_authorization_header(&self.headers)
    }

    pub fn oauth(&self) -> Option<&OAuthConfig> {
        self.oauth.as_ref()
    }
}

/// An HTTP server's `oauth` block (`docs/reference/mcp.md`, "Signing in").
#[derive(Clone, PartialEq, Eq, Default)]
pub struct OAuthConfig {
    pub client_id: Option<String>,
    pub client_secret: Option<String>,
    pub client_name: Option<String>,
    pub callback: LoopbackCallback,
    pub scope: Option<String>,
    pub auth_server_metadata_url: Option<String>,
}

impl OAuthConfig {
    pub fn is_dynamic(&self) -> bool {
        self.client_id.is_none()
    }
}

impl fmt::Debug for OAuthConfig {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("OAuthConfig")
            .field("client_id", &self.client_id)
            .field(
                "client_secret",
                &self.client_secret.as_ref().map(|_| "[redacted]"),
            )
            .field("client_name", &self.client_name)
            .field("callback", &self.callback)
            .field("scope", &self.scope)
            .field("auth_server_metadata_url", &self.auth_server_metadata_url)
            .finish()
    }
}

/// The path the browser comes back to when `callbackUrl` does not name one.
pub const CALLBACK_PATH: &str = "/callback";

/// Where the browser comes back to after signing in.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LoopbackCallback {
    ip: IpAddr,
    port: Option<NonZeroU16>,
    host: String,
    path: String,
    explicit_url: bool,
}

impl Default for LoopbackCallback {
    fn default() -> Self {
        Self {
            ip: Ipv4Addr::LOCALHOST.into(),
            port: None,
            host: "127.0.0.1".into(),
            path: CALLBACK_PATH.into(),
            explicit_url: false,
        }
    }
}

impl LoopbackCallback {
    pub fn parse(
        callback_url: Option<&str>,
        callback_port: Option<u16>,
    ) -> Result<Self, String> {
        let Some(text) = callback_url else {
            let port = callback_port
                .map(|raw| {
                    NonZeroU16::new(raw).ok_or_else(|| {
                        "`callbackPort` must be a port, 1 to 65535".to_owned()
                    })
                })
                .transpose()?;
            return Ok(Self {
                port,
                ..Self::default()
            });
        };
        let url = url::Url::parse(text)
            .map_err(|e| format!("`callbackUrl` is not a URL: {e}"))?;
        if url.scheme() != "http" {
            return Err("`callbackUrl` must be an http:// URL: heiko listens \
                 on it without TLS"
                .into());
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
        let (ip, host) = match url.host() {
            Some(url::Host::Ipv4(ip)) if ip.is_loopback() => {
                (ip.into(), ip.to_string())
            }
            Some(url::Host::Ipv6(ip)) if ip.is_loopback() => {
                (ip.into(), format!("[{ip}]"))
            }
            Some(url::Host::Domain(d))
                if d.eq_ignore_ascii_case("localhost") =>
            {
                (Ipv4Addr::LOCALHOST.into(), "localhost".into())
            }
            _ => {
                return Err("`callbackUrl` must be on a loopback host: \
                     127.0.0.1, localhost or [::1]"
                    .into());
            }
        };
        let url_port = url.port().or_else(|| {
            text.split_once("://")?
                .1
                .split('/')
                .next()?
                .ends_with(":80")
                .then_some(80)
        });
        let raw_port = match (url_port, callback_port) {
            (Some(a), Some(b)) if a != b => {
                return Err(format!(
                    "`callbackUrl` says port {a} and `callbackPort` says {b}"
                ));
            }
            (Some(p), _) | (None, Some(p)) => p,
            (None, None) => {
                return Err(
                    "`callbackUrl` must name its port, or give `callbackPort`"
                        .into(),
                );
            }
        };
        let port = NonZeroU16::new(raw_port).ok_or_else(|| {
            "`callbackUrl` port must be a port, 1 to 65535".to_owned()
        })?;
        Ok(Self {
            ip,
            port: Some(port),
            host,
            path: url.path().to_owned(),
            explicit_url: true,
        })
    }

    pub fn with_port(port: NonZeroU16) -> Self {
        Self {
            port: Some(port),
            ..Self::default()
        }
    }

    pub fn ip(&self) -> IpAddr {
        self.ip
    }

    pub fn port(&self) -> u16 {
        self.port.map_or(0, NonZeroU16::get)
    }

    pub fn host(&self) -> &str {
        &self.host
    }

    pub fn path(&self) -> &str {
        &self.path
    }

    pub fn redirect_uri(&self, port: u16) -> String {
        format!("http://{}:{port}{}", self.host, self.path)
    }

    pub fn explicit_url(&self) -> Option<String> {
        self.explicit_url.then(|| self.redirect_uri(self.port()))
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

#[cfg(feature = "host")]
pub type OpenStream =
    BoxFuture<'static, std::io::Result<Box<dyn ServerStream>>>;

/// Opens a new stream to a server, once per connection.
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
            let fut = open();
            Box::pin(async move {
                fut.await.map(|s| Box::new(s) as Box<dyn ServerStream>)
            })
        }))
    }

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
    #[cfg(feature = "host")]
    Stream(Dial),
}

impl fmt::Debug for Transport {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Stdio(s) => f.debug_tuple("Stdio").field(s).finish(),
            Self::Http(h) => f.debug_tuple("Http").field(h).finish(),
            #[cfg(feature = "host")]
            Self::Stream(_) => f.write_str("Stream"),
        }
    }
}

/// One `mcpServers` entry, validated.
#[derive(Debug, Clone, PartialEq)]
pub struct ServerConfig {
    pub name: String,
    pub transport: Transport,
    pub exposure: Exposure,
    pub tool_exposure: Vec<(String, Exposure)>,
    pub description: Option<String>,
    pub enabled: bool,
    pub timeout: f64,
}

impl ServerConfig {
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

    pub fn exposure_of(&self, tool: &str) -> Exposure {
        exposure_of(&self.tool_exposure, self.exposure, tool)
    }

    pub fn may_have_direct(&self) -> bool {
        self.exposure == Exposure::Direct
            || self
                .tool_exposure
                .iter()
                .any(|(_, e)| *e == Exposure::Direct)
    }

    pub fn per_repo(&self) -> bool {
        match &self.transport {
            Transport::Stdio(StdioConfig { cwd: Some(cwd), .. }) => {
                !cwd.starts_with('~') && Path::new(cwd).is_relative()
            }
            _ => false,
        }
    }

    pub fn timeout(&self) -> Duration {
        Duration::from_secs_f64(self.timeout)
    }

    pub fn namespace(&self) -> String {
        crate::names::namespace(&self.name)
    }

    /// The entry as the format writes it, defaults left out; `None` for
    /// a [`Transport::Stream`] server.
    pub fn to_entry(&self) -> Option<Value> {
        let transport = match &self.transport {
            Transport::Stdio(s) => WireTransport::Stdio {
                command: &s.command,
                args: (!s.args.is_empty()).then_some(s.args.as_slice()),
                env: (!s.env.is_empty()).then_some(s.env.as_slice()),
                cwd: s.cwd.as_deref(),
            },
            Transport::Http(h) => {
                let headers = h.headers();
                WireTransport::Http {
                    url: &h.url,
                    headers: (!headers.is_empty()).then_some(headers),
                    oauth: h.oauth().map(WireOAuth::from),
                }
            }
            #[cfg(feature = "host")]
            Transport::Stream(_) => return None,
        };
        let wire = WireEntryOut {
            transport,
            exposure: (self.exposure != Exposure::Direct)
                .then_some(self.exposure),
            tool_exposure: (!self.tool_exposure.is_empty())
                .then_some(self.tool_exposure.as_slice()),
            description: self.description.as_deref(),
            enabled: (!self.enabled).then_some(false),
            timeout: (self.timeout != DEFAULT_TIMEOUT_SECS)
                .then_some(self.timeout),
        };
        serde_json::to_value(wire).ok()
    }
}

/// Preserves key order when deserializing `Option<Vec<(String, V)>>`
/// from a JSON object.
mod opt_pairs {
    use std::fmt;

    use serde::{
        Deserialize,
        Deserializer,
        de::{MapAccess, Visitor},
    };

    pub fn deserialize<'de, D: Deserializer<'de>, V: Deserialize<'de>>(
        deserializer: D,
    ) -> Result<Option<Vec<(String, V)>>, D::Error> {
        struct OptMap<V>(std::marker::PhantomData<V>);
        impl<'de, V: Deserialize<'de>> Visitor<'de> for OptMap<V> {
            type Value = Option<Vec<(String, V)>>;
            fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                f.write_str("an object or null")
            }
            fn visit_none<E>(self) -> Result<Self::Value, E> {
                Ok(None)
            }
            fn visit_unit<E>(self) -> Result<Self::Value, E> {
                Ok(None)
            }
            fn visit_some<D: Deserializer<'de>>(
                self,
                d: D,
            ) -> Result<Self::Value, D::Error> {
                d.deserialize_map(self)
            }
            fn visit_map<A: MapAccess<'de>>(
                self,
                mut map: A,
            ) -> Result<Self::Value, A::Error> {
                let mut pairs = Vec::new();
                while let Some(pair) = map.next_entry()? {
                    pairs.push(pair);
                }
                Ok(Some(pairs))
            }
        }
        deserializer.deserialize_option(OptMap(std::marker::PhantomData))
    }
}

#[derive(Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct WireOAuth {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    client_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    client_secret: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    client_name: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    callback_url: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    callback_port: Option<Value>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    scope: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    auth_server_metadata_url: Option<String>,
}

impl From<&OAuthConfig> for WireOAuth {
    fn from(o: &OAuthConfig) -> Self {
        let (callback_url, callback_port) = match o.callback.explicit_url() {
            Some(url) => (Some(url), None),
            None => (None, o.callback.port.map(|p| json!(p.get()))),
        };
        Self {
            client_id: o.client_id.clone(),
            client_secret: o.client_secret.clone(),
            client_name: o.client_name.clone(),
            callback_url,
            callback_port,
            scope: o.scope.clone(),
            auth_server_metadata_url: o.auth_server_metadata_url.clone(),
        }
    }
}

impl WireOAuth {
    fn into_config(self) -> Result<OAuthConfig, String> {
        let callback_port = match self.callback_port {
            None | Some(Value::Null) => None,
            Some(v) => match v.as_u64() {
                Some(p @ 1..=65535) => Some(p as u16),
                _ => {
                    return Err(
                        "`oauth.callbackPort` must be a port, 1 to 65535"
                            .into(),
                    );
                }
            },
        };
        let client_id = non_empty(self.client_id);
        let client_secret = non_empty(self.client_secret);
        if client_id.is_none() && client_secret.is_some() {
            return Err("`oauth.clientSecret` needs `oauth.clientId`".into());
        }
        let client_name = client_id
            .is_none()
            .then(|| non_empty(self.client_name))
            .flatten();
        let callback_url = non_empty(self.callback_url);
        let callback =
            LoopbackCallback::parse(callback_url.as_deref(), callback_port)
                .map_err(|e| format!("`oauth`: {e}"))?;
        let auth_server_metadata_url = non_empty(self.auth_server_metadata_url);
        if let Some(u) = &auth_server_metadata_url {
            validate_http_url(u)
                .map_err(|m| format!("`oauth.authServerMetadataUrl` {m}"))?;
        }
        Ok(OAuthConfig {
            client_id,
            client_secret,
            client_name,
            callback,
            scope: non_empty(self.scope),
            auth_server_metadata_url,
        })
    }
}

/// Typed serialization-only transport representation so mixed stdio+HTTP
/// fields cannot be emitted.
#[derive(Serialize)]
#[serde(untagged)]
enum WireTransport<'a> {
    Stdio {
        command: &'a str,
        #[serde(skip_serializing_if = "Option::is_none")]
        args: Option<&'a [String]>,
        #[serde(
            skip_serializing_if = "Option::is_none",
            with = "opt_pairs_ref"
        )]
        env: Option<&'a [(String, String)]>,
        #[serde(skip_serializing_if = "Option::is_none")]
        cwd: Option<&'a str>,
    },
    Http {
        url: &'a str,
        #[serde(
            skip_serializing_if = "Option::is_none",
            with = "opt_pairs_ref"
        )]
        headers: Option<&'a [(String, String)]>,
        #[serde(skip_serializing_if = "Option::is_none")]
        oauth: Option<WireOAuth>,
    },
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct WireEntryOut<'a> {
    #[serde(flatten)]
    transport: WireTransport<'a>,
    #[serde(skip_serializing_if = "Option::is_none")]
    exposure: Option<Exposure>,
    #[serde(skip_serializing_if = "Option::is_none", with = "opt_pairs_ref")]
    tool_exposure: Option<&'a [(String, Exposure)]>,
    #[serde(skip_serializing_if = "Option::is_none")]
    description: Option<&'a str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    enabled: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    timeout: Option<f64>,
}

mod opt_pairs_ref {
    use serde::{Serialize, Serializer};

    pub fn serialize<S: Serializer, V: Serialize>(
        value: &Option<&[(String, V)]>,
        serializer: S,
    ) -> Result<S::Ok, S::Error> {
        match value {
            Some(pairs) => {
                serializer.collect_map(pairs.iter().map(|(k, v)| (k, v)))
            }
            None => serializer.serialize_none(),
        }
    }
}

#[derive(Default, Deserialize)]
#[serde(rename_all = "camelCase")]
struct WireEntry {
    #[serde(rename = "type", default, skip_serializing_if = "Option::is_none")]
    kind: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    command: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    args: Option<Vec<String>>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        with = "opt_pairs"
    )]
    env: Option<Vec<(String, String)>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    cwd: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    url: Option<String>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        with = "opt_pairs"
    )]
    headers: Option<Vec<(String, String)>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    oauth: Option<WireOAuth>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    exposure: Option<Exposure>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        with = "opt_pairs"
    )]
    tool_exposure: Option<Vec<(String, Exposure)>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    description: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    enabled: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    timeout: Option<f64>,
}

/// The exposure of `tool` under `rules`: an exact name wins, then the
/// first pattern with a `*` that matches, in order, then `default`.
pub fn exposure_of(
    rules: &[(String, Exposure)],
    default: Exposure,
    tool: &str,
) -> Exposure {
    if let Some((_, e)) = rules.iter().find(|(k, _)| k == tool) {
        return *e;
    }
    rules
        .iter()
        .find(|(k, _)| k.contains('*') && glob_matches(k, tool))
        .map_or(default, |(_, e)| *e)
}

/// Whether `pattern`, where `*` stands for any run of characters, matches `text`.
pub fn glob_matches(pattern: &str, text: &str) -> bool {
    let mut parts = pattern.split('*');
    let Some(mut rest) = text.strip_prefix(parts.next().unwrap_or_default())
    else {
        return false;
    };
    let parts: Vec<&str> = parts.collect();
    let Some((last, middle)) = parts.split_last() else {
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
#[derive(
    Debug,
    Default,
    Clone,
    Copy,
    PartialEq,
    Eq,
    Hash,
    PartialOrd,
    Ord,
    Serialize,
    Deserialize,
)]
#[serde(rename_all = "snake_case")]
pub enum Origin {
    #[default]
    User,
    Settings,
}

impl fmt::Display for Origin {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::User => "user file",
            Self::Settings => "settings",
        })
    }
}

/// An entry or a file that was skipped, and why.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ConfigError {
    pub origin: Option<Origin>,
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

    fn clash(origin: Origin, name: &str, other: &str, ns: &str) -> Self {
        Self {
            origin: Some(origin),
            server: Some(name.to_owned()),
            message: format!(
                "clashes with server `{other}`: names that differ only in `-` \
                 and `_` share the namespace `{ns}`"
            ),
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
        && name
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-')
}

/// A set of servers: one file's, or the settings'.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct McpConfig {
    pub servers: Vec<ServerConfig>,
}

impl McpConfig {
    pub fn parse(text: &str) -> (Self, Vec<ConfigError>) {
        match serde_json::from_str::<Value>(text) {
            Ok(value) => Self::from_value(&value),
            Err(e) => (
                Self::default(),
                vec![ConfigError::file(format!("not valid JSON: {e}"))],
            ),
        }
    }

    pub fn from_value(value: &Value) -> (Self, Vec<ConfigError>) {
        let Some(object) = value.as_object() else {
            return (
                Self::default(),
                vec![ConfigError::file("the file must hold a JSON object")],
            );
        };
        let servers = match object.get("mcpServers") {
            None | Some(Value::Null) => return (Self::default(), Vec::new()),
            Some(Value::Object(servers)) => servers,
            Some(_) => {
                return (
                    Self::default(),
                    vec![ConfigError::file("`mcpServers` must be an object")],
                );
            }
        };
        let (mut config, mut errors) = (Self::default(), Vec::new());
        for (name, entry) in servers {
            match parse_entry(name, entry) {
                Ok(server) => config.servers.push(server),
                Err(msg) => errors.push(ConfigError::server(name, msg)),
            }
        }
        (config, errors)
    }

    pub fn to_value(&self) -> Value {
        let servers: Map<String, Value> = self
            .servers
            .iter()
            .filter_map(|s| Some((s.name.clone(), s.to_entry()?)))
            .collect();
        json!({ "mcpServers": servers })
    }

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
    let Some(obj) = entry.as_object() else {
        return Err("the entry must be an object".into());
    };
    if let Some(v) = obj.get("oauth")
        && !v.is_null()
        && !v.is_object()
    {
        return Err("`oauth` must be an object".into());
    }
    let wire: WireEntry =
        serde_json::from_value(entry.clone()).map_err(|e| {
            e.to_string()
                .replace("expected a string", "must be a string")
        })?;
    let has_command = obj.contains_key("command");
    let has_url = obj.contains_key("url");
    let is_stdio = match wire.kind.as_deref() {
        Some("sse") => return Err(SSE_REFUSED.into()),
        Some("stdio") => true,
        Some("http" | "streamable-http") => false,
        Some(other) => {
            return Err(format!(
                "unknown `type` `{other}`; use `stdio`, `http` or \
                 `streamable-http`"
            ));
        }
        None => match (has_command, has_url) {
            (true, true) => {
                return Err("give either `command` or `url`, not both".into());
            }
            (true, false) => true,
            (false, true) => false,
            (false, false) => {
                return Err("give `command` for a stdio server or `url` for \
                     an HTTP one"
                    .into());
            }
        },
    };
    let transport = if is_stdio {
        if has_url {
            return Err("a stdio server takes `command`, not `url`".into());
        }
        let command = wire
            .command
            .filter(|c| !c.trim().is_empty())
            .ok_or("`command` must be a non-empty string")?;
        Transport::Stdio(StdioConfig {
            command,
            args: wire.args.unwrap_or_default(),
            env: wire.env.unwrap_or_default(),
            cwd: wire.cwd,
        })
    } else {
        if has_command {
            return Err("an HTTP server takes `url`, not `command`".into());
        }
        let url = wire.url.ok_or("`url` must be a string")?;
        let lower = url.to_ascii_lowercase();
        let rest = lower
            .strip_prefix("https://")
            .or_else(|| lower.strip_prefix("http://"));
        if rest.is_none_or(str::is_empty) {
            return Err("`url` must be an http or https URL".into());
        }
        let oauth = wire.oauth.map(WireOAuth::into_config).transpose()?;
        Transport::Http(HttpConfig::from_parts(
            url,
            wire.headers.unwrap_or_default(),
            oauth,
        )?)
    };
    let timeout = match wire.timeout {
        None => DEFAULT_TIMEOUT_SECS,
        Some(secs) if secs > 0.0 && secs.is_finite() && secs <= 1e9 => secs,
        Some(_) => {
            return Err("`timeout` must be a positive number of seconds".into());
        }
    };
    Ok(ServerConfig {
        name: name.to_owned(),
        transport,
        exposure: wire.exposure.unwrap_or(Exposure::Direct),
        tool_exposure: wire.tool_exposure.unwrap_or_default(),
        description: wire.description,
        enabled: wire.enabled.unwrap_or(true),
        timeout,
    })
}

/// Servers merged from every place they come from, in order, a later
/// entry replacing an earlier one of the same name in its place.
pub fn merge(
    layers: &[(Origin, &McpConfig)],
) -> (Vec<(Origin, ServerConfig)>, Vec<ConfigError>) {
    let mut merged: Vec<(Origin, ServerConfig)> = Vec::new();
    for (origin, config) in layers {
        for server in &config.servers {
            match merged.iter().position(|(_, k)| k.name == server.name) {
                Some(at) => merged[at] = (*origin, server.clone()),
                None => merged.push((*origin, server.clone())),
            }
        }
    }
    let (mut kept, mut errors) = (Vec::new(), Vec::new());
    for (origin, server) in merged {
        let ns = server.namespace();
        match kept
            .iter()
            .find(|(_, o): &&(Origin, ServerConfig)| o.namespace() == ns)
        {
            Some((_, other)) => {
                errors.push(ConfigError::clash(
                    origin,
                    &server.name,
                    &other.name,
                    &ns,
                ));
            }
            None => kept.push((origin, server)),
        }
    }
    (kept, errors)
}

/// The plugin's settings, which heiko-ui's page edits.
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
pub struct Settings {
    #[serde(
        rename = "mcpServers",
        default,
        skip_serializing_if = "Map::is_empty"
    )]
    pub servers: Map<String, Value>,
    #[serde(
        rename = "disabledServers",
        default,
        skip_serializing_if = "BTreeSet::is_empty"
    )]
    pub disabled: BTreeSet<String>,
}

impl Settings {
    pub fn config(&self) -> (McpConfig, Vec<ConfigError>) {
        McpConfig::from_value(&json!({ "mcpServers": self.servers }))
    }
}

/// Why a server is off.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Off {
    Entry,
    Everywhere,
}

/// The server list after merging configuration and applying switches.
#[derive(Debug, Clone, Default)]
pub struct Sources {
    pub servers: Vec<(Origin, ServerConfig)>,
    pub errors: Vec<ConfigError>,
    pub off: BTreeMap<String, Off>,
}

impl Sources {
    #[cfg(feature = "host")]
    pub(crate) fn includes(
        &self,
        origin: Origin,
        config: &ServerConfig,
    ) -> bool {
        config.enabled
            && self
                .servers
                .iter()
                .any(|(source, s)| *source == origin && s == config)
    }

    /// Read only user-managed configuration. Checkout paths are inputs
    /// to command launchers and never to server discovery.
    fn read(user: Read, settings: &Settings) -> Self {
        let (config, mut errors) = settings.config();
        for error in &mut errors {
            error.origin = Some(Origin::Settings);
        }
        let mut all_errors = user.errors;
        all_errors.append(&mut errors);
        let (servers, merge_errors) = merge(&[
            (Origin::User, &user.config.unwrap_or_default()),
            (Origin::Settings, &config),
        ]);
        all_errors.extend(merge_errors);
        Self {
            servers,
            errors: all_errors,
            off: BTreeMap::new(),
        }
    }

    pub fn resolve(
        user: Read,
        settings: &Settings,
        added: &[ServerConfig],
    ) -> Self {
        let mut result = Self::read(user, settings);
        for server in added {
            result.add(server.clone());
        }
        for (_, server) in &mut result.servers {
            let reason = if !server.enabled {
                Off::Entry
            } else if settings.disabled.contains(&server.name) {
                Off::Everywhere
            } else {
                continue;
            };
            result.off.insert(server.name.clone(), reason);
            server.enabled = false;
        }
        result
    }

    fn add(&mut self, server: ServerConfig) {
        let ns = server.namespace();
        if let Some((_, other)) = self
            .servers
            .iter()
            .find(|(_, o)| o.name != server.name && o.namespace() == ns)
        {
            self.errors.push(ConfigError::clash(
                Origin::Settings,
                &server.name,
                &other.name,
                &ns,
            ));
            return;
        }
        match self.servers.iter().position(|(_, s)| s.name == server.name) {
            Some(at) => self.servers[at] = (Origin::Settings, server),
            None => self.servers.push((Origin::Settings, server)),
        }
    }
}

/// A file of servers as read: its servers, when it exists, and what was wrong.
#[derive(Debug, Clone, Default)]
pub struct Read {
    pub config: Option<McpConfig>,
    pub errors: Vec<ConfigError>,
}

impl Read {
    pub fn from_result(
        path: &Path,
        origin: Origin,
        result: std::io::Result<String>,
    ) -> Self {
        let text = match result {
            Ok(text) => text,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                return Self::default();
            }
            Err(e) => {
                return Self {
                    config: None,
                    errors: vec![ConfigError {
                        origin: Some(origin),
                        server: None,
                        message: format!("cannot read {}: {e}", path.display()),
                    }],
                };
            }
        };
        let (config, mut errors) = McpConfig::parse(&text);
        for error in &mut errors {
            error.origin = Some(origin);
        }
        Self {
            config: Some(config),
            errors,
        }
    }

    pub fn file(path: &Path, origin: Origin) -> Self {
        Self::from_result(path, origin, std::fs::read_to_string(path))
    }

    pub fn user(user_dir: Option<&Path>) -> Self {
        user_dir.map_or_else(Self::default, |dir| {
            Self::file(&dir.join(USER_FILE), Origin::User)
        })
    }
}

/// Looks a variable up in heiko's environment.
pub type EnvLookup = Arc<dyn Fn(&str) -> Option<String> + Send + Sync>;

pub fn process_env() -> EnvLookup {
    Arc::new(|name| std::env::var(name).ok())
}

/// Replaces each `${NAME}` with the variable's value.
pub fn expand_vars(
    text: &str,
    lookup: &dyn Fn(&str) -> Option<String>,
) -> Result<String, String> {
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(at) = rest.find("${") {
        out.push_str(&rest[..at]);
        let after = &rest[at + 2..];
        let len = after
            .bytes()
            .take_while(|b| b.is_ascii_alphanumeric() || *b == b'_')
            .count();
        let name = &after[..len];
        if !name.is_empty()
            && !name.as_bytes()[0].is_ascii_digit()
            && after[len..].starts_with('}')
        {
            out.push_str(&lookup(name).ok_or_else(|| name.to_owned())?);
            rest = &after[len + 1..];
        } else {
            out.push_str("${");
            rest = after;
        }
    }
    out.push_str(rest);
    Ok(out)
}

/// `~/` at the start of `text` becomes `home/`; `~` alone becomes `home`.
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
    ::hex::encode(bytes)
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

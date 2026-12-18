//! Reusable OAuth 2.0 browser-sign-in primitives shared across model
//! providers and MCP servers: PKCE S256 generation, cryptographic random
//! tokens, state-aware callback query validation, and a loopback HTTP callback
//! listener.

use std::{fmt, io, net::SocketAddr};

use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD};
use sha2::{Digest, Sha256};
use statig::{
    Outcome::{self, Handled, Transition},
    blocking::{IntoStateMachineExt as _, StateMachine},
    state_machine,
};
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::TcpListener,
};
use url::Url;

/// Clock-skew leeway accepted when validating OIDC ID-token `exp` claims.
pub const ID_TOKEN_LEEWAY_SECS: u64 = 60;

/// Expected OIDC ID-token claims.
#[derive(Debug, Clone)]
pub struct IdTokenExpected<'a> {
    pub issuers: &'a [&'a str],
    pub client_id: &'a str,
    pub nonce: Option<&'a str>,
    /// Current Unix timestamp in seconds.
    pub now_secs: u64,
}

/// Validated identity extracted from an OIDC ID token.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct IdTokenIdentity {
    pub subject: String,
    pub email: Option<String>,
}

/// Failure modes for OIDC ID-token claim validation.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum IdTokenClaimError {
    Malformed(String),
    Issuer(Option<String>),
    Audience,
    Expired,
    Nonce,
    Subject,
}

/// Decodes the base64url JSON payload (middle segment) of a JWT without
/// verifying its signature (for tokens received directly from a TLS token
/// endpoint or after separate JWKS verification).
pub fn decode_jwt_payload(
    token: &str,
) -> Result<serde_json::Value, IdTokenClaimError> {
    let payload_b64 = token.split('.').nth(1).ok_or_else(|| {
        IdTokenClaimError::Malformed("malformed JWT structure".into())
    })?;
    let bytes = URL_SAFE_NO_PAD.decode(payload_b64).map_err(|e| {
        IdTokenClaimError::Malformed(format!("bad payload base64: {e}"))
    })?;
    let claims: serde_json::Value = serde_json::from_slice(&bytes)
        .map_err(|e| IdTokenClaimError::Malformed(format!("bad JSON: {e}")))?;
    if !claims.is_object() {
        return Err(IdTokenClaimError::Malformed(
            "JWT payload is not a JSON object".into(),
        ));
    }
    Ok(claims)
}

/// Validates standard OIDC ID-token claims (`iss`, `aud`/`azp`, `exp`,
/// optional `nonce`, `sub`, optional `email`) in fixed order.
pub fn validate_id_token_claims(
    claims: &serde_json::Value,
    expected: &IdTokenExpected<'_>,
) -> Result<IdTokenIdentity, IdTokenClaimError> {
    use serde_json::Value;
    let text = |name: &str| claims.get(name).and_then(Value::as_str);
    let iss = text("iss");
    if !iss.is_some_and(|actual| expected.issuers.contains(&actual)) {
        return Err(IdTokenClaimError::Issuer(iss.map(str::to_owned)));
    }
    let audience_ok = match claims.get("aud") {
        Some(Value::String(aud)) => aud == expected.client_id,
        Some(Value::Array(auds)) => {
            auds.iter()
                .any(|aud| aud.as_str() == Some(expected.client_id))
                && (auds.len() == 1 || text("azp") == Some(expected.client_id))
        }
        _ => false,
    };
    if !audience_ok {
        return Err(IdTokenClaimError::Audience);
    }
    match claims.get("exp").and_then(Value::as_u64) {
        Some(exp)
            if exp
                .checked_add(ID_TOKEN_LEEWAY_SECS)
                .is_none_or(|end| end > expected.now_secs) => {}
        _ => return Err(IdTokenClaimError::Expired),
    }
    if let Some(nonce) = expected.nonce
        && text("nonce") != Some(nonce)
    {
        return Err(IdTokenClaimError::Nonce);
    }
    let subject = text("sub")
        .filter(|sub| !sub.trim().is_empty())
        .ok_or(IdTokenClaimError::Subject)?;
    Ok(IdTokenIdentity {
        subject: subject.to_owned(),
        email: text("email")
            .filter(|email| !email.trim().is_empty())
            .map(str::to_owned),
    })
}

/// Cryptographically random bytes from the OS CSPRNG.
pub fn random_bytes<const N: usize>() -> [u8; N] {
    let mut bytes = [0u8; N];
    getrandom::fill(&mut bytes).expect("OS CSPRNG");
    bytes
}

/// URL-safe base64 (no padding) token of `N` random bytes.
pub fn random_token<const N: usize>() -> String {
    URL_SAFE_NO_PAD.encode(random_bytes::<N>())
}

/// PKCE's S256 challenge of `verifier` (RFC 7636 §4.2):
/// `BASE64URL(SHA256(verifier))`, unpadded.
pub fn pkce_challenge(verifier: &str) -> String {
    URL_SAFE_NO_PAD.encode(Sha256::digest(verifier.as_bytes()))
}

/// Whether `verifier` is a PKCE code verifier (RFC 7636 §4.1): 43 to 128
/// unreserved characters, `[A-Za-z0-9-._~]`.
pub fn valid_verifier(verifier: &str) -> bool {
    (43..=128).contains(&verifier.len())
        && verifier.bytes().all(|byte| {
            byte.is_ascii_alphanumeric()
                || matches!(byte, b'-' | b'.' | b'_' | b'~')
        })
}

/// A PKCE verifier and its RFC 7636 S256 challenge.
#[derive(Clone, PartialEq, Eq)]
pub struct Pkce {
    pub verifier: String,
    pub challenge: String,
}

impl fmt::Debug for Pkce {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Pkce")
            .field("challenge", &self.challenge)
            .finish_non_exhaustive()
    }
}

impl Pkce {
    pub fn new() -> Self {
        Self::from_verifier(random_token::<32>())
    }

    pub fn from_verifier(verifier: String) -> Self {
        let challenge = pkce_challenge(&verifier);
        Self {
            verifier,
            challenge,
        }
    }
}

impl Default for Pkce {
    fn default() -> Self {
        Self::new()
    }
}

/// Loopback OAuth redirect URI: `http://127.0.0.1:<port><path>` (never
/// `localhost`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RedirectUri {
    pub port: u16,
    pub path: &'static str,
}

impl RedirectUri {
    pub const fn new(port: u16, path: &'static str) -> Self {
        Self { port, path }
    }
}

impl fmt::Display for RedirectUri {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "http://127.0.0.1:{}{}", self.port, self.path)
    }
}

/// What a valid OAuth callback query gave.
#[derive(Clone, PartialEq, Eq)]
pub struct Callback {
    pub code: String,
    /// The authorization server's `iss` (RFC 9207), when it sent one.
    pub issuer: Option<String>,
    /// Issued `client_id`, when returned on dynamic registration.
    pub client_id: Option<String>,
    /// Granted `scope`, when returned on the callback.
    pub scope: Option<String>,
}

impl fmt::Debug for Callback {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        // The code is a credential until it is exchanged.
        f.debug_struct("Callback")
            .field("issuer", &self.issuer)
            .field("client_id", &self.client_id)
            .field("scope", &self.scope)
            .finish_non_exhaustive()
    }
}

/// Why a request to an OAuth callback is not a valid answer for this sign-in.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CallbackError {
    /// Not the callback's path.
    WrongPath,
    /// Its `state` is missing, duplicated, or not this attempt's: not an
    /// answer to this sign-in.
    StateMismatch,
    /// A callback query parameter (`code`, `error`, `error_description`,
    /// `iss`, `client_id`, `scope`) was given more than once.
    DuplicateParameter(&'static str),
    /// The authorization server said no: `error` and its description.
    Denied {
        error: String,
        description: Option<String>,
    },
    /// No `code`.
    NoCode,
}

impl fmt::Display for CallbackError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::WrongPath => f.write_str("not the sign-in's callback"),
            Self::StateMismatch => f.write_str(
                "the answer is not for this sign-in: its state does not match",
            ),
            Self::DuplicateParameter(name) => {
                write!(f, "the callback carries duplicate `{name}` parameters")
            }
            Self::Denied {
                error,
                description: Some(description),
            } => write!(f, "the sign-in was refused ({error}): {description}"),
            Self::Denied { error, .. } => {
                write!(f, "the sign-in was refused ({error})")
            }
            Self::NoCode => f.write_str("the answer carries no code"),
        }
    }
}

impl std::error::Error for CallbackError {}

/// Errors returned by OAuth callback validators that distinguish a stray
/// request for another attempt (`StateMismatch`) from a terminal failure of
/// the active attempt.
pub trait CallbackFailure: fmt::Display {
    /// When `true`, [`LoopbackListener`] replies `400 Bad Request` and keeps
    /// listening for the active sign-in attempt's real callback.
    fn is_state_mismatch(&self) -> bool {
        false
    }
}

impl CallbackFailure for CallbackError {
    fn is_state_mismatch(&self) -> bool {
        matches!(self, Self::StateMismatch)
    }
}

impl CallbackFailure for String {}

impl CallbackFailure for &str {}

impl CallbackFailure for crate::chatgpt::ChatGptError {
    fn is_state_mismatch(&self) -> bool {
        matches!(self, Self::StateMismatch)
    }
}

impl CallbackFailure for crate::google::GoogleError {
    fn is_state_mismatch(&self) -> bool {
        matches!(self, Self::StateMismatch)
    }
}

impl CallbackFailure for crate::openrouter::AuthError {}

/// Extracts query key-value pairs from a full redirect URL, an HTTP request
/// target (`/callback?…`), or a bare query string, stripping surrounding
/// whitespace and any `#fragment`.
pub fn query_pairs(returned: &str) -> Vec<(String, String)> {
    let returned = returned.trim();
    let query = if let Ok(url) = Url::parse(returned) {
        url.query().unwrap_or("").to_owned()
    } else if let Some((_, query)) = returned.split_once('?') {
        query.to_owned()
    } else {
        returned.to_owned()
    };
    let query = query.split('#').next().unwrap_or("");
    url::form_urlencoded::parse(query.as_bytes())
        .into_owned()
        .collect()
}

fn unique_param<'a>(
    pairs: &'a [(String, String)],
    name: &'static str,
) -> Result<Option<&'a str>, CallbackError> {
    let mut found = pairs.iter().filter(|(key, _)| key == name);
    match (found.next(), found.next()) {
        (None, _) => Ok(None),
        (Some((_, value)), None) => Ok(Some(value.as_str())),
        (Some(_), Some(_)) => Err(CallbackError::DuplicateParameter(name)),
    }
}

/// Validates parsed query pairs from an OAuth redirect in strict order:
/// 1. `state` (when `expected_state` is `Some`), rejecting missing, mismatched,
///    empty, or duplicate `state` parameters with [`CallbackError::StateMismatch`];
/// 2. duplicate parameter check and OAuth `error` / `error_description`;
/// 3. single non-empty `code` plus optional unique `iss`, `client_id`, `scope`.
pub fn read_callback_pairs(
    pairs: &[(String, String)],
    expected_state: Option<&str>,
) -> Result<Callback, CallbackError> {
    if let Some(state) = expected_state
        && (state.is_empty()
            || !matches!(unique_param(pairs, "state"), Ok(Some(got)) if got == state))
    {
        return Err(CallbackError::StateMismatch);
    }
    let error = unique_param(pairs, "error")?;
    let description = unique_param(pairs, "error_description")?;
    if let Some(error) = error {
        return Err(CallbackError::Denied {
            error: error.to_owned(),
            description: description.map(str::to_owned),
        });
    }
    let code = unique_param(pairs, "code")?
        .filter(|code| !code.is_empty())
        .ok_or(CallbackError::NoCode)?;
    let issuer = unique_param(pairs, "iss")?.map(str::to_owned);
    let client_id = unique_param(pairs, "client_id")?
        .filter(|id| !id.is_empty())
        .map(str::to_owned);
    let scope = unique_param(pairs, "scope")?.map(str::to_owned);
    Ok(Callback {
        code: code.to_owned(),
        issuer,
        client_id,
        scope,
    })
}

/// Parses a full redirect URL (`http://127.0.0.1:.../callback?code=...`) or
/// a relative request target (`/callback?code=...`) into query pairs, returning
/// an error message when the input is empty or not a valid URL.
pub fn parse_redirect_pairs(
    raw: &str,
) -> Result<Vec<(String, String)>, String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Err("empty callback URL".into());
    }
    let parsed = if trimmed.starts_with('/') {
        Url::parse(&format!("http://127.0.0.1{trimmed}"))
    } else {
        Url::parse(trimmed)
            .or_else(|_| Url::parse(&format!("http://127.0.0.1{trimmed}")))
    }
    .map_err(|e| e.to_string())?;
    Ok(parsed.query_pairs().into_owned().collect())
}

/// Checks an HTTP request target against `path` and `state` in order: path,
/// `state` (even on an error), OAuth error, and single `code`.
pub fn read_callback(
    target: &str,
    path: &str,
    state: &str,
) -> Result<Callback, CallbackError> {
    let (at, query) = target.split_once('?').unwrap_or((target, ""));
    if at != path {
        return Err(CallbackError::WrongPath);
    }
    let query = query.split('#').next().unwrap_or("");
    let pairs: Vec<(String, String)> =
        url::form_urlencoded::parse(query.as_bytes())
            .into_owned()
            .collect();
    read_callback_pairs(&pairs, Some(state))
}

/// Loopback TCP listener (`127.0.0.1:<port>`) for OAuth browser redirects.
#[derive(Debug)]
pub struct LoopbackListener {
    listener: TcpListener,
    port: u16,
}

impl LoopbackListener {
    /// Binds `127.0.0.1:preferred_port`, falling back to any free port if
    /// taken.
    pub async fn bind(preferred_port: u16) -> io::Result<Self> {
        match Self::bind_port(preferred_port).await {
            Ok(loopback) => Ok(loopback),
            Err(_) => Self::bind_port(0).await,
        }
    }

    /// Binds `127.0.0.1:port` (`0` for any ephemeral port).
    pub async fn bind_port(port: u16) -> io::Result<Self> {
        Self::bind_addr(SocketAddr::from(([127, 0, 0, 1], port))).await
    }

    /// Binds an explicit loopback `SocketAddr` (`port == 0` for any free port).
    pub async fn bind_addr(addr: SocketAddr) -> io::Result<Self> {
        let listener = TcpListener::bind(addr).await?;
        let port = listener.local_addr()?.port();
        Ok(Self { listener, port })
    }

    pub fn port(&self) -> u16 {
        self.port
    }

    /// Formats `http://127.0.0.1:<port><callback_path>` (never `localhost`).
    pub fn redirect_uri(&self, callback_path: &str) -> String {
        format!("http://127.0.0.1:{}{callback_path}", self.port)
    }

    /// Typed [`RedirectUri`] on this listener's bound port.
    pub fn redirect_uri_for(&self, callback_path: &'static str) -> RedirectUri {
        RedirectUri::new(self.port, callback_path)
    }

    /// Waits for a `GET` on `callback_path`, validates the request target via
    /// `check`, replies to the browser with an HTML status page, and returns
    /// the checked result.
    ///
    /// Non-matching paths (e.g. `/favicon.ico`) receive `404 Not Found` and
    /// callbacks for another attempt ([`CallbackFailure::is_state_mismatch`])
    /// receive `400 Bad Request` while the listener keeps waiting for this
    /// sign-in's real callback.
    pub async fn wait_for_callback<T, E, F>(
        &self,
        callback_path: &str,
        success_page: &str,
        mut check: F,
    ) -> Result<Result<T, E>, io::Error>
    where
        E: CallbackFailure,
        F: FnMut(&str) -> Result<T, E>,
    {
        loop {
            let (mut socket, _) = self.listener.accept().await?;
            let Some(target) = read_target(&mut socket).await else {
                continue;
            };
            let path = target.split('?').next().unwrap_or("");
            if path != callback_path {
                let _ = reply(&mut socket, "404 Not Found", "Not found.").await;
                continue;
            }
            let outcome = check(&target);
            if let Err(error) = &outcome
                && error.is_state_mismatch()
            {
                let _ =
                    reply(&mut socket, "400 Bad Request", &error.to_string())
                        .await;
                continue;
            }
            let (status, page) = match &outcome {
                Ok(_) => ("200 OK", success_page.to_owned()),
                Err(error) => ("400 Bad Request", error.to_string()),
            };
            let _ = reply(&mut socket, status, &page).await;
            return Ok(outcome);
        }
    }
}

/// Configured OAuth loopback endpoint bound to a fixed callback path and
/// browser success page.
#[derive(Debug)]
pub struct Loopback {
    listener: LoopbackListener,
    callback_path: &'static str,
    success_page: &'static str,
}

impl Loopback {
    /// Binds `127.0.0.1:preferred_port`, falling back to any ephemeral port.
    pub async fn bind(
        preferred_port: u16,
        callback_path: &'static str,
        success_page: &'static str,
    ) -> io::Result<Self> {
        Ok(Self {
            listener: LoopbackListener::bind(preferred_port).await?,
            callback_path,
            success_page,
        })
    }

    /// Binds an explicit port (`0` for any ephemeral port).
    pub async fn bind_port(
        port: u16,
        callback_path: &'static str,
        success_page: &'static str,
    ) -> io::Result<Self> {
        Ok(Self {
            listener: LoopbackListener::bind_port(port).await?,
            callback_path,
            success_page,
        })
    }

    pub fn port(&self) -> u16 {
        self.listener.port()
    }

    pub fn redirect_uri(&self) -> RedirectUri {
        self.listener.redirect_uri_for(self.callback_path)
    }

    pub fn redirect_uri_string(&self) -> String {
        self.listener.redirect_uri(self.callback_path)
    }

    pub async fn wait<T, E, F>(&self, check: F) -> io::Result<Result<T, E>>
    where
        E: CallbackFailure,
        F: FnMut(&str) -> Result<T, E>,
    {
        self.listener
            .wait_for_callback(self.callback_path, self.success_page, check)
            .await
    }
}

async fn read_target(socket: &mut tokio::net::TcpStream) -> Option<String> {
    let mut buffer = Vec::new();
    let mut piece = [0; 4096];
    while !buffer.windows(4).any(|w| w == b"\r\n\r\n") && buffer.len() < 16384 {
        let read = socket.read(&mut piece).await.ok()?;
        if read == 0 {
            break;
        }
        buffer.extend_from_slice(&piece[..read]);
    }
    let line = buffer.split(|&b| b == b'\n').next()?;
    let line = String::from_utf8_lossy(line);
    let mut parts = line.split_whitespace();
    (parts.next()? == "GET").then_some(())?;
    parts.next().map(str::to_owned)
}

async fn reply(
    socket: &mut tokio::net::TcpStream,
    status: &str,
    page: &str,
) -> io::Result<()> {
    let escaped = page
        .replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;");
    let body = format!(
        "<!doctype html><meta charset=utf-8><title>heiko</title><p>{escaped}</p>"
    );
    let response = format!(
        "HTTP/1.1 {status}\r\nContent-Type: text/html; charset=utf-8\r\n\
         Content-Length: {}\r\nConnection: close\r\n\r\n{body}",
        body.len()
    );
    socket.write_all(response.as_bytes()).await?;
    socket.shutdown().await
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum SignInEvent {
    Begin,
    Finish(u64),
    Clear,
}

#[derive(Default)]
struct SignInFsm {
    attempts: u64,
}

#[state_machine(
    initial = "State::idle()",
    state(derive(Debug, Clone, Copy, PartialEq, Eq))
)]
impl SignInFsm {
    #[state]
    fn idle(
        &mut self,
        context: &mut bool,
        event: &SignInEvent,
    ) -> Outcome<State> {
        match event {
            SignInEvent::Begin => {
                self.attempts += 1;
                *context = true;
                Transition(State::waiting(self.attempts))
            }
            SignInEvent::Finish(_) | SignInEvent::Clear => Handled,
        }
    }

    #[state]
    fn waiting(
        &mut self,
        attempt: &u64,
        context: &mut bool,
        event: &SignInEvent,
    ) -> Outcome<State> {
        match event {
            SignInEvent::Begin => {
                self.attempts += 1;
                *context = true;
                Transition(State::waiting(self.attempts))
            }
            SignInEvent::Finish(id) if id == attempt => {
                *context = true;
                Transition(State::idle())
            }
            SignInEvent::Finish(_) => Handled,
            SignInEvent::Clear => {
                *context = true;
                Transition(State::idle())
            }
        }
    }
}

/// Pure sans-IO `statig` state machine tracking in-flight OAuth browser
/// sign-in attempts across providers (`Idle <-> Waiting { attempt }`).
///
/// Each [`Self::begin`] assigns a strictly increasing attempt id and drops any
/// previous in-flight handle (cancelling the superseded attempt). A late
/// [`Self::finish`] for a cancelled or superseded attempt is ignored and
/// returns `false`, guaranteeing stale completions never overwrite newer UI
/// state.
pub struct SignInMachine<S, H = ()> {
    fsm: StateMachine<SignInFsm>,
    state: S,
    handle: Option<H>,
}

impl<S: fmt::Debug, H> fmt::Debug for SignInMachine<S, H> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("SignInMachine")
            .field("fsm", self.fsm.state())
            .field("state", &self.state)
            .finish_non_exhaustive()
    }
}

impl<S: Default, H> Default for SignInMachine<S, H> {
    fn default() -> Self {
        Self::new(S::default())
    }
}

impl<S, H> SignInMachine<S, H> {
    pub fn new(initial: S) -> Self {
        Self {
            fsm: SignInFsm::default().state_machine(),
            state: initial,
            handle: None,
        }
    }

    pub fn state(&self) -> &S {
        &self.state
    }

    pub fn in_flight_attempt(&self) -> Option<u64> {
        match self.fsm.state() {
            State::Waiting { attempt } => Some(*attempt),
            State::Idle {} => None,
        }
    }

    pub fn in_flight_handle_mut(&mut self) -> Option<&mut H> {
        self.handle.as_mut()
    }

    fn step(&mut self, event: SignInEvent) -> bool {
        let mut accepted = false;
        self.fsm.handle_with_context(&event, &mut accepted);
        accepted
    }

    /// Starts a new attempt, dropping any previous in-flight handle.
    pub fn begin(&mut self, waiting: S, handle: H) -> u64 {
        let accepted = self.step(SignInEvent::Begin);
        debug_assert!(accepted);
        self.handle = Some(handle);
        self.state = waiting;
        self.in_flight_attempt()
            .expect("Begin always enters Waiting")
    }

    /// Commits `next` only if `attempt` is still the active in-flight attempt.
    pub fn finish(&mut self, attempt: u64, next: S) -> bool {
        if self.step(SignInEvent::Finish(attempt)) {
            self.handle = None;
            self.state = next;
            true
        } else {
            false
        }
    }

    /// Cancels any in-flight attempt and transitions to `idle`.
    pub fn cancel(&mut self, idle: S) {
        self.reset(idle);
    }

    /// Drops any in-flight attempt and replaces the state (e.g. sign-out,
    /// account switch, or pre-browser failure).
    pub fn reset(&mut self, next: S) {
        self.step(SignInEvent::Clear);
        self.handle = None;
        self.state = next;
    }
}

#[cfg(test)]
#[allow(
    clippy::disallowed_methods,
    reason = "a test is a synchronous entry point (ADR 0028)"
)]
mod tests {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};

    use super::*;

    #[test]
    fn pkce_challenge_matches_rfc_7636() {
        let pkce = Pkce::from_verifier(
            "dBjftJeZ4CVP-mB92K27uhbUJU1p1r_wW1gFWFOEjXk".into(),
        );
        assert_eq!(
            pkce.challenge,
            "E9Melhoa2OwvFrEMTJguCHaoeK1t8URWbuGJSstw-cM"
        );
    }

    async fn http_get(port: u16, target: &str) -> String {
        let mut stream = tokio::net::TcpStream::connect(("127.0.0.1", port))
            .await
            .unwrap();
        let req = format!("GET {target} HTTP/1.1\r\nHost: 127.0.0.1\r\n\r\n");
        stream.write_all(req.as_bytes()).await.unwrap();
        let mut resp = String::new();
        stream.read_to_string(&mut resp).await.unwrap();
        resp
    }

    #[tokio::test]
    async fn loopback_ignores_other_paths_and_returns_callback() {
        let loopback = LoopbackListener::bind_port(0).await.unwrap();
        let port = loopback.port();
        assert_eq!(
            loopback.redirect_uri("/oauth/cb"),
            format!("http://127.0.0.1:{port}/oauth/cb")
        );

        let client = tokio::spawn(async move {
            // Unrelated path gets 404 and listener stays alive.
            let resp1 = http_get(port, "/favicon.ico").await;
            assert!(resp1.starts_with("HTTP/1.1 404 Not Found"));

            // Real callback gets 200 OK.
            let resp2 = http_get(port, "/oauth/cb?code=abc").await;
            assert!(resp2.starts_with("HTTP/1.1 200 OK"));
            assert!(resp2.contains("Signed in."));
        });

        let got = loopback
            .wait_for_callback("/oauth/cb", "Signed in.", |target| {
                Ok::<_, String>(target.to_owned())
            })
            .await
            .unwrap()
            .unwrap();
        client.await.unwrap();
        assert_eq!(got, "/oauth/cb?code=abc");
    }

    #[test]
    fn read_callback_rejects_duplicate_query_parameters() {
        assert_eq!(
            read_callback("/cb?state=s1&state=s1&code=c1", "/cb", "s1"),
            Err(CallbackError::StateMismatch)
        );
        assert_eq!(
            read_callback("/cb?state=s1&code=c1&code=c2", "/cb", "s1"),
            Err(CallbackError::DuplicateParameter("code"))
        );
        assert_eq!(
            read_callback(
                "/cb?state=s1&error=e1&error=e2&code=c1",
                "/cb",
                "s1",
            ),
            Err(CallbackError::DuplicateParameter("error"))
        );
    }

    #[tokio::test]
    async fn loopback_replies_400_on_state_mismatch_and_keeps_listening() {
        let loopback = LoopbackListener::bind_port(0).await.unwrap();
        let port = loopback.port();

        let client = tokio::spawn(async move {
            // Stray stale-tab callback with mismatched state gets 400 and does
            // not abort the active listener.
            let resp1 = http_get(port, "/oauth/cb?code=stale&state=old").await;
            assert!(resp1.starts_with("HTTP/1.1 400 Bad Request"), "{resp1}");

            // Subsequent valid callback for this attempt succeeds with 200 OK.
            let resp2 =
                http_get(port, "/oauth/cb?code=fresh&state=expected").await;
            assert!(resp2.starts_with("HTTP/1.1 200 OK"), "{resp2}");
        });

        let got = loopback
            .wait_for_callback("/oauth/cb", "Signed in.", |target| {
                read_callback(target, "/oauth/cb", "expected")
            })
            .await
            .unwrap()
            .unwrap();
        client.await.unwrap();
        assert_eq!(got.code, "fresh");
    }
}

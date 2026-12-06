//! Reusable OAuth 2.0 browser-sign-in primitives shared across model
//! providers (ChatGPT, Google, etc.): PKCE S256 generation, cryptographic
//! random tokens, and a loopback HTTP callback listener.

use std::{fmt, io};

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
        let challenge =
            URL_SAFE_NO_PAD.encode(Sha256::digest(verifier.as_bytes()));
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
        let listener = TcpListener::bind(("127.0.0.1", port)).await?;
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

    /// Waits for a `GET` on `callback_path`, validates the request target via
    /// `check`, replies to the browser with an HTML status page, and returns
    /// the checked result. Non-matching paths (e.g. `/favicon.ico`) receive
    /// `404 Not Found` and the listener keeps waiting.
    pub async fn wait_for_callback<T, E, F>(
        &self,
        callback_path: &str,
        success_page: &str,
        mut check: F,
    ) -> Result<Result<T, E>, io::Error>
    where
        E: fmt::Display,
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
            let (status, page) = match &outcome {
                Ok(_) => ("200 OK", success_page.to_owned()),
                Err(error) => ("400 Bad Request", error.to_string()),
            };
            let _ = reply(&mut socket, status, &page).await;
            return Ok(outcome);
        }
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
        self.step(SignInEvent::Clear);
        self.handle = None;
        self.state = idle;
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
            let mut s1 = tokio::net::TcpStream::connect(("127.0.0.1", port))
                .await
                .unwrap();
            s1.write_all(
                b"GET /favicon.ico HTTP/1.1\r\nHost: 127.0.0.1\r\n\r\n",
            )
            .await
            .unwrap();
            let mut resp1 = String::new();
            s1.read_to_string(&mut resp1).await.unwrap();
            assert!(resp1.starts_with("HTTP/1.1 404 Not Found"));

            // Real callback gets 200 OK.
            let mut s2 = tokio::net::TcpStream::connect(("127.0.0.1", port))
                .await
                .unwrap();
            s2.write_all(
                b"GET /oauth/cb?code=abc HTTP/1.1\r\nHost: 127.0.0.1\r\n\r\n",
            )
            .await
            .unwrap();
            let mut resp2 = String::new();
            s2.read_to_string(&mut resp2).await.unwrap();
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
}

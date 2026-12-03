//! The browser half of Google AI Ultra sign-in: authorization URL, loopback
//! listener, and callback validation (including paste-URL fallback).

use std::{fmt, io};

use url::Url;

use super::{GoogleError, SCOPES};
use crate::oauth::LoopbackListener;
pub use crate::oauth::Pkce;

/// The loopback callback path Google redirects to. Only the port may vary.
pub const CALLBACK_PATH: &str = "/oauth2callback";
/// Preferred loopback port (falls back to any ephemeral port if taken).
pub const PREFERRED_PORT: u16 = 8787;

/// `http://127.0.0.1:<port>/oauth2callback`: never `localhost`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RedirectUri {
    pub port: u16,
}

impl fmt::Display for RedirectUri {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "http://127.0.0.1:{}{CALLBACK_PATH}", self.port)
    }
}

/// Parameters for one Google AI Ultra OAuth 2.0 authorization request.
#[derive(Clone, PartialEq, Eq)]
pub struct AuthorizeParams {
    pub client_id: String,
    pub redirect_uri: RedirectUri,
    pub state: String,
    pub nonce: String,
    pub code_challenge: String,
    pub login_hint: Option<String>,
    /// Sends `prompt=consent` when a prior sign-in came back short (missing
    /// the plan scope or refresh token) or when explicitly requested.
    pub ask_consent: bool,
}

impl fmt::Debug for AuthorizeParams {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("AuthorizeParams")
            .field("client_id", &self.client_id)
            .field("redirect_uri", &self.redirect_uri)
            .field("ask_consent", &self.ask_consent)
            .finish_non_exhaustive()
    }
}

impl AuthorizeParams {
    /// Builds the Google authorization URL to open in the system browser.
    pub fn url(&self, authorize_url: &Url) -> Url {
        let mut url = authorize_url.clone();
        {
            let mut query = url.query_pairs_mut();
            query
                .append_pair("response_type", "code")
                .append_pair("client_id", &self.client_id)
                .append_pair("redirect_uri", &self.redirect_uri.to_string())
                .append_pair("scope", SCOPES)
                .append_pair("access_type", "offline")
                .append_pair("include_granted_scopes", "true")
                .append_pair("state", &self.state)
                .append_pair("nonce", &self.nonce)
                .append_pair("code_challenge", &self.code_challenge)
                .append_pair("code_challenge_method", "S256");
            if let Some(hint) = &self.login_hint {
                query.append_pair("login_hint", hint);
            }
            if self.ask_consent {
                query.append_pair("prompt", "consent");
            }
        }
        url
    }
}

/// One in-flight Google sign-in attempt.
#[derive(Clone)]
pub struct SignIn {
    url: Url,
    pub(crate) state: String,
    pub(crate) nonce: String,
    pub(crate) pkce: Pkce,
    pub(crate) redirect_uri: RedirectUri,
}

impl fmt::Debug for SignIn {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("SignIn")
            .field("redirect_uri", &self.redirect_uri)
            .finish_non_exhaustive()
    }
}

/// A validated callback from Google's redirect.
#[derive(Clone, PartialEq, Eq)]
pub struct Callback {
    pub code: String,
}

impl fmt::Debug for Callback {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Callback").finish_non_exhaustive()
    }
}

impl SignIn {
    pub(crate) fn new(
        authorize_url: &Url,
        params: AuthorizeParams,
        pkce: Pkce,
    ) -> Self {
        let url = params.url(authorize_url);
        Self {
            url,
            state: params.state,
            nonce: params.nonce,
            pkce,
            redirect_uri: params.redirect_uri,
        }
    }

    /// The authorization URL to open in the user's browser.
    pub fn url(&self) -> &str {
        self.url.as_str()
    }

    /// Validates a redirect URL (either full `http://127.0.0.1:...` pasted by
    /// the user, or raw HTTP request target `/oauth2callback?code=...`) and
    /// extracts the single-use authorization code.
    pub fn callback(&self, raw: &str) -> Result<Callback, GoogleError> {
        let trimmed = raw.trim();
        let parsed = Url::parse(trimmed)
            .or_else(|_| Url::parse(&format!("http://127.0.0.1{trimmed}")))
            .map_err(|_| {
                GoogleError::InvalidCallback(
                    "could not parse callback URL".into(),
                )
            })?;

        let mut code: Option<String> = None;
        let mut state: Option<String> = None;
        let mut error: Option<String> = None;
        let mut description: Option<String> = None;
        for (key, value) in parsed.query_pairs() {
            match key.as_ref() {
                "code" => code = Some(value.into_owned()),
                "state" => state = Some(value.into_owned()),
                "error" => error = Some(value.into_owned()),
                "error_description" => description = Some(value.into_owned()),
                _ => {}
            }
        }

        if let Some(error) = error {
            return Err(GoogleError::AuthorizationDenied {
                error,
                description,
            });
        }

        match state.as_deref() {
            Some(found) if found == self.state => {}
            _ => return Err(GoogleError::StateMismatch),
        }

        let code = code.filter(|c| !c.trim().is_empty()).ok_or_else(|| {
            GoogleError::InvalidCallback(
                "callback URL is missing `code`".into(),
            )
        })?;

        Ok(Callback { code })
    }
}

/// Loopback listener on `127.0.0.1` waiting for Google's OAuth redirect.
#[derive(Debug)]
pub struct Loopback {
    inner: LoopbackListener,
}

impl Loopback {
    /// Binds `127.0.0.1:8787`, falling back to any free ephemeral port.
    pub async fn bind() -> io::Result<Self> {
        Ok(Self {
            inner: LoopbackListener::bind(PREFERRED_PORT).await?,
        })
    }

    /// Binds an explicit port (`0` for any free ephemeral port).
    pub async fn bind_port(port: u16) -> io::Result<Self> {
        Ok(Self {
            inner: LoopbackListener::bind_port(port).await?,
        })
    }

    pub fn redirect_uri(&self) -> RedirectUri {
        RedirectUri {
            port: self.inner.port(),
        }
    }

    /// Waits for Google's redirect on `/oauth2callback` and validates it
    /// against `attempt`.
    pub async fn wait(
        &self,
        attempt: &SignIn,
    ) -> Result<Callback, GoogleError> {
        self.inner
            .wait_for_callback(
                CALLBACK_PATH,
                "Google AI Ultra sign-in received. You may close this tab.",
                |target| attempt.callback(target),
            )
            .await?
    }
}

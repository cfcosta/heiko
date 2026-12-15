//! The browser half of signing in: the authorization URL, the loopback
//! listener it redirects to, and the checks on what comes back.

use std::{fmt, io};

use url::Url;

use super::{
    AGENT_NAME,
    AccountId,
    ChatGptError,
    DYNAMIC_CLIENT_ID,
    HostId,
    RESOURCE,
    SCOPES,
};
use crate::oauth::{
    CallbackError,
    LoopbackListener,
    random_token,
    read_callback_pairs,
};
pub use crate::oauth::{Pkce, RedirectUri, query_pairs};

/// The callback path OpenAI redirects to. Only the port may vary.
pub const CALLBACK_PATH: &str = "/auth/callback";
/// The port tried first for the loopback listener.
pub const PREFERRED_PORT: u16 = 1455;

/// Whose sign-in this is.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Registration {
    /// A first sign-in: registers a client with `dynamic_agent_client`.
    New,
    /// A saved registration signing in again with its issued client id.
    Returning {
        account: AccountId,
        client_id: String,
        subject: String,
    },
}

/// The parameters of one authorization request.
#[derive(Clone, PartialEq, Eq)]
pub struct AuthorizeParams {
    /// The issued client id; `None` registers a new client.
    pub client_id: Option<String>,
    pub host_id: HostId,
    pub redirect_uri: RedirectUri,
    pub state: String,
    pub nonce: String,
    pub code_challenge: String,
    pub id_token_hint: Option<String>,
    pub login_hint: Option<String>,
    /// Asks for consent again (`prompt=consent`), to enable plan usage
    /// after it was declined. Never on an ordinary sign-in.
    pub ask_consent: bool,
}

impl fmt::Debug for AuthorizeParams {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("AuthorizeParams")
            .field("client_id", &self.client_id)
            .field("redirect_uri", &self.redirect_uri)
            .field("id_token_hint", &self.id_token_hint.as_ref().map(|_| "…"))
            .finish_non_exhaustive()
    }
}

impl AuthorizeParams {
    /// The URL to open in the system browser.
    pub fn url(&self, authorize_url: &Url) -> Url {
        let mut url = authorize_url.clone();
        {
            let mut query = url.query_pairs_mut();
            query.append_pair("response_type", "code").append_pair(
                "client_id",
                self.client_id.as_deref().unwrap_or(DYNAMIC_CLIENT_ID),
            );
            if self.client_id.is_none() {
                query.append_pair("agent_name_hint", AGENT_NAME);
            }
            query
                .append_pair("ext_agent_host_id", self.host_id.as_str())
                .append_pair("redirect_uri", &self.redirect_uri.to_string())
                .append_pair("scope", SCOPES)
                .append_pair("resource", RESOURCE)
                .append_pair("state", &self.state)
                .append_pair("nonce", &self.nonce)
                .append_pair("code_challenge", &self.code_challenge)
                .append_pair("code_challenge_method", "S256");
            if let Some(hint) = &self.id_token_hint {
                query.append_pair("id_token_hint", hint);
            }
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

/// One sign-in attempt, from the URL the user opens to the callback.
/// Keep it until the callback completes; start a new one to retry.
#[derive(Clone)]
pub struct SignIn {
    url: Url,
    pub(crate) state: String,
    pub(crate) nonce: String,
    pub(crate) pkce: Pkce,
    pub(crate) redirect_uri: RedirectUri,
    pub(crate) registration: Registration,
}

impl fmt::Debug for SignIn {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        // The URL may carry `id_token_hint`: never print it.
        f.debug_struct("SignIn")
            .field("redirect_uri", &self.redirect_uri)
            .field("registration", &self.registration)
            .finish_non_exhaustive()
    }
}

/// What a valid callback gave: the code, and the client to exchange it
/// with.
#[derive(Clone, PartialEq, Eq)]
pub struct Callback {
    pub code: String,
    /// The issued client id: from the callback on a new registration,
    /// the saved one on a returning sign-in.
    pub client_id: String,
    /// The callback's `scope`, if any. The token response's scopes win.
    pub scope: Option<String>,
}

impl fmt::Debug for Callback {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Callback")
            .field("client_id", &self.client_id)
            .field("scope", &self.scope)
            .finish_non_exhaustive()
    }
}

impl SignIn {
    pub(crate) fn new(
        authorize_url: &Url,
        registration: Registration,
        host_id: HostId,
        redirect_uri: RedirectUri,
        hints: (Option<String>, Option<String>),
        ask_consent: bool,
    ) -> Self {
        let pkce = Pkce::new();
        let (state, nonce) = (random_token::<32>(), random_token::<32>());
        let client_id = match &registration {
            Registration::New => None,
            Registration::Returning { client_id, .. } => {
                Some(client_id.clone())
            }
        };
        let (id_token_hint, login_hint) = match registration {
            Registration::New => (None, None),
            Registration::Returning { .. } => hints,
        };
        let params = AuthorizeParams {
            client_id,
            host_id,
            redirect_uri,
            state: state.clone(),
            nonce: nonce.clone(),
            code_challenge: pkce.challenge.clone(),
            id_token_hint,
            login_hint,
            ask_consent,
        };
        Self {
            url: params.url(authorize_url),
            state,
            nonce,
            pkce,
            redirect_uri,
            registration,
        }
    }

    /// The page to open. It may carry `id_token_hint`: show it to the
    /// user, but never log it.
    pub fn url(&self) -> &str {
        self.url.as_str()
    }

    pub fn redirect_uri(&self) -> RedirectUri {
        self.redirect_uri
    }

    /// Checks what came back: the redirect URL, a request target
    /// (`/auth/callback?…`) or a bare query string, as the user may paste
    /// it.
    pub fn callback(&self, returned: &str) -> Result<Callback, ChatGptError> {
        let pairs = query_pairs(returned);
        read_callback(&pairs, &self.state, &self.registration)
    }
}

/// The checks OpenAI asks for, in order: the state, an OAuth error, the
/// code, then the client id.
pub fn read_callback(
    pairs: &[(String, String)],
    state: &str,
    registration: &Registration,
) -> Result<Callback, ChatGptError> {
    let checked =
        read_callback_pairs(pairs, Some(state)).map_err(|err| match err {
            CallbackError::StateMismatch => ChatGptError::StateMismatch,
            CallbackError::Denied { error, .. } if error == "access_denied" => {
                ChatGptError::ConsentDeclined
            }
            CallbackError::Denied { error, description } => {
                ChatGptError::Authorization { error, description }
            }
            CallbackError::NoCode | CallbackError::WrongPath => {
                ChatGptError::NoCode
            }
            CallbackError::DuplicateParameter(_) => {
                ChatGptError::Authorization {
                    error: "invalid_request".into(),
                    description: Some(err.to_string()),
                }
            }
        })?;
    let returned = checked.client_id.as_deref();
    let client_id = match registration {
        Registration::New => returned
            .filter(|id| *id != DYNAMIC_CLIENT_ID)
            .ok_or(ChatGptError::RegistrationIncomplete)?,
        Registration::Returning { client_id, .. } => match returned {
            None => client_id.as_str(),
            Some(id) if id == client_id => id,
            Some(other) => {
                return Err(ChatGptError::ClientMismatch {
                    expected: client_id.clone(),
                    got: other.to_owned(),
                });
            }
        },
    };
    Ok(Callback {
        code: checked.code,
        client_id: client_id.to_owned(),
        scope: checked.scope,
    })
}

/// The loopback listener the browser returns to. Bind it before opening
/// the browser.
#[derive(Debug)]
pub struct Loopback {
    inner: LoopbackListener,
}

impl Loopback {
    /// Listens on `127.0.0.1:1455`, or on any free port if that is taken.
    pub async fn bind() -> io::Result<Self> {
        Ok(Self {
            inner: LoopbackListener::bind(PREFERRED_PORT).await?,
        })
    }

    /// Listens on `127.0.0.1:port` (0 for any).
    pub async fn bind_port(port: u16) -> io::Result<Self> {
        Ok(Self {
            inner: LoopbackListener::bind_port(port).await?,
        })
    }

    pub fn redirect_uri(&self) -> RedirectUri {
        self.inner.redirect_uri_for(CALLBACK_PATH)
    }

    /// Waits for the browser to come back for `sign_in`, answers it with
    /// a page, and returns the checked callback. Requests for other paths
    /// get a 404, and answers for another attempt's state get a 400, while
    /// the wait goes on.
    pub async fn wait(
        &self,
        sign_in: &SignIn,
    ) -> Result<Callback, ChatGptError> {
        self.inner
            .wait_for_callback(
                CALLBACK_PATH,
                "Signed in with ChatGPT. You can close this window.",
                |target| sign_in.callback(target),
            )
            .await
            .map_err(ChatGptError::Network)?
    }
}

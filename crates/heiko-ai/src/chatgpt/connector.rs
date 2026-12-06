//! Opens Responses WebSockets on `api.openai.com` with a ChatGPT sign-in:
//! the account's access token is the bearer token of the upgrade,
//! refreshed before each connection. Clones of the
//! [`ChatGpt`] share one refresh at a time, and its lock file makes other
//! processes wait their turn too.

use std::{
    fmt,
    io,
    sync::{Arc, RwLock},
};

use tokio_tungstenite::tungstenite::{
    client::IntoClientRequest,
    http::{self, HeaderName, HeaderValue, header},
};
use url::Url;
use uuid::Uuid;

use super::{AccountId, ChatGpt};
use crate::{
    http::{Dialer, Tls, user_agent},
    ws::io::connection::Connector,
};

/// Header name that sticky-routes ChatGPT Responses WebSocket upgrades
/// to one backend prompt-cache shard across reconnects and rotations.
const SESSION_ID_HEADER: HeaderName = HeaderName::from_static("session_id");

/// The upgrade request to `url` with `access` as the bearer token and
/// `session_id` for prompt-cache affinity.
pub fn websocket_request(
    url: &str,
    access: &str,
    session_id: &str,
) -> http::Request<()> {
    let mut request = url
        .into_client_request()
        .unwrap_or_else(|_| http::Request::new(()));
    let headers = request.headers_mut();
    let mut bearer = HeaderValue::from_str(&format!("Bearer {access}"))
        .unwrap_or_else(|_| HeaderValue::from_static("Bearer invalid"));
    bearer.set_sensitive(true);
    headers.insert(header::AUTHORIZATION, bearer);
    if !session_id.is_empty()
        && let Ok(session) = HeaderValue::from_str(session_id)
    {
        headers.insert(SESSION_ID_HEADER, session);
    }
    if let Ok(agent) = HeaderValue::from_str(&user_agent()) {
        headers.insert(header::USER_AGENT, agent);
    }
    request
}

/// Connects one account's Responses WebSockets. Inference needs plan
/// usage: a sign-in without it fails to connect with
/// [`super::ChatGptError::PlanUsageDisabled`].
pub struct ChatGptConnector<D: Dialer = Tls> {
    chatgpt: ChatGpt<D>,
    account: AccountId,
    /// Shared across every socket this connector opens so rotations,
    /// reconnects, and parallel lanes hit the same prompt-cache shard.
    session_id: String,
    /// The token the next upgrade request sends.
    access: Arc<RwLock<String>>,
}

impl<D: Dialer> fmt::Debug for ChatGptConnector<D> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("ChatGptConnector")
            .field("account", &self.account)
            .field("session_id", &self.session_id)
            .finish_non_exhaustive()
    }
}

impl<D: Dialer> ChatGptConnector<D> {
    pub fn new(chatgpt: ChatGpt<D>, account: AccountId) -> Self {
        Self {
            chatgpt,
            account,
            session_id: Uuid::new_v4().to_string(),
            access: Arc::new(RwLock::new(String::new())),
        }
    }

    /// The `session_id` header value sent on every WebSocket upgrade.
    pub fn session_id(&self) -> &str {
        &self.session_id
    }
}

impl<D: Dialer> Connector for ChatGptConnector<D> {
    type Stream = D::Stream;

    async fn connect(&self) -> io::Result<Self::Stream> {
        let token = self.chatgpt.inference_token(&self.account).await?;
        *self.access.write().expect("not poisoned") = token;
        let url = Url::parse(&self.chatgpt.config().websocket_url).map_err(
            |error| io::Error::new(io::ErrorKind::InvalidInput, error),
        )?;
        self.chatgpt.dialer().dial(&url).await
    }

    fn request(&self) -> http::Request<()> {
        let access = self.access.read().expect("not poisoned").clone();
        websocket_request(
            &self.chatgpt.config().websocket_url,
            &access,
            &self.session_id,
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::chatgpt::Store;

    #[test]
    fn the_upgrade_carries_the_bearer_token_and_session_id() {
        let session_id = "01234567-89ab-4cde-8f01-23456789abcd";
        let request = websocket_request(
            "wss://api.openai.com/v1/responses",
            "tok",
            session_id,
        );
        assert_eq!(request.uri(), "wss://api.openai.com/v1/responses");
        assert_eq!(request.headers()["authorization"], "Bearer tok");
        assert!(request.headers()["authorization"].is_sensitive());
        assert_eq!(request.headers()["session_id"], session_id);
    }

    #[test]
    fn a_connector_reuses_one_uuid_v4_session_id_across_upgrades() {
        let dir = tempfile::tempdir().unwrap();
        let chatgpt = ChatGpt::new(Store::at(dir.path().to_path_buf()));
        let account = AccountId::new("client_1", "sub_1");
        let first = ChatGptConnector::new(chatgpt.clone(), account.clone());
        let second = ChatGptConnector::new(chatgpt, account);

        let parsed = Uuid::parse_str(first.session_id()).expect("valid uuid");
        assert_eq!(parsed.get_version_num(), 4);
        assert_ne!(first.session_id(), second.session_id());

        let req_a = first.request();
        let req_b = first.request();
        assert_eq!(req_a.headers()["session_id"], first.session_id());
        assert_eq!(req_b.headers()["session_id"], first.session_id());
    }
}

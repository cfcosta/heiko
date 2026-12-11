//! Where sign-ins live: `~/.config/heiko/mcp-auth.json`, one owner-only
//! file of grants, each for one server URL and the client it signs in
//! with.
//!
//! ```json
//! {
//!   "grants": [
//!     {
//!       "url": "https://mcp.example.com/mcp",
//!       "clientId": "issued-or-configured",
//!       "redirectUri": "http://127.0.0.1:53682/callback",
//!       "metadata": { "issuer": "…", "token_endpoint": "…" },
//!       "tokens": { "access_token": "…", "token_type": "bearer", … },
//!       "receivedAt": 1790000000,
//!       "scopes": ["read"],
//!       "signedIn": "…"
//!     }
//!   ]
//! }
//! ```
//!
//! Every write replaces the file whole through an owner-only temporary
//! file, under a lock file, so a reader never sees half of one and two
//! processes do not lose each other's grants. A refresh holds a second
//! lock from reading the refresh token to saving the new one. `Debug`
//! never prints a token or a secret, and nothing logs one.

use std::{
    fmt,
    fs,
    io,
    path::{Path, PathBuf},
    sync::{Arc, Mutex},
};

use async_trait::async_trait;
use base64::{Engine as _, engine::general_purpose::URL_SAFE_NO_PAD};
use heiko_ai::files::{
    create_private_dir,
    private_options,
    write_private_async,
};
use rmcp::transport::auth::{
    AuthError,
    CredentialRefreshGuard,
    CredentialStore,
    OAuthTokenResponse,
    StoredCredentials,
};
use serde::{Deserialize, Serialize};
use serde_json::Value;

/// The file, in heiko's configuration directory.
pub const AUTH_FILE: &str = "mcp-auth.json";

/// Which grant: a server's URL and the client configured for it, if
/// any (`oauth.clientId`). A registered client is the grant's, under
/// `client: None`.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct GrantKey {
    pub url: String,
    pub client: Option<String>,
}

/// One sign-in to one server: the client it uses, the authorization
/// server it signed in at, and the tokens, when signed in.
#[derive(Clone, PartialEq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct Grant {
    pub url: String,
    /// The configured client id this grant is for; `None` for a client
    /// sign-in registered.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub client: Option<String>,
    /// The client it signs in with: the configured one, or the one
    /// registration issued.
    pub client_id: String,
    /// The secret registration issued, if any. A configured client's
    /// secret stays in the configuration.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub client_secret: Option<String>,
    /// The redirect URI the client was registered with.
    pub redirect_uri: String,
    /// The authorization server's metadata (RFC 8414), as discovered.
    pub metadata: Value,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub issuer: Option<String>,
    /// The resource the tokens are for (RFC 8707), when it is not the
    /// server's URL.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub resource: Option<String>,
    /// The last token response, as the authorization server gave it;
    /// `None` when signed out.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub tokens: Option<Value>,
    /// Unix seconds the tokens came.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub received_at: Option<u64>,
    /// The scopes granted.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub scopes: Vec<String>,
    /// Who signed in, when an ID token says so: shown, never trusted.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub account: Option<String>,
    /// A fresh random id for each sign-in, kept by refreshes: when it
    /// changes, another sign-in (or a sign-out) happened, and the
    /// server's connections connect again.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub signed_in: Option<String>,
}

impl fmt::Debug for Grant {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        // Never print a token or a secret.
        f.debug_struct("Grant")
            .field("url", &self.url)
            .field("client", &self.client)
            .field("client_id", &self.client_id)
            .field("redirect_uri", &self.redirect_uri)
            .field("issuer", &self.issuer)
            .field("scopes", &self.scopes)
            .field("account", &self.account)
            .field("signed_in", &self.is_signed_in())
            .field("expires_at", &self.expires_at())
            .finish_non_exhaustive()
    }
}

impl Grant {
    pub fn key(&self) -> GrantKey {
        GrantKey {
            url: self.url.clone(),
            client: self.client.clone(),
        }
    }

    pub fn is_signed_in(&self) -> bool {
        self.tokens.is_some()
    }

    /// Unix seconds the access token expires, when the server said and
    /// it is a time at all: a lifetime past the end of time says
    /// nothing.
    pub fn expires_at(&self) -> Option<u64> {
        let expires_in = self.tokens.as_ref()?.get("expires_in")?.as_u64()?;
        self.received_at?.checked_add(expires_in)
    }

    /// Whether a refresh token was given.
    pub fn can_refresh(&self) -> bool {
        self.tokens
            .as_ref()
            .and_then(|tokens| tokens.get("refresh_token"))
            .is_some_and(|token| !token.is_null())
    }

    /// Forgets the tokens and who signed in, keeping the client for the
    /// next sign-in.
    pub fn sign_out(&mut self) {
        self.tokens = None;
        self.received_at = None;
        self.scopes.clear();
        self.account = None;
        self.signed_in = None;
    }
}

/// The file's shape.
#[derive(Debug, Default, Serialize, Deserialize)]
struct File {
    #[serde(default)]
    grants: Vec<Grant>,
}

/// The grants file. Cheap to clone; every call reads or writes the
/// file, so other processes' sign-ins show at once.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TokenStore {
    path: PathBuf,
}

impl TokenStore {
    pub fn new(path: impl Into<PathBuf>) -> Self {
        Self { path: path.into() }
    }

    /// `<dir>/mcp-auth.json`.
    pub fn in_dir(dir: &Path) -> Self {
        Self::new(dir.join(AUTH_FILE))
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    /// Every grant. No file is none.
    pub async fn grants(&self) -> io::Result<Vec<Grant>> {
        Ok(self.read().await?.grants)
    }

    /// The grant for `key`.
    pub async fn get(&self, key: &GrantKey) -> io::Result<Option<Grant>> {
        Ok(self
            .grants()
            .await?
            .into_iter()
            .find(|grant| grant.key() == *key))
    }

    /// Replaces the grant for `key` with what `change` makes of it
    /// (`None` removes it), under the file's lock.
    pub async fn update(
        &self,
        key: &GrantKey,
        change: impl FnOnce(Option<Grant>) -> Option<Grant>,
    ) -> io::Result<()> {
        let _lock = self.lock("lock").await?;
        let mut file = self.read().await?;
        let at = file.grants.iter().position(|grant| grant.key() == *key);
        let old = at.map(|at| file.grants.remove(at));
        if let Some(mut new) = change(old) {
            new.url.clone_from(&key.url);
            new.client.clone_from(&key.client);
            file.grants.insert(at.unwrap_or(file.grants.len()), new);
        }
        self.write(&file).await
    }

    /// Saves `grant`, replacing the one of its key.
    pub async fn put(&self, grant: Grant) -> io::Result<()> {
        let key = grant.key();
        self.update(&key, |_| Some(grant)).await
    }

    /// Forgets the tokens of `key`'s grant, keeping its client. Whether
    /// it was signed in.
    pub async fn sign_out(&self, key: &GrantKey) -> io::Result<bool> {
        let mut was = false;
        self.update(key, |grant| {
            let mut grant = grant?;
            was = grant.is_signed_in();
            grant.sign_out();
            Some(grant)
        })
        .await?;
        Ok(was)
    }

    /// The sign-in `key` is under now, if signed in: it changes with
    /// each sign-in and sign-out, not with a refresh. An unreadable file
    /// reads as signed out.
    pub async fn fingerprint(&self, key: &GrantKey) -> Option<String> {
        let grant = self.get(key).await.ok()??;
        grant.is_signed_in().then_some(grant.signed_in?)
    }

    /// The grant as rmcp's credentials: what an `AuthorizationManager`
    /// loads, refreshes and saves. A sign-in's (`sign_in`) marks the
    /// tokens it saves as a new sign-in, written over the grant it
    /// holds: the client and server it signed in with. A connection's
    /// keeps the mark.
    pub(crate) fn credentials(
        &self,
        key: GrantKey,
        sign_in: Option<Pending>,
    ) -> GrantCredentials {
        GrantCredentials {
            store: self.clone(),
            key,
            sign_in,
            loaded: Arc::default(),
        }
    }

    async fn read(&self) -> io::Result<File> {
        let text = match tokio::fs::read_to_string(&self.path).await {
            Ok(text) => text,
            Err(error) if error.kind() == io::ErrorKind::NotFound => {
                return Ok(File::default());
            }
            Err(error) => return Err(error),
        };
        serde_json::from_str(&text).map_err(|error| {
            io::Error::new(
                io::ErrorKind::InvalidData,
                format!(
                    "{} is not a grants file: {error}",
                    self.path.display()
                ),
            )
        })
    }

    async fn write(&self, file: &File) -> io::Result<()> {
        let text = serde_json::to_string_pretty(file)
            .expect("the grants always print");
        write_private_async(&self.path, text.as_bytes()).await
    }

    /// Holds `<file>.<suffix>` locked until the guard drops.
    fn lock_blocking(&self, suffix: &str) -> io::Result<fs::File> {
        let mut name = self.path.as_os_str().to_owned();
        name.push(format!(".{suffix}"));
        let path = PathBuf::from(name);
        if let Some(dir) = path.parent() {
            create_private_dir(dir)?;
        }
        let file = private_options()
            .read(true)
            .write(true)
            .create(true)
            .truncate(false)
            .open(&path)?;
        file.lock()?;
        Ok(file)
    }

    async fn lock(&self, suffix: &'static str) -> io::Result<fs::File> {
        let store = self.clone();
        tokio::task::spawn_blocking(move || store.lock_blocking(suffix))
            .await
            .map_err(io::Error::other)?
    }
}

/// A sign-in's grant before its tokens come: taken by the first save.
pub(crate) type Pending = Arc<Mutex<Option<Grant>>>;

/// A grant as rmcp's [`CredentialStore`].
#[derive(Clone)]
pub(crate) struct GrantCredentials {
    store: TokenStore,
    key: GrantKey,
    /// For a sign-in: the grant its tokens complete.
    sign_in: Option<Pending>,
    /// For a connection: the sign-in its tokens were loaded under, once
    /// loaded. A refresh saves, and a rejected one clears, only while
    /// the grant is still under that sign-in: a sign-out or another
    /// sign-in since is not undone by tokens refreshed before it.
    loaded: Arc<Mutex<Option<Option<String>>>>,
}

impl GrantCredentials {
    /// Whether this connection's tokens still belong to `grant`'s
    /// sign-in: always, before they were loaded.
    fn owns(&self, grant: Option<&Grant>) -> bool {
        match &*self.loaded.lock().expect("not poisoned") {
            None => true,
            Some(loaded) => {
                let now = grant
                    .filter(|grant| grant.is_signed_in())
                    .and_then(|grant| grant.signed_in.as_ref());
                loaded.is_some() && now == loaded.as_ref()
            }
        }
    }
}

fn store_error(error: impl fmt::Display) -> AuthError {
    AuthError::CredentialStoreError(error.to_string())
}

#[async_trait]
impl CredentialStore for GrantCredentials {
    async fn load(&self) -> Result<Option<StoredCredentials>, AuthError> {
        let grant = self.store.get(&self.key).await.map_err(store_error)?;
        if self.sign_in.is_none() {
            *self.loaded.lock().expect("not poisoned") = Some(
                grant
                    .as_ref()
                    .filter(|grant| grant.is_signed_in())
                    .and_then(|grant| grant.signed_in.clone()),
            );
        }
        let Some(grant) = grant else {
            return Ok(None);
        };
        let Some(tokens) = grant.tokens else {
            return Ok(None);
        };
        let tokens: OAuthTokenResponse =
            serde_json::from_value(tokens).map_err(store_error)?;
        Ok(Some(
            StoredCredentials::new(
                grant.client_id,
                Some(tokens),
                grant.scopes,
                grant.received_at,
            )
            .with_issuer(grant.issuer),
        ))
    }

    async fn save(
        &self,
        credentials: StoredCredentials,
    ) -> Result<(), AuthError> {
        let tokens = credentials
            .token_response
            .as_ref()
            .map(serde_json::to_value)
            .transpose()
            .map_err(store_error)?;
        let base = self
            .sign_in
            .as_ref()
            .and_then(|base| base.lock().expect("not poisoned").take());
        let fresh = base.is_some();
        self.store
            .update(&self.key, |old| {
                // A refresh of a sign-in that is gone keeps what is
                // there now.
                if !fresh && !self.owns(old.as_ref()) {
                    return old;
                }
                let mut grant = base.or(old).unwrap_or_default();
                grant.client_id = credentials.client_id.clone();
                if credentials.issuer.is_some() {
                    grant.issuer.clone_from(&credentials.issuer);
                }
                grant.account = tokens
                    .as_ref()
                    .and_then(account)
                    .or(if fresh { None } else { grant.account.take() });
                grant.tokens = tokens;
                grant.received_at = credentials.token_received_at;
                grant.scopes.clone_from(&credentials.granted_scopes);
                if fresh {
                    grant.signed_in = Some(random_id());
                }
                Some(grant)
            })
            .await
            .map_err(store_error)
    }

    async fn clear(&self) -> Result<(), AuthError> {
        self.store
            .update(&self.key, |grant| {
                let mut grant = grant?;
                if self.owns(Some(&grant)) {
                    grant.sign_out();
                }
                Some(grant)
            })
            .await
            .map_err(store_error)
    }

    async fn acquire_refresh_guard(
        &self,
    ) -> Result<Option<CredentialRefreshGuard>, AuthError> {
        let lock = self.store.lock("refresh").await.map_err(store_error)?;
        Ok(Some(CredentialRefreshGuard::new(lock)))
    }
}

/// Who an ID token in a token response names: its `email`, else
/// `preferred_username`, `name` or `sub`. Read for showing, not checked:
/// nothing trusts it.
pub fn account(tokens: &Value) -> Option<String> {
    let token = tokens.get("id_token")?.as_str()?;
    let payload = token.split('.').nth(1)?;
    let claims: Value =
        serde_json::from_slice(&URL_SAFE_NO_PAD.decode(payload).ok()?).ok()?;
    ["email", "preferred_username", "name", "sub"]
        .iter()
        .find_map(|claim| claims.get(claim)?.as_str().map(str::to_owned))
}

/// 16 random bytes in hex.
pub(crate) fn random_id() -> String {
    let mut bytes = [0u8; 16];
    getrandom::fill(&mut bytes).expect("the system has randomness");
    crate::config::hex(&bytes)
}

#[cfg(test)]
#[allow(
    clippy::disallowed_methods,
    reason = "a test is a synchronous entry point (ADR 0028)"
)]
mod tests {
    use hegel::{TestCase, generators as gs};

    use super::*;

    fn key() -> GrantKey {
        GrantKey {
            url: "https://mcp.example".into(),
            client: None,
        }
    }

    fn tokens(n: u64) -> StoredCredentials {
        let response: OAuthTokenResponse =
            serde_json::from_value(serde_json::json!({
                "access_token": format!("access-{n}"),
                "token_type": "bearer",
                "refresh_token": format!("refresh-{n}"),
            }))
            .unwrap();
        StoredCredentials::new(
            "client".into(),
            Some(response),
            Vec::new(),
            Some(n),
        )
    }

    fn access(grant: &Grant) -> Option<String> {
        Some(
            grant
                .tokens
                .as_ref()?
                .get("access_token")?
                .as_str()?
                .to_owned(),
        )
    }

    /// Connections that loaded their tokens, refresh them late, and have
    /// a refresh rejected, while the person signs in and out: a refresh
    /// never brings back a sign-in that is gone, and the grant is signed
    /// in exactly when it has a sign-in to show.
    struct Refreshes {
        runtime: tokio::runtime::Runtime,
        _dir: tempfile::TempDir,
        store: TokenStore,
        /// Each connection, with the sign-in it loaded under.
        connections: Vec<(GrantCredentials, Option<String>)>,
        /// The model: the sign-in now, and its tokens.
        signed_in: Option<String>,
        access: Option<String>,
        next: u64,
    }

    impl Refreshes {
        fn grant(&self) -> Option<Grant> {
            self.runtime.block_on(self.store.get(&key())).unwrap()
        }

        fn number(&mut self) -> u64 {
            self.next += 1;
            self.next
        }
    }

    #[hegel::state_machine]
    impl Refreshes {
        #[rule(weight = 2)]
        fn sign_in(&mut self, _tc: TestCase) {
            let n = self.number();
            let pending: Pending = Arc::new(Mutex::new(Some(Grant::default())));
            let flow = self.store.credentials(key(), Some(pending));
            self.runtime.block_on(flow.save(tokens(n))).unwrap();
            self.signed_in = self.grant().and_then(|grant| grant.signed_in);
            self.access = Some(format!("access-{n}"));
        }

        #[rule]
        fn sign_out(&mut self, _tc: TestCase) {
            self.runtime.block_on(self.store.sign_out(&key())).unwrap();
            self.signed_in = None;
            self.access = None;
        }

        #[rule(weight = 2)]
        fn connect(&mut self, _tc: TestCase) {
            let connection = self.store.credentials(key(), None);
            self.runtime.block_on(connection.load()).unwrap();
            self.connections.push((connection, self.signed_in.clone()));
        }

        /// A connection saves the tokens a refresh gave it, maybe long
        /// after it loaded.
        #[rule(weight = 3)]
        fn refresh_lands(&mut self, tc: TestCase) {
            if self.connections.is_empty() {
                return;
            }
            let at = tc.draw(
                gs::integers::<usize>().max_value(self.connections.len() - 1),
            );
            let n = self.number();
            let (connection, under) = self.connections[at].clone();
            self.runtime.block_on(connection.save(tokens(n))).unwrap();
            if under.is_some() && under == self.signed_in {
                self.access = Some(format!("access-{n}"));
            }
        }

        /// A connection's refresh is rejected, and rmcp clears its
        /// credentials.
        #[rule]
        fn refresh_rejected(&mut self, tc: TestCase) {
            if self.connections.is_empty() {
                return;
            }
            let at = tc.draw(
                gs::integers::<usize>().max_value(self.connections.len() - 1),
            );
            let (connection, under) = self.connections[at].clone();
            self.runtime.block_on(connection.clear()).unwrap();
            if under.is_some() && under == self.signed_in {
                self.signed_in = None;
                self.access = None;
            }
        }

        #[invariant]
        fn the_grant_is_the_model(&mut self, _tc: TestCase) {
            let grant = self.grant();
            let fingerprint =
                self.runtime.block_on(self.store.fingerprint(&key()));
            let signed_in = grant.as_ref().is_some_and(Grant::is_signed_in);
            assert_eq!(signed_in, fingerprint.is_some(), "{grant:?}");
            assert_eq!(fingerprint, self.signed_in, "the sign-in now");
            assert_eq!(
                grant.as_ref().and_then(access),
                self.access,
                "the tokens of the sign-in now"
            );
        }
    }

    #[hegel::test(test_cases = 100)]
    fn a_late_refresh_never_brings_back_a_gone_sign_in(tc: TestCase) {
        let dir = tempfile::tempdir().unwrap();
        let store = TokenStore::in_dir(dir.path());
        hegel::stateful::machine(Refreshes {
            runtime: tokio::runtime::Builder::new_current_thread()
                .enable_all()
                .build()
                .unwrap(),
            _dir: dir,
            store,
            connections: Vec::new(),
            signed_in: None,
            access: None,
            next: 0,
        })
        .steps(20)
        .run(tc);
    }

    /// When a token expires is never before it came, for any lifetime a
    /// server says, however large.
    #[hegel::test(test_cases = 200)]
    fn a_token_expires_after_it_came(tc: TestCase) {
        let received_at = tc.draw(gs::integers::<u64>());
        let expires_in = tc.draw(gs::integers::<u64>());
        let grant = Grant {
            tokens: Some(serde_json::json!({
                "access_token": "a",
                "expires_in": expires_in,
            })),
            received_at: Some(received_at),
            ..Grant::default()
        };
        if let Some(at) = grant.expires_at() {
            assert!(at >= received_at, "{at} before {received_at}");
        }
    }

    /// The case found: a refresh under way while the person signed out
    /// wrote its tokens back, signed in with no sign-in to show.
    #[test]
    fn a_refresh_after_a_sign_out_stays_signed_out() {
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();
        let dir = tempfile::tempdir().unwrap();
        let store = TokenStore::in_dir(dir.path());
        runtime.block_on(async {
            let pending: Pending = Arc::new(Mutex::new(Some(Grant::default())));
            store
                .credentials(key(), Some(pending))
                .save(tokens(1))
                .await
                .unwrap();
            let connection = store.credentials(key(), None);
            connection.load().await.unwrap();
            store.sign_out(&key()).await.unwrap();
            connection.save(tokens(2)).await.unwrap();
            let grant = store.get(&key()).await.unwrap().unwrap();
            assert!(!grant.is_signed_in(), "{grant:?}");
            assert_eq!(store.fingerprint(&key()).await, None);
        });
    }
}

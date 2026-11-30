//! Where sign-ins live: one protected record per registration (issued
//! client id and account), the active account, and this host's id.
//!
//! ```text
//! $XDG_CONFIG_HOME/heiko/chatgpt/          0700
//!   host.json                            {"ext_agent_host_id": "urn:uuid:…"}
//!   active                               the active account's id
//!   accounts/<account id>.json           one credential record, 0600
//!   accounts/<account id>.lock           held while refreshing or signing out
//! ```
//!
//! Every file is written whole to a temporary file and renamed into
//! place, so a reader never sees half of one. Signing out clears a
//! record's tokens but keeps the record: its client id is reused on the
//! next sign-in. The host id is never replaced.

use std::{
    fmt,
    fs,
    io,
    path::{Path, PathBuf},
    time::Duration,
};

use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use super::{ChatGptError, PLAN_USAGE_SCOPE, random_bytes};
use crate::files::{
    create_private_dir,
    create_private_dir_async,
    write_private,
    write_private_async,
    write_private_temp,
    write_private_temp_async,
};

/// This host's `ext_agent_host_id`: opaque, made once, never
/// user-identifying, and not a credential.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(transparent)]
pub struct HostId(String);

impl HostId {
    /// A fresh `urn:uuid:` id from a random UUIDv4.
    pub fn new_uuid() -> Self {
        let mut bytes: [u8; 16] = random_bytes();
        bytes[6] = (bytes[6] & 0x0f) | 0x40;
        bytes[8] = (bytes[8] & 0x3f) | 0x80;
        let hex: String = bytes.iter().map(|b| format!("{b:02x}")).collect();
        Self(format!(
            "urn:uuid:{}-{}-{}-{}-{}",
            &hex[..8],
            &hex[8..12],
            &hex[12..16],
            &hex[16..20],
            &hex[20..]
        ))
    }

    /// An id in one of the forms OpenAI accepts: `urn:uuid:`, a JWK
    /// thumbprint URI, or `did:key:`.
    pub fn parse(text: &str) -> Option<Self> {
        let accepted = [
            "urn:uuid:",
            "urn:ietf:params:oauth:jwk-thumbprint:",
            "did:key:",
        ];
        accepted
            .iter()
            .any(|prefix| text.len() > prefix.len() && text.starts_with(prefix))
            .then(|| Self(text.to_owned()))
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl fmt::Display for HostId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

/// A saved registration's stable id: its file name. Made from the issued
/// client id and the validated subject, so two registrations with one
/// email stay apart.
#[derive(
    Debug, Clone, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize,
)]
#[serde(transparent)]
pub struct AccountId(String);

impl AccountId {
    pub fn new(client_id: &str, subject: &str) -> Self {
        let client: String = client_id
            .chars()
            .map(|c| {
                if c.is_ascii_alphanumeric() || c == '_' {
                    c
                } else {
                    '-'
                }
            })
            .take(64)
            .collect();
        let digest = Sha256::digest(subject.as_bytes());
        let subject: String =
            digest[..6].iter().map(|b| format!("{b:02x}")).collect();
        Self(format!("{client}-{subject}"))
    }

    /// An id as the user or a file gave it; `None` if it could not name a
    /// file in the store.
    pub fn parse(text: &str) -> Option<Self> {
        let text = text.trim();
        (!text.is_empty()
            && text
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-'))
        .then(|| Self(text.to_owned()))
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl fmt::Display for AccountId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

/// Whether a sign-in may use the ChatGPT plan.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PlanUsage {
    /// `chatgpt.tokens.use.direct` was granted.
    Enabled,
    /// Signed in without it: declined, or not allowed. Inference must not
    /// start; offer to enable it or another way to pay.
    Disabled,
}

/// What an account picker shows for a saved registration.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AccountStatus {
    /// Tokens are saved.
    SignedIn(PlanUsage),
    /// Signed out, or the refresh token died: the registration is kept
    /// for the next sign-in.
    SignedOut,
}

/// One registration's record, in the fields OpenAI's sign-in guide
/// shows, plus what heiko needs to resume: when the access token expires
/// and a label for the picker.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Credentials {
    /// Distinct among saved accounts; shown in the picker.
    pub label: String,
    pub email: Option<String>,
    pub issuer: String,
    /// The validated ID token's `sub`.
    pub subject: String,
    /// The issued client id (`oaiapp_…`), never `dynamic_agent_client`.
    pub client_id: String,
    /// The host id this record was issued on.
    pub ext_agent_host_id: HostId,
    /// Kept for `id_token_hint`; cleared on sign-out.
    pub id_token: Option<String>,
    pub access_token: Option<String>,
    pub refresh_token: Option<String>,
    pub token_type: Option<String>,
    pub expires_in: Option<u64>,
    /// Unix seconds when the access token expires.
    pub expires_at: Option<u64>,
    /// The token response's `earliest_refresh_at`, as it came.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub earliest_refresh_at: Option<serde_json::Value>,
    /// Granted scopes, sorted.
    pub scopes: Vec<String>,
    /// RFC 3339 UTC time the last token response arrived.
    pub saved_at: String,
}

impl fmt::Debug for Credentials {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        // Never print tokens.
        f.debug_struct("Credentials")
            .field("label", &self.label)
            .field("email", &self.email)
            .field("subject", &self.subject)
            .field("client_id", &self.client_id)
            .field("expires_at", &self.expires_at)
            .field("scopes", &self.scopes)
            .field("signed_in", &self.has_tokens())
            .finish_non_exhaustive()
    }
}

/// Refresh this long before the access token expires.
pub const REFRESH_MARGIN: Duration = Duration::from_secs(5 * 60);

impl Credentials {
    pub fn id(&self) -> AccountId {
        AccountId::new(&self.client_id, &self.subject)
    }

    pub fn plan_usage(&self) -> PlanUsage {
        if self.scopes.iter().any(|scope| scope == PLAN_USAGE_SCOPE) {
            PlanUsage::Enabled
        } else {
            PlanUsage::Disabled
        }
    }

    pub fn has_tokens(&self) -> bool {
        self.access_token.is_some() || self.refresh_token.is_some()
    }

    pub fn status(&self) -> AccountStatus {
        if self.has_tokens() {
            AccountStatus::SignedIn(self.plan_usage())
        } else {
            AccountStatus::SignedOut
        }
    }

    /// Whether to refresh at `now` (Unix seconds): the access token is
    /// missing or expired, or it expires within [`REFRESH_MARGIN`] and
    /// the token response's `earliest_refresh_at` has passed. OpenAI asks
    /// not to refresh before that time unless the token has expired.
    pub fn needs_refresh(&self, now: u64) -> bool {
        let Some(at) = self.expires_at.filter(|_| self.access_token.is_some())
        else {
            return true;
        };
        if now >= at {
            return true;
        }
        now + REFRESH_MARGIN.as_secs() >= at
            && self
                .earliest_refresh()
                .is_none_or(|earliest| now >= earliest)
    }

    /// `earliest_refresh_at` as Unix seconds, if it came as a number (or
    /// a string of one).
    pub fn earliest_refresh(&self) -> Option<u64> {
        match self.earliest_refresh_at.as_ref()? {
            serde_json::Value::Number(number) => number.as_u64(),
            serde_json::Value::String(text) => text.trim().parse().ok(),
            _ => None,
        }
    }

    /// Forgets the access and refresh tokens, which no longer work. The
    /// ID token stays, as the hint for the next sign-in.
    pub fn clear_session(&mut self) {
        self.access_token = None;
        self.refresh_token = None;
        self.expires_at = None;
    }

    /// Forgets every token, for sign-out.
    pub fn clear_tokens(&mut self) {
        self.clear_session();
        self.id_token = None;
    }
}

/// The saved accounts, the active one and this host's id.
#[derive(Debug, Clone)]
pub struct Store {
    dir: PathBuf,
}

#[derive(Serialize, Deserialize)]
struct HostFile {
    ext_agent_host_id: HostId,
}

impl Store {
    /// `$XDG_CONFIG_HOME/heiko/chatgpt`, falling back to
    /// `~/.config/heiko/chatgpt`.
    pub fn default_dir() -> Result<PathBuf, ChatGptError> {
        let config = std::env::var_os("XDG_CONFIG_HOME")
            .map(PathBuf::from)
            .filter(|path| path.is_absolute())
            .or_else(|| {
                std::env::var_os("HOME")
                    .map(|home| PathBuf::from(home).join(".config"))
            })
            .ok_or(ChatGptError::NoConfigDir)?;
        Ok(config.join("heiko").join("chatgpt"))
    }

    /// A handle pointing at `dir` without touching the filesystem.
    pub fn at(dir: impl Into<PathBuf>) -> Self {
        Self { dir: dir.into() }
    }

    /// The store in `dir`, created (owner only) if missing.
    pub fn open(dir: impl Into<PathBuf>) -> Result<Self, ChatGptError> {
        let dir = dir.into();
        create_private_dir(&dir.join("accounts"))
            .and_then(|()| create_private_dir(&dir))
            .map_err(|error| storage(&dir, error))?;
        Ok(Self { dir })
    }

    /// Async counterpart to [`Self::open`].
    pub async fn open_async(
        dir: impl Into<PathBuf>,
    ) -> Result<Self, ChatGptError> {
        let dir = dir.into();
        create_private_dir_async(&dir.join("accounts"))
            .await
            .map_err(|error| storage(&dir, error))?;
        create_private_dir_async(&dir)
            .await
            .map_err(|error| storage(&dir, error))?;
        Ok(Self { dir })
    }

    /// The store at [`Self::default_dir`].
    pub fn open_default() -> Result<Self, ChatGptError> {
        Self::open(Self::default_dir()?)
    }

    pub fn dir(&self) -> &Path {
        &self.dir
    }

    /// This host's id, made and saved the first time it is asked for.
    /// Racing processes agree on one: the first to link its file wins.
    pub fn host_id(&self) -> Result<HostId, ChatGptError> {
        let path = self.dir.join("host.json");
        match self.read_host(&path) {
            Ok(id) => return Ok(id),
            Err(ChatGptError::Storage { error, .. })
                if error.kind() == io::ErrorKind::NotFound => {}
            Err(other) => return Err(other),
        }
        let text = serde_json::to_string_pretty(&HostFile {
            ext_agent_host_id: HostId::new_uuid(),
        })
        .expect("a host file serializes");
        let temp = write_private_temp(&path, text.as_bytes())
            .map_err(|error| storage(&path, error))?;
        // `hard_link` fails if the file exists: never replace a host id.
        let linked = fs::hard_link(&temp, &path);
        let _ = fs::remove_file(&temp);
        match linked {
            Ok(()) => {}
            Err(error) if error.kind() == io::ErrorKind::AlreadyExists => {}
            Err(error) => return Err(storage(&path, error)),
        }
        self.read_host(&path)
    }

    fn read_host(&self, path: &Path) -> Result<HostId, ChatGptError> {
        let text =
            fs::read_to_string(path).map_err(|error| storage(path, error))?;
        let file: HostFile = serde_json::from_str(&text)
            .map_err(|error| corrupt(path, error.to_string()))?;
        HostId::parse(file.ext_agent_host_id.as_str())
            .ok_or_else(|| corrupt(path, "not an accepted host id".into()))
    }

    fn account_path(&self, id: &AccountId) -> PathBuf {
        self.dir.join("accounts").join(format!("{id}.json"))
    }

    pub fn load(&self, id: &AccountId) -> Result<Credentials, ChatGptError> {
        let path = self.account_path(id);
        let text = match fs::read_to_string(&path) {
            Ok(text) => text,
            Err(error) if error.kind() == io::ErrorKind::NotFound => {
                return Err(ChatGptError::UnknownAccount(id.to_string()));
            }
            Err(error) => return Err(storage(&path, error)),
        };
        serde_json::from_str(&text)
            .map_err(|error| corrupt(&path, error.to_string()))
    }

    /// Saves `credentials` under their id, replacing the old record whole.
    pub fn save(&self, credentials: &Credentials) -> Result<(), ChatGptError> {
        let path = self.account_path(&credentials.id());
        let text = serde_json::to_string_pretty(credentials)
            .expect("credentials serialize");
        write_private(&path, text.as_bytes())
            .map_err(|error| storage(&path, error))
    }

    /// Every saved registration, by label.
    pub fn accounts(&self) -> Result<Vec<Credentials>, ChatGptError> {
        let dir = self.dir.join("accounts");
        let entries =
            fs::read_dir(&dir).map_err(|error| storage(&dir, error))?;
        let mut accounts = Vec::new();
        for entry in entries {
            let path = entry.map_err(|error| storage(&dir, error))?.path();
            let id = path
                .extension()
                .is_some_and(|ext| ext == "json")
                .then(|| path.file_stem()?.to_str().and_then(AccountId::parse))
                .flatten();
            if let Some(id) = id {
                accounts.push(self.load(&id)?);
            }
        }
        accounts.sort_by(|a, b| a.label.cmp(&b.label));
        Ok(accounts)
    }

    pub fn active(&self) -> Result<Option<AccountId>, ChatGptError> {
        let path = self.dir.join("active");
        match fs::read_to_string(&path) {
            Ok(text) => Ok(AccountId::parse(&text)),
            Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(None),
            Err(error) => Err(storage(&path, error)),
        }
    }

    pub fn set_active(&self, id: &AccountId) -> Result<(), ChatGptError> {
        self.load(id)?;
        let path = self.dir.join("active");
        write_private(&path, id.as_str().as_bytes())
            .map_err(|error| storage(&path, error))
    }

    /// A label for a new record: its email, made distinct from the other
    /// accounts' labels with the client id's tail, and then with a count
    /// when another registration of that client has the email too.
    #[cfg(test)]
    pub(crate) fn label_for(
        &self,
        email: Option<&str>,
        client_id: &str,
        subject: &str,
    ) -> Result<String, ChatGptError> {
        let id = AccountId::new(client_id, subject);
        if let Ok(existing) = self.load(&id) {
            return Ok(existing.label);
        }
        let accounts = self.accounts()?;
        Ok(pick_label(email, client_id, subject, &accounts))
    }

    /// Async counterpart to [`Self::host_id`].
    pub async fn host_id_async(&self) -> Result<HostId, ChatGptError> {
        let path = self.dir.join("host.json");
        match self.read_host_async(&path).await {
            Ok(id) => return Ok(id),
            Err(ChatGptError::Storage { error, .. })
                if error.kind() == io::ErrorKind::NotFound => {}
            Err(other) => return Err(other),
        }
        let text = serde_json::to_string_pretty(&HostFile {
            ext_agent_host_id: HostId::new_uuid(),
        })
        .expect("a host file serializes");
        let temp = write_private_temp_async(&path, text.as_bytes())
            .await
            .map_err(|error| storage(&path, error))?;
        let linked = tokio::fs::hard_link(&temp, &path).await;
        let _ = tokio::fs::remove_file(&temp).await;
        match linked {
            Ok(()) => {}
            Err(error) if error.kind() == io::ErrorKind::AlreadyExists => {}
            Err(error) => return Err(storage(&path, error)),
        }
        self.read_host_async(&path).await
    }

    async fn read_host_async(
        &self,
        path: &Path,
    ) -> Result<HostId, ChatGptError> {
        let text = tokio::fs::read_to_string(path)
            .await
            .map_err(|error| storage(path, error))?;
        let file: HostFile = serde_json::from_str(&text)
            .map_err(|error| corrupt(path, error.to_string()))?;
        HostId::parse(file.ext_agent_host_id.as_str())
            .ok_or_else(|| corrupt(path, "not an accepted host id".into()))
    }

    /// Async counterpart to [`Self::load`].
    pub async fn load_async(
        &self,
        id: &AccountId,
    ) -> Result<Credentials, ChatGptError> {
        let path = self.account_path(id);
        let text = match tokio::fs::read_to_string(&path).await {
            Ok(text) => text,
            Err(error) if error.kind() == io::ErrorKind::NotFound => {
                return Err(ChatGptError::UnknownAccount(id.to_string()));
            }
            Err(error) => return Err(storage(&path, error)),
        };
        serde_json::from_str(&text)
            .map_err(|error| corrupt(&path, error.to_string()))
    }

    /// Async counterpart to [`Self::save`].
    pub async fn save_async(
        &self,
        credentials: &Credentials,
    ) -> Result<(), ChatGptError> {
        let path = self.account_path(&credentials.id());
        let text = serde_json::to_string_pretty(credentials)
            .expect("credentials serialize");
        write_private_async(&path, text.as_bytes())
            .await
            .map_err(|error| storage(&path, error))
    }

    /// Async counterpart to [`Self::accounts`].
    pub async fn accounts_async(
        &self,
    ) -> Result<Vec<Credentials>, ChatGptError> {
        let dir = self.dir.join("accounts");
        let mut entries = tokio::fs::read_dir(&dir)
            .await
            .map_err(|error| storage(&dir, error))?;
        let mut accounts = Vec::new();
        while let Some(entry) = entries
            .next_entry()
            .await
            .map_err(|error| storage(&dir, error))?
        {
            let path = entry.path();
            let id = path
                .extension()
                .is_some_and(|ext| ext == "json")
                .then(|| path.file_stem()?.to_str().and_then(AccountId::parse))
                .flatten();
            if let Some(id) = id {
                accounts.push(self.load_async(&id).await?);
            }
        }
        accounts.sort_by(|a, b| a.label.cmp(&b.label));
        Ok(accounts)
    }

    /// Async counterpart to [`Self::active`].
    pub async fn active_async(
        &self,
    ) -> Result<Option<AccountId>, ChatGptError> {
        let path = self.dir.join("active");
        match tokio::fs::read_to_string(&path).await {
            Ok(text) => Ok(AccountId::parse(&text)),
            Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(None),
            Err(error) => Err(storage(&path, error)),
        }
    }

    /// Async counterpart to [`Self::set_active`].
    pub async fn set_active_async(
        &self,
        id: &AccountId,
    ) -> Result<(), ChatGptError> {
        self.load_async(id).await?;
        let path = self.dir.join("active");
        write_private_async(&path, id.as_str().as_bytes())
            .await
            .map_err(|error| storage(&path, error))
    }

    pub(crate) async fn label_for_async(
        &self,
        email: Option<&str>,
        client_id: &str,
        subject: &str,
    ) -> Result<String, ChatGptError> {
        let id = AccountId::new(client_id, subject);
        if let Ok(existing) = self.load_async(&id).await {
            return Ok(existing.label);
        }
        let accounts = self.accounts_async().await?;
        Ok(pick_label(email, client_id, subject, &accounts))
    }

    /// Holds the account's lock file until the guard drops. Threads and
    /// processes that refresh or sign out the same account take turns.
    ///
    /// Uses `try_lock` + async sleep rather than blocking a `spawn_blocking`
    /// thread in `flock`, because the lock is held across network token
    /// refreshes and blocking OS threads would starve the blocking pool.
    pub(crate) async fn lock(
        &self,
        id: &AccountId,
    ) -> Result<AccountLock, ChatGptError> {
        let path = self.dir.join("accounts").join(format!("{id}.lock"));
        if let Some(parent) = path.parent() {
            create_private_dir_async(parent)
                .await
                .map_err(|error| storage(parent, error))?;
        }
        let mut options = tokio::fs::OpenOptions::new();
        options.read(true).write(true).create(true).truncate(false);
        #[cfg(unix)]
        options.mode(0o600);
        let file = options
            .open(&path)
            .await
            .map_err(|error| storage(&path, error))?
            .into_std()
            .await;
        loop {
            match file.try_lock() {
                Ok(()) => return Ok(AccountLock { _file: file }),
                Err(fs::TryLockError::WouldBlock) => {
                    tokio::time::sleep(Duration::from_millis(20)).await;
                }
                Err(fs::TryLockError::Error(error)) => {
                    return Err(storage(&path, error));
                }
            }
        }
    }
}

/// An account's lock file, locked; dropping it unlocks.
#[derive(Debug)]
pub(crate) struct AccountLock {
    _file: fs::File,
}

fn pick_label(
    email: Option<&str>,
    client_id: &str,
    subject: &str,
    accounts: &[Credentials],
) -> String {
    let base = email.unwrap_or(subject).to_owned();
    let taken =
        |label: &str| accounts.iter().any(|account| account.label == label);
    if !taken(&base) {
        return base;
    }
    let tail: String = client_id
        .chars()
        .rev()
        .take(6)
        .collect::<Vec<_>>()
        .into_iter()
        .rev()
        .collect();
    let mut label = format!("{base} ({tail})");
    let mut count = 2;
    while taken(&label) {
        label = format!("{base} ({tail} {count})");
        count += 1;
    }
    label
}

fn storage(path: &Path, error: io::Error) -> ChatGptError {
    ChatGptError::Storage {
        path: path.to_owned(),
        error,
    }
}

fn corrupt(path: &Path, message: String) -> ChatGptError {
    ChatGptError::Corrupt {
        path: path.to_owned(),
        message,
    }
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeMap;

    use hegel::generators as gs;

    use super::*;

    /// Registrations that share emails, client ids and the client ids'
    /// last six characters, so a label and its suffixed form both come up.
    const EMAILS: [Option<&str>; 2] = [Some("me@example.com"), None];
    const CLIENTS: [&str; 3] =
        ["oaiapp_abcdef", "oaiapp_xabcdef", "oaiapp_123456"];
    const SUBJECTS: [&str; 3] = ["me@example.com", "sub-b", "sub-c"];

    fn record(
        label: String,
        email: Option<&str>,
        client_id: &str,
        subject: &str,
    ) -> Credentials {
        Credentials {
            label,
            email: email.map(str::to_owned),
            issuer: "https://auth.openai.com".into(),
            subject: subject.into(),
            client_id: client_id.into(),
            ext_agent_host_id: HostId::new_uuid(),
            id_token: None,
            access_token: None,
            refresh_token: None,
            token_type: None,
            expires_in: None,
            expires_at: None,
            earliest_refresh_at: None,
            scopes: vec![],
            saved_at: "2026-10-09T00:00:00Z".into(),
        }
    }

    /// The property's shrunk case: three registrations of one client
    /// with one email are labelled apart, the third with a count.
    #[test]
    fn a_third_registration_with_one_email_gets_its_own_label() {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::open(dir.path()).unwrap();
        let email = Some("me@example.com");
        let client_id = "oaiapp_abcdef";
        let mut labels = Vec::new();
        for subject in SUBJECTS {
            let label = store.label_for(email, client_id, subject).unwrap();
            store
                .save(&record(label.clone(), email, client_id, subject))
                .unwrap();
            labels.push(label);
        }
        assert_eq!(
            labels,
            [
                "me@example.com",
                "me@example.com (abcdef)",
                "me@example.com (abcdef 2)",
            ]
        );
    }

    /// Whatever registrations sign in, in whatever order, a label is the
    /// one its record already has, or one no other saved account has:
    /// the labels stay distinct, as `Credentials::label` says.
    #[hegel::test(test_cases = 200)]
    fn a_new_accounts_label_is_unique(tc: hegel::TestCase) {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::open(dir.path()).unwrap();
        let mut model: BTreeMap<AccountId, String> = BTreeMap::new();
        let steps = tc.draw(gs::integers::<usize>().min_value(1).max_value(8));
        for _ in 0..steps {
            let email = tc.draw(gs::sampled_from(EMAILS.to_vec()));
            let client_id = tc.draw(gs::sampled_from(CLIENTS.to_vec()));
            let subject = tc.draw(gs::sampled_from(SUBJECTS.to_vec()));
            let id = AccountId::new(client_id, subject);
            let label = store.label_for(email, client_id, subject).unwrap();
            match model.get(&id) {
                Some(stored) => assert_eq!(&label, stored),
                None => assert!(
                    !model.values().any(|other| *other == label),
                    "{label:?} is taken in {model:?}"
                ),
            }
            store
                .save(&record(label.clone(), email, client_id, subject))
                .unwrap();
            model.insert(id, label);
        }
    }
}

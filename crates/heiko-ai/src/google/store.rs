//! Protected credential storage for Google AI Ultra sign-ins:
//!
//! ```text
//! $XDG_CONFIG_HOME/heiko/google/          0700
//!   active                                the active account's id
//!   reconsent                             present when last grant came back short
//!   accounts/<account_id>.json            AccountRecord, 0600 (atomic rename)
//! ```

use std::{
    fmt,
    io,
    path::{Path, PathBuf},
};

use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use super::GoogleError;
use crate::files::{
    create_private_dir_async,
    write_private_async,
    write_private_temp_async,
};

/// Stable, filesystem-safe identifier for a saved Google account, derived from
/// the validated OIDC `sub` claim.
#[derive(
    Debug, Clone, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize,
)]
#[serde(transparent)]
pub struct AccountId(String);

impl AccountId {
    /// Derives a collision-resistant, filename-safe id from a Google OIDC `sub`.
    pub fn from_subject(subject: &str) -> Self {
        let digest = Sha256::digest(subject.as_bytes());
        let hex: String =
            digest[..12].iter().map(|b| format!("{b:02x}")).collect();
        Self(format!("google-{hex}"))
    }

    /// Parses an id from user input or disk; rejects path separators, dots,
    /// and empty strings.
    pub fn parse(text: &str) -> Option<Self> {
        let text = text.trim();
        (!text.is_empty()
            && text.len() <= 128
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

/// OAuth tokens for a signed-in Google AI Ultra account.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Tokens {
    pub access_token: String,
    pub refresh_token: String,
    /// Access token expiry, milliseconds since the Unix epoch.
    pub expires_at_ms: i64,
    /// Optional refresh token expiry, milliseconds since the Unix epoch.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub refresh_expires_at_ms: Option<i64>,
    pub scope: String,
}

impl fmt::Debug for Tokens {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Tokens")
            .field("expires_at_ms", &self.expires_at_ms)
            .field("refresh_expires_at_ms", &self.refresh_expires_at_ms)
            .field("scope", &self.scope)
            .finish_non_exhaustive()
    }
}

/// Persisted RFC 9449 DPoP binding for a Google AI Ultra account.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DpopBinding {
    /// Base64url-encoded PKCS#8 DER EC P-256 private key.
    pub pkcs8_b64: String,
    /// Most recent `DPoP-Nonce` returned by Google's token endpoint.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub nonce: Option<String>,
}

impl fmt::Debug for DpopBinding {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("DpopBinding")
            .field("has_nonce", &self.nonce.is_some())
            .finish_non_exhaustive()
    }
}

/// One saved Google AI Ultra account record.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AccountRecord {
    pub subject: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub email: Option<String>,
    pub label: String,
    pub client_id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tokens: Option<Tokens>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub dpop: Option<DpopBinding>,
}

impl AccountRecord {
    pub fn id(&self) -> AccountId {
        AccountId::from_subject(&self.subject)
    }

    pub fn is_signed_in(&self) -> bool {
        self.tokens.is_some() && self.dpop.is_some()
    }
}

/// An account's lock, held until dropped ([`Store::lock`]).
pub(crate) struct AccountLock {
    _file: std::fs::File,
}

/// Directory-backed store for Google AI Ultra accounts.
#[derive(Debug, Clone)]
pub struct Store {
    root: PathBuf,
}

impl Store {
    /// Opens an existing or new store at `root` without creating files yet.
    pub fn at(root: impl Into<PathBuf>) -> Self {
        Self { root: root.into() }
    }

    /// Creates `$root` and `$root/accounts` with `0700` permissions.
    pub async fn open_async(root: impl Into<PathBuf>) -> io::Result<Self> {
        let store = Self::at(root);
        create_private_dir_async(&store.root).await?;
        create_private_dir_async(&store.accounts_dir()).await?;
        Ok(store)
    }

    pub fn root(&self) -> &Path {
        &self.root
    }

    fn accounts_dir(&self) -> PathBuf {
        self.root.join("accounts")
    }

    fn account_path(&self, id: &AccountId) -> PathBuf {
        self.accounts_dir().join(format!("{}.json", id.as_str()))
    }

    fn active_path(&self) -> PathBuf {
        self.root.join("active")
    }

    fn reconsent_path(&self) -> PathBuf {
        self.root.join("reconsent")
    }

    /// Holds `id`'s lock file until the guard drops: instances and
    /// processes that refresh or sign out the same account take turns,
    /// so one refresh token is never sent twice. Polls `try_lock` with
    /// an async sleep, as the lock is held across a network refresh.
    pub(crate) async fn lock(
        &self,
        id: &AccountId,
    ) -> Result<AccountLock, GoogleError> {
        create_private_dir_async(&self.accounts_dir()).await?;
        let path = self.accounts_dir().join(format!("{}.lock", id.as_str()));
        let mut options = tokio::fs::OpenOptions::new();
        options.read(true).write(true).create(true).truncate(false);
        #[cfg(unix)]
        options.mode(0o600);
        let file = options.open(&path).await?.into_std().await;
        loop {
            match file.try_lock() {
                Ok(()) => return Ok(AccountLock { _file: file }),
                Err(std::fs::TryLockError::WouldBlock) => {
                    tokio::time::sleep(std::time::Duration::from_millis(20))
                        .await;
                }
                Err(std::fs::TryLockError::Error(error)) => {
                    return Err(error.into());
                }
            }
        }
    }

    /// Atomically saves `record` with `0600` permissions.
    pub async fn save_account(
        &self,
        record: &AccountRecord,
    ) -> Result<(), GoogleError> {
        create_private_dir_async(&self.accounts_dir()).await?;
        let bytes = serde_json::to_vec_pretty(record)?;
        let path = self.account_path(&record.id());
        let tmp =
            write_private_temp_async(&self.accounts_dir(), &bytes).await?;
        tokio::fs::rename(&tmp, &path).await?;
        Ok(())
    }

    /// Loads one account record by `id`, or `None` if not found.
    pub async fn load_account(
        &self,
        id: &AccountId,
    ) -> Result<Option<AccountRecord>, GoogleError> {
        let path = self.account_path(id);
        match tokio::fs::read(&path).await {
            Ok(bytes) => Ok(Some(serde_json::from_slice(&bytes)?)),
            Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(None),
            Err(error) => Err(error.into()),
        }
    }

    /// Lists all saved accounts, sorted by label then subject.
    pub async fn accounts(&self) -> Result<Vec<AccountRecord>, GoogleError> {
        let dir = self.accounts_dir();
        let mut entries = match tokio::fs::read_dir(&dir).await {
            Ok(entries) => entries,
            Err(error) if error.kind() == io::ErrorKind::NotFound => {
                return Ok(Vec::new());
            }
            Err(error) => return Err(error.into()),
        };
        let mut records = Vec::new();
        while let Some(entry) = entries.next_entry().await? {
            let path = entry.path();
            if path.extension().and_then(|ext| ext.to_str()) != Some("json") {
                continue;
            }
            if let Ok(bytes) = tokio::fs::read(&path).await
                && let Ok(record) =
                    serde_json::from_slice::<AccountRecord>(&bytes)
            {
                records.push(record);
            }
        }
        records.sort_by(|a, b| {
            a.label
                .cmp(&b.label)
                .then_with(|| a.subject.cmp(&b.subject))
        });
        Ok(records)
    }

    /// Returns the active account id, if one is set and valid.
    pub async fn active_async(&self) -> Result<Option<AccountId>, GoogleError> {
        match tokio::fs::read_to_string(self.active_path()).await {
            Ok(contents) => Ok(AccountId::parse(&contents)),
            Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(None),
            Err(error) => Err(error.into()),
        }
    }

    /// Sets the active account id atomically.
    pub async fn set_active_async(
        &self,
        id: &AccountId,
    ) -> Result<(), GoogleError> {
        create_private_dir_async(&self.root).await?;
        write_private_async(&self.active_path(), id.as_str().as_bytes())
            .await?;
        Ok(())
    }

    /// Clears the active account marker.
    pub async fn clear_active_async(&self) -> Result<(), GoogleError> {
        match tokio::fs::remove_file(self.active_path()).await {
            Ok(()) => Ok(()),
            Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(()),
            Err(error) => Err(error.into()),
        }
    }

    /// Whether the previous sign-in came back short (missing scope or refresh
    /// token), so the next sign-in should force `prompt=consent`.
    pub async fn needs_reconsent_async(&self) -> bool {
        tokio::fs::metadata(self.reconsent_path()).await.is_ok()
    }

    /// Sets or clears the local re-consent marker.
    pub async fn set_reconsent_async(
        &self,
        needed: bool,
    ) -> Result<(), GoogleError> {
        if needed {
            create_private_dir_async(&self.root).await?;
            write_private_async(&self.reconsent_path(), b"1").await?;
        } else {
            match tokio::fs::remove_file(self.reconsent_path()).await {
                Ok(()) => {}
                Err(error) if error.kind() == io::ErrorKind::NotFound => {}
                Err(error) => return Err(error.into()),
            }
        }
        Ok(())
    }
}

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

use super::GoogleError;
pub(crate) use crate::files::AccountLock;
pub use crate::files::{AccountId, AccountStore, SavedAccount};
use crate::files::{
    DirAccountStore,
    DirStoreError,
    create_private_dir_async,
    remove_if_exists_async,
    write_private_async,
};

impl From<DirStoreError> for GoogleError {
    fn from(err: DirStoreError) -> Self {
        match err {
            DirStoreError::Io { error, .. } => Self::Io(error),
            DirStoreError::Corrupt { error, .. } => Self::Json(error),
        }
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

impl SavedAccount for AccountRecord {
    fn id(&self) -> AccountId {
        AccountId::from_subject(&self.subject)
    }

    fn label(&self) -> &str {
        &self.label
    }

    fn is_signed_in(&self) -> bool {
        self.tokens.is_some() && self.dpop.is_some()
    }
}

/// Directory-backed store for Google AI Ultra accounts.
#[derive(Debug, Clone)]
pub struct Store {
    inner: DirAccountStore<AccountRecord>,
}

impl Store {
    /// Creates `$root` and `$root/accounts` with `0700` permissions.
    pub async fn open_async(root: impl Into<PathBuf>) -> io::Result<Self> {
        Ok(Self {
            inner: DirAccountStore::open_async(root).await?,
        })
    }

    pub fn root(&self) -> &Path {
        self.inner.root()
    }

    fn reconsent_path(&self) -> PathBuf {
        self.root().join("reconsent")
    }

    /// Holds `id`'s lock file until the guard drops: instances and
    /// processes that refresh or sign out the same account take turns,
    /// so one refresh token is never sent twice.
    pub(crate) async fn lock(
        &self,
        id: &AccountId,
    ) -> Result<AccountLock, GoogleError> {
        Ok(self.inner.lock(id).await?)
    }

    /// Atomically saves `record` with `0600` permissions.
    pub async fn save(
        &self,
        record: &AccountRecord,
    ) -> Result<(), GoogleError> {
        Ok(self.inner.save(record).await?)
    }

    /// Synchronously loads one account record by `id`, or `None` if not found.
    pub fn load(
        &self,
        id: &AccountId,
    ) -> Result<Option<AccountRecord>, GoogleError> {
        Ok(self.inner.load(id)?)
    }

    /// Synchronously returns the active account id, if one is set and valid.
    pub fn active(&self) -> Result<Option<AccountId>, GoogleError> {
        Ok(self.inner.active()?)
    }

    /// Clears the active account marker.
    pub async fn clear_active(&self) -> Result<(), GoogleError> {
        Ok(self.inner.clear_active().await?)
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
            create_private_dir_async(self.root()).await?;
            write_private_async(&self.reconsent_path(), b"1").await?;
        } else {
            remove_if_exists_async(&self.reconsent_path()).await?;
        }
        Ok(())
    }
}

impl AccountStore for Store {
    type Record = AccountRecord;
    type Error = GoogleError;

    fn at(root: impl Into<PathBuf>) -> Self {
        Self {
            inner: DirAccountStore::at(root),
        }
    }

    /// Sorted by label, then subject.
    async fn accounts(&self) -> Result<Vec<AccountRecord>, GoogleError> {
        let mut records = self.inner.accounts().await?;
        records.sort_by(|a, b| {
            a.label
                .cmp(&b.label)
                .then_with(|| a.subject.cmp(&b.subject))
        });
        Ok(records)
    }

    async fn load_async(
        &self,
        id: &AccountId,
    ) -> Result<Option<AccountRecord>, GoogleError> {
        Ok(self.inner.load_async(id).await?)
    }

    async fn active_async(&self) -> Result<Option<AccountId>, GoogleError> {
        Ok(self.inner.active_async().await?)
    }

    /// Written atomically.
    async fn set_active(&self, id: &AccountId) -> Result<(), GoogleError> {
        Ok(self.inner.set_active(id).await?)
    }
}

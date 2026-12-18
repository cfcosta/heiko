//! Protected local storage for OpenRouter OAuth API keys and saved accounts
//! (`0700` directory, `0600` atomic JSON files).

use std::{
    fmt,
    io,
    path::{Path, PathBuf},
};

use serde::{Deserialize, Serialize};

use crate::files::DirAccountStore;
pub use crate::files::{AccountId, AccountStore, SavedAccount};

/// One saved OpenRouter sign-in record.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AccountRecord {
    pub id: AccountId,
    pub label: String,
    pub api_key: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub user_id: Option<String>,
}

impl fmt::Debug for AccountRecord {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("AccountRecord")
            .field("id", &self.id)
            .field("label", &self.label)
            .field("user_id", &self.user_id)
            .finish_non_exhaustive()
    }
}

impl SavedAccount for AccountRecord {
    fn id(&self) -> AccountId {
        self.id.clone()
    }

    fn label(&self) -> &str {
        &self.label
    }

    fn is_signed_in(&self) -> bool {
        !self.api_key.trim().is_empty()
    }
}

/// Directory-backed store for OpenRouter accounts (`<config>/openrouter/`).
#[derive(Debug, Clone)]
pub struct Store {
    inner: DirAccountStore<AccountRecord>,
}

impl Store {
    pub async fn open_async(root: impl Into<PathBuf>) -> io::Result<Self> {
        Ok(Self {
            inner: DirAccountStore::open_async(root).await?,
        })
    }

    pub fn root(&self) -> &Path {
        self.inner.root()
    }

    pub async fn save(&self, record: &AccountRecord) -> io::Result<()> {
        Ok(self.inner.save(record).await?)
    }

    /// Synchronously loads one account record by `id`, or `None` if not
    /// found.
    pub fn load(&self, id: &AccountId) -> io::Result<Option<AccountRecord>> {
        Ok(self.inner.load(id)?)
    }

    pub async fn remove(&self, id: &AccountId) -> io::Result<()> {
        Ok(self.inner.remove(id).await?)
    }

    pub fn active(&self) -> io::Result<Option<AccountId>> {
        Ok(self.inner.active()?)
    }

    /// Leaves no account in use.
    pub async fn clear_active(&self) -> io::Result<()> {
        Ok(self.inner.clear_active().await?)
    }
}

impl AccountStore for Store {
    type Record = AccountRecord;
    type Error = io::Error;

    fn at(root: impl Into<PathBuf>) -> Self {
        Self {
            inner: DirAccountStore::at(root),
        }
    }

    /// Sorted by id.
    async fn accounts(&self) -> io::Result<Vec<AccountRecord>> {
        let mut out = self.inner.accounts().await?;
        out.sort_by(|a, b| a.id.as_str().cmp(b.id.as_str()));
        Ok(out)
    }

    async fn load_async(
        &self,
        id: &AccountId,
    ) -> io::Result<Option<AccountRecord>> {
        Ok(self.inner.load_async(id).await?)
    }

    async fn active_async(&self) -> io::Result<Option<AccountId>> {
        Ok(self.inner.active_async().await?)
    }

    async fn set_active(&self, id: &AccountId) -> io::Result<()> {
        Ok(self.inner.set_active(id).await?)
    }
}

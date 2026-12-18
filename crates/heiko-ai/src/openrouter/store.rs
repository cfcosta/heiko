//! Protected local storage for OpenRouter OAuth API keys and saved accounts
//! (`0700` directory, `0600` atomic JSON files).

use std::{
    fmt,
    io,
    path::{Path, PathBuf},
};

use serde::{Deserialize, Serialize};

pub use crate::files::{AccountId, AccountStore, SavedAccount};
use crate::files::{
    create_private_dir_async,
    ignore_not_found,
    load_json_entries_async,
    remove_if_exists_async,
    write_private_async,
};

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

#[derive(Debug, Default, Serialize, Deserialize)]
struct ActiveFile {
    account: Option<AccountId>,
}

/// Directory-backed store for OpenRouter accounts (`<config>/openrouter/`).
#[derive(Debug, Clone)]
pub struct Store {
    root: PathBuf,
}

impl Store {
    pub async fn open_async(root: impl Into<PathBuf>) -> io::Result<Self> {
        let root = root.into();
        create_private_dir_async(&root).await?;
        Ok(Self { root })
    }

    pub fn root(&self) -> &Path {
        &self.root
    }

    fn account_path(&self, id: &AccountId) -> PathBuf {
        self.root.join(format!("account-{}.json", id.as_str()))
    }

    fn active_path(&self) -> PathBuf {
        self.root.join("active.json")
    }

    pub async fn save(&self, record: &AccountRecord) -> io::Result<()> {
        self.write_json_private(self.account_path(&record.id), record)
            .await
    }

    /// Synchronously loads one account record by `id`, or `None` if not
    /// found.
    pub fn load(&self, id: &AccountId) -> io::Result<Option<AccountRecord>> {
        read_json_sync(&self.account_path(id))
    }

    pub async fn remove(&self, id: &AccountId) -> io::Result<()> {
        remove_if_exists_async(&self.account_path(id)).await
    }

    pub fn active(&self) -> io::Result<Option<AccountId>> {
        Ok(read_json_sync::<ActiveFile>(&self.active_path())?
            .and_then(|file| file.account))
    }

    /// Leaves no account in use: the active file stays, naming none.
    pub async fn clear_active(&self) -> io::Result<()> {
        let active = ActiveFile { account: None };
        self.write_json_private(self.active_path(), &active).await
    }

    async fn write_json_private<T: Serialize>(
        &self,
        path: PathBuf,
        value: &T,
    ) -> io::Result<()> {
        let bytes = serde_json::to_vec_pretty(value)
            .map_err(|e| io::Error::new(io::ErrorKind::InvalidData, e))?;
        write_private_async(&path, &bytes).await
    }
}

impl AccountStore for Store {
    type Record = AccountRecord;
    type Error = io::Error;

    fn at(root: impl Into<PathBuf>) -> Self {
        Self { root: root.into() }
    }

    /// Sorted by id.
    async fn accounts(&self) -> io::Result<Vec<AccountRecord>> {
        let mut out: Vec<AccountRecord> =
            load_json_entries_async(&self.root, |name| {
                name.starts_with("account-") && name.ends_with(".json")
            })
            .await?;
        out.sort_by(|a, b| a.id.as_str().cmp(b.id.as_str()));
        Ok(out)
    }

    async fn load_async(
        &self,
        id: &AccountId,
    ) -> io::Result<Option<AccountRecord>> {
        read_json_async(&self.account_path(id)).await
    }

    async fn active_async(&self) -> io::Result<Option<AccountId>> {
        Ok(read_json_async::<ActiveFile>(&self.active_path())
            .await?
            .and_then(|file| file.account))
    }

    async fn set_active(&self, id: &AccountId) -> io::Result<()> {
        let active = ActiveFile {
            account: Some(id.clone()),
        };
        self.write_json_private(self.active_path(), &active).await
    }
}

fn parse_json<T: for<'de> Deserialize<'de>>(bytes: &[u8]) -> io::Result<T> {
    serde_json::from_slice(bytes)
        .map_err(|e| io::Error::new(io::ErrorKind::InvalidData, e))
}

fn read_json_sync<T: for<'de> Deserialize<'de>>(
    path: &Path,
) -> io::Result<Option<T>> {
    ignore_not_found(std::fs::read(path))?
        .map(|bytes| parse_json(&bytes))
        .transpose()
}

async fn read_json_async<T: for<'de> Deserialize<'de>>(
    path: &Path,
) -> io::Result<Option<T>> {
    ignore_not_found(tokio::fs::read(path).await)?
        .map(|bytes| parse_json(&bytes))
        .transpose()
}

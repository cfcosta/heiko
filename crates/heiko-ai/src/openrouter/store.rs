//! Protected local storage for OpenRouter OAuth API keys and saved accounts
//! (`0700` directory, `0600` atomic JSON files).

use std::{
    fmt,
    io,
    path::{Path, PathBuf},
};

use serde::{Deserialize, Serialize};

pub use crate::files::AccountId;
use crate::files::{create_private_dir_async, write_private_async};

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

impl AccountRecord {
    pub fn is_signed_in(&self) -> bool {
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
    pub fn at(root: impl Into<PathBuf>) -> Self {
        Self { root: root.into() }
    }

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

    pub async fn load(
        &self,
        id: &AccountId,
    ) -> io::Result<Option<AccountRecord>> {
        read_json_async(&self.account_path(id)).await
    }

    pub fn load_sync(
        &self,
        id: &AccountId,
    ) -> io::Result<Option<AccountRecord>> {
        read_json_sync(&self.account_path(id))
    }

    pub async fn remove(&self, id: &AccountId) -> io::Result<()> {
        let path = self.account_path(id);
        match tokio::fs::remove_file(&path).await {
            Ok(()) => Ok(()),
            Err(err) if err.kind() == io::ErrorKind::NotFound => Ok(()),
            Err(err) => Err(err),
        }
    }

    pub async fn accounts(&self) -> io::Result<Vec<AccountRecord>> {
        let mut out = Vec::new();
        let mut entries = match tokio::fs::read_dir(&self.root).await {
            Ok(entries) => entries,
            Err(err) if err.kind() == io::ErrorKind::NotFound => {
                return Ok(out);
            }
            Err(err) => return Err(err),
        };
        while let Some(entry) = entries.next_entry().await? {
            let name = entry.file_name();
            let Some(name) = name.to_str() else {
                continue;
            };
            if !name.starts_with("account-") || !name.ends_with(".json") {
                continue;
            }
            if let Ok(bytes) = tokio::fs::read(entry.path()).await
                && let Ok(record) =
                    serde_json::from_slice::<AccountRecord>(&bytes)
            {
                out.push(record);
            }
        }
        out.sort_by(|a, b| a.id.as_str().cmp(b.id.as_str()));
        Ok(out)
    }

    pub fn active(&self) -> io::Result<Option<AccountId>> {
        Ok(read_json_sync::<ActiveFile>(&self.active_path())?
            .and_then(|file| file.account))
    }

    pub async fn active_async(&self) -> io::Result<Option<AccountId>> {
        Ok(read_json_async::<ActiveFile>(&self.active_path())
            .await?
            .and_then(|file| file.account))
    }

    pub async fn set_active(&self, id: Option<&AccountId>) -> io::Result<()> {
        let active = ActiveFile {
            account: id.cloned(),
        };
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

fn parse_json<T: for<'de> Deserialize<'de>>(bytes: &[u8]) -> io::Result<T> {
    serde_json::from_slice(bytes)
        .map_err(|e| io::Error::new(io::ErrorKind::InvalidData, e))
}

fn read_json_sync<T: for<'de> Deserialize<'de>>(
    path: &Path,
) -> io::Result<Option<T>> {
    match std::fs::read(path) {
        Ok(bytes) => Ok(Some(parse_json(&bytes)?)),
        Err(err) if err.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(err) => Err(err),
    }
}

async fn read_json_async<T: for<'de> Deserialize<'de>>(
    path: &Path,
) -> io::Result<Option<T>> {
    match tokio::fs::read(path).await {
        Ok(bytes) => Ok(Some(parse_json(&bytes)?)),
        Err(err) if err.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(err) => Err(err),
    }
}

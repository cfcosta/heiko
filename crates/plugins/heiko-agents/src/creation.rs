//! Durable progress from the authorized, non-repeatable agent creation path.

use std::{
    path::{Path, PathBuf},
    sync::Arc,
};

use heiko_ai::files::{AccountLock, write_private};
use heiko_ui_client::operation::create::Frozen;
use heiko_ui_plugin::{CreatedRepo, client_services::Origin};
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Step {
    Settings,
    Chat,
    FirstTurn,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Created {
    pub repository: CreatedRepo,
    pub chat: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Recovery {
    NotStarted,
    Unknown,
    Partial {
        repository: CreatedRepo,
        chat: Option<String>,
        step: Step,
    },
    Complete(Created),
}

#[derive(Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub(super) enum Stage {
    Reserved,
    MakingRepository,
    SavingSettings(CreatedRepo),
    OpeningChat(CreatedRepo),
    StartingTurn(Created),
    Complete(Created),
}

impl Stage {
    fn recovered(self) -> Recovery {
        match self {
            Self::Reserved => Recovery::NotStarted,
            Self::MakingRepository => Recovery::Unknown,
            Self::SavingSettings(repository) => Recovery::Partial {
                repository,
                chat: None,
                step: Step::Settings,
            },
            Self::OpeningChat(repository) => Recovery::Partial {
                repository,
                chat: None,
                step: Step::Chat,
            },
            Self::StartingTurn(Created { repository, chat }) => {
                Recovery::Partial {
                    repository,
                    chat: Some(chat),
                    step: Step::FirstTurn,
                }
            }
            Self::Complete(result) => Recovery::Complete(result),
        }
    }
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Record {
    hash: [u8; 32],
    stage: Stage,
}

pub(super) struct Journal {
    path: PathBuf,
    hash: [u8; 32],
    lock: Arc<AccountLock>,
}

impl Journal {
    pub(super) async fn enter(
        dir: &Path,
        origin: &Origin,
        request: &Frozen,
    ) -> anyhow::Result<Self> {
        let path = path(dir, origin, request)?;
        let lock = tokio::time::timeout(
            std::time::Duration::from_secs(2),
            AccountLock::acquire(&path.with_extension("lock")),
        )
        .await??;
        let hash = request.hash();
        anyhow::ensure!(
            read(&path, hash).await?.is_none(),
            "Agent creation was already recorded",
        );
        let journal = Self {
            path,
            hash,
            lock: Arc::new(lock),
        };
        journal.save(Stage::Reserved).await?;
        Ok(journal)
    }

    pub(super) async fn save(&self, stage: Stage) -> anyhow::Result<()> {
        let bytes = serde_json::to_vec(&Record {
            hash: self.hash,
            stage,
        })?;
        let path = self.path.clone();
        // Keep the lock even when the caller is cancelled while a file write is running.
        let lock = Arc::clone(&self.lock);
        tokio::task::spawn_blocking(move || -> std::io::Result<()> {
            let _guard = lock;
            write_private(&path, &bytes)?;
            #[cfg(unix)]
            if let Some(parent) = path.parent() {
                std::fs::File::open(parent)?.sync_all()?;
            }
            Ok(())
        })
        .await??;
        Ok(())
    }

    pub(super) async fn recover(
        root: &Path,
        origin: &Origin,
        request: &Frozen,
    ) -> anyhow::Result<Recovery> {
        Ok(read(&path(root, origin, request)?, request.hash())
            .await?
            .map_or(Recovery::NotStarted, Stage::recovered))
    }
}

fn path(
    root: &Path,
    origin: &Origin,
    request: &Frozen,
) -> anyhow::Result<PathBuf> {
    let scope = serde_json::to_value((
        &origin.host,
        &origin.principal,
        origin.package.as_str(),
        request.request().id,
    ))?;
    let digest = crate::resource::digest(&scope);
    Ok(root.join(format!("{digest}.json")))
}

async fn read(path: &Path, hash: [u8; 32]) -> anyhow::Result<Option<Stage>> {
    let bytes = match tokio::fs::read(path).await {
        Ok(bytes) => bytes,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            return Ok(None);
        }
        Err(error) => return Err(error.into()),
    };
    let record: Record = serde_json::from_slice(&bytes)?;
    anyhow::ensure!(record.hash == hash, "Agent creation changed payload");
    Ok(Some(record.stage))
}

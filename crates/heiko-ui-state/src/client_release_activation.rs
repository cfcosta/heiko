//! Durable local pointer for a client release whose archive and first frame passed staging.

use std::{
    fs::File,
    io::{self, Read},
    path::{Path, PathBuf},
    sync::{
        Arc,
        atomic::{AtomicU64, Ordering},
    },
};

use heiko_ai::files::{AccountLock, write_private};
use heiko_ui_client::{
    bundle::Verified,
    release::{MAX_NOTICE_BYTES, Notice},
};
use serde::{Deserialize, Serialize};

use crate::client_release_cache::{Cache, Key};

const FORMAT: u32 = 1;
const MAX_POINTER_BYTES: usize = 2 * MAX_NOTICE_BYTES + 128;

#[derive(Default, Clone)]
pub struct Epoch(Arc<AtomicU64>);

impl Epoch {
    /// A new offer, approval, pairing or choice expires any pending swap.
    pub fn advance(&self) -> Ticket {
        let revision = self.0.fetch_add(1, Ordering::AcqRel) + 1;
        Ticket {
            epoch: self.clone(),
            revision,
        }
    }
}

#[derive(Clone)]
pub struct Ticket {
    epoch: Epoch,
    revision: u64,
}

impl Ticket {
    pub fn is_current(&self) -> bool {
        self.epoch.0.load(Ordering::Acquire) == self.revision
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Pointer {
    format: u32,
    notice: Notice,
    previous: Option<Notice>,
}

pub struct Candidate {
    pointer: Pointer,
    archive: Verified,
}

impl Candidate {
    pub fn notice(&self) -> &Notice {
        &self.pointer.notice
    }

    pub fn archive(&self) -> &Verified {
        &self.archive
    }
}

#[derive(Clone)]
pub struct Store {
    dir: PathBuf,
    cache: Cache,
}

impl Store {
    pub fn at(dir: &Path) -> Self {
        Self {
            dir: dir.to_owned(),
            cache: Cache::at(dir),
        }
    }

    pub async fn candidate(
        &self,
        host: &str,
        notice: Notice,
    ) -> io::Result<Candidate> {
        notice.validate(host).map_err(invalid)?;
        let key = Key::for_notice(&notice)
            .ok_or_else(|| invalid("release has been withdrawn"))?;
        let archive = self
            .cache
            .ready_for_notice(key, notice.clone())
            .await?
            .ok_or_else(|| {
            io::Error::new(
                io::ErrorKind::NotFound,
                "release is still downloading",
            )
        })?;
        Ok(Candidate {
            pointer: Pointer {
                format: FORMAT,
                notice,
                previous: None,
            },
            archive,
        })
    }

    /// Used at startup before staging another first frame. The caller checks
    /// the current approval and latest trusted policy before publishing it.
    pub async fn reopen(&self, host: &str) -> io::Result<Option<Candidate>> {
        let dir = self.dir.clone();
        let stored = tokio::task::spawn_blocking(move || read_pointer(&dir))
            .await
            .map_err(io::Error::other)??;
        let Some(stored) = stored else {
            return Ok(None);
        };
        if stored.format != FORMAT {
            return Err(invalid("unsupported active client pointer"));
        }
        self.candidate(host, stored.notice).await.map(Some)
    }

    /// Commits a candidate after its first frame was staged. Callers check
    /// the same ticket again before putting that frame on screen.
    pub async fn commit(
        &self,
        candidate: &Candidate,
        ticket: Ticket,
    ) -> io::Result<bool> {
        self.commit_value(
            Some(candidate.pointer.clone()),
            ticket,
            write_private,
        )
        .await
    }

    pub async fn recover(&self, ticket: Ticket) -> io::Result<bool> {
        self.commit_value(None, ticket, write_private).await
    }

    async fn commit_value(
        &self,
        mut next: Option<Pointer>,
        ticket: Ticket,
        write: impl FnOnce(&Path, &[u8]) -> io::Result<()> + Send + 'static,
    ) -> io::Result<bool> {
        let lock =
            AccountLock::acquire(&self.dir.join("client-active.lock")).await?;
        if !ticket.is_current() {
            return Ok(false);
        }
        let dir = self.dir.clone();
        let previous =
            tokio::task::spawn_blocking(move || match read_pointer(&dir) {
                Err(error) if error.kind() == io::ErrorKind::InvalidData => {
                    Ok(None)
                }
                other => other,
            })
            .await
            .map_err(io::Error::other)??;
        if let Some(next) = &mut next {
            let key = Key::for_notice(&next.notice)
                .ok_or_else(|| invalid("release has been withdrawn"))?;
            let keep = previous
                .iter()
                .flat_map(|prior| {
                    std::iter::once(&prior.notice).chain(&prior.previous)
                })
                .filter_map(Key::for_notice)
                .collect();
            self.cache.protect_ready(key, keep).await?;
            next.previous = previous.as_ref().and_then(|prior| {
                if Key::for_notice(&prior.notice)
                    == Key::for_notice(&next.notice)
                {
                    prior.previous.clone()
                } else {
                    Some(prior.notice.clone())
                }
            });
        }
        let path = pointer_path(&self.dir);
        tokio::task::spawn_blocking(move || {
            let _lock = lock;
            if !ticket.is_current() {
                return Ok(false);
            }
            let data = serde_json::to_vec(&next).map_err(invalid)?;
            write(&path, &data)?;
            if ticket.is_current() {
                return Ok(true);
            }
            write_private(
                &path,
                &serde_json::to_vec(&previous).map_err(invalid)?,
            )?;
            Ok(false)
        })
        .await
        .map_err(io::Error::other)?
    }
}

fn pointer_path(dir: &Path) -> PathBuf {
    dir.join("client-active.json")
}

fn read_pointer(dir: &Path) -> io::Result<Option<Pointer>> {
    let file = match File::open(pointer_path(dir)) {
        Ok(file) => file,
        Err(error) if error.kind() == io::ErrorKind::NotFound => {
            return Ok(None);
        }
        Err(error) => return Err(error),
    };
    let mut data = Vec::new();
    file.take(MAX_POINTER_BYTES as u64 + 1)
        .read_to_end(&mut data)?;
    if data.len() > MAX_POINTER_BYTES {
        return Err(invalid("active client pointer exceeds its size limit"));
    }
    serde_json::from_slice(&data).map_err(invalid)
}

fn invalid(error: impl ToString) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, error.to_string())
}

#[cfg(test)]
mod tests {
    use heiko_ui_client::{ApiVersion, PackageId, release};

    use super::*;

    #[tokio::test]
    async fn client_release_activate_rejects_stale_pointer_writes_at_the_rename()
     {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::at(dir.path());
        let path = pointer_path(dir.path());
        let first = Pointer {
            format: FORMAT,
            notice: Notice {
                format: release::FORMAT,
                host: "desk".into(),
                generation: 1.try_into().unwrap(),
                package: PackageId::new("layout"),
                publisher: "owner".into(),
                release: release::Release::Published {
                    digest: "a".repeat(64),
                    bytes: 100,
                    api: ApiVersion::V1,
                    grants: Vec::new(),
                    services: Default::default(),
                },
            },
            previous: None,
        };
        write_private(&path, &serde_json::to_vec(&first).unwrap()).unwrap();
        let epoch = Epoch::default();
        let expired = epoch.advance();
        epoch.advance();
        assert!(
            !store
                .commit_value(None, expired, |_, _| panic!(
                    "an expired swap attempted a write"
                ))
                .await
                .unwrap()
        );
        assert_eq!(read_pointer(dir.path()).unwrap(), Some(first.clone()));

        let ticket = epoch.advance();
        let broken = store
            .commit_value(None, ticket, |_, _| {
                Err(io::Error::other("before rename"))
            })
            .await;
        assert_eq!(broken.unwrap_err().to_string(), "before rename");
        assert_eq!(read_pointer(dir.path()).unwrap(), Some(first.clone()));

        let ticket = epoch.advance();
        let superseded = epoch.clone();
        assert!(
            !store
                .commit_value(None, ticket, move |path, data| {
                    write_private(path, data)?;
                    superseded.advance();
                    Ok(())
                })
                .await
                .unwrap()
        );
        assert_eq!(read_pointer(dir.path()).unwrap(), Some(first));
        assert!(store.recover(epoch.advance()).await.unwrap());
        assert!(read_pointer(dir.path()).unwrap().is_none());
    }
}

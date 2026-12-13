//! Durable local pointer for a client release whose archive and first frame passed staging.

use std::{
    collections::BTreeSet,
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

fn pointer_keys(pointer: Option<&Pointer>) -> BTreeSet<Key> {
    pointer
        .into_iter()
        .flat_map(|pointer| {
            std::iter::once(&pointer.notice).chain(&pointer.previous)
        })
        .filter_map(Key::for_notice)
        .collect()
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
        let _lock =
            AccountLock::acquire(&self.dir.join("client-active.lock")).await?;
        let stored = self.read_active().await?;
        if let Some(pointer) = &stored {
            if pointer.format != FORMAT {
                return Err(invalid("unsupported active client pointer"));
            }
            pointer.notice.validate(host).map_err(invalid)?;
        }
        self.reconcile_protection(stored.as_ref()).await;
        let Some(stored) = stored else {
            return Ok(None);
        };
        self.candidate(host, stored.notice).await.map(Some)
    }

    pub async fn previous_notice(
        &self,
        host: &str,
    ) -> io::Result<Option<Notice>> {
        let Some(pointer) = self.read_active().await? else {
            return Ok(None);
        };
        if pointer.format != FORMAT {
            return Err(invalid("unsupported active client pointer"));
        }
        pointer.notice.validate(host).map_err(invalid)?;
        if let Some(previous) = &pointer.previous {
            previous.validate(host).map_err(invalid)?;
        }
        Ok(pointer.previous)
    }

    async fn read_active(&self) -> io::Result<Option<Pointer>> {
        let dir = self.dir.clone();
        tokio::task::spawn_blocking(move || read_pointer(&dir))
            .await
            .map_err(io::Error::other)?
    }

    async fn reconcile_protection(&self, pointer: Option<&Pointer>) {
        // The pointer is durable already. A failed cleanup leaves the conservative
        // pre-commit protection in place until the next reopen or publication.
        if let Err(error) =
            self.cache.protect_activation(pointer_keys(pointer)).await
        {
            eprintln!(
                "heiko: could not reconcile client archive protection: {error}"
            );
        }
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
        let lock = Arc::new(
            AccountLock::acquire(&self.dir.join("client-active.lock")).await?,
        );
        if !ticket.is_current() {
            if let Ok(pointer) = self.read_active().await {
                self.reconcile_protection(pointer.as_ref()).await;
            }
            return Ok(false);
        }
        let previous = match self.read_active().await {
            Err(error) if error.kind() == io::ErrorKind::InvalidData => None,
            other => other?,
        };
        if let Some(next) = &mut next {
            let key = Key::for_notice(&next.notice)
                .ok_or_else(|| invalid("release has been withdrawn"))?;
            self.cache
                .protect_ready(key, pointer_keys(previous.as_ref()))
                .await?;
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
        let writer_lock = Arc::clone(&lock);
        let result = tokio::task::spawn_blocking(move || {
            // The blocking rename owns the lock even if the awaiting task is cancelled.
            let _lock = writer_lock;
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
        .map_err(io::Error::other)
        .and_then(|result| result);

        if let Ok(pointer) = self.read_active().await {
            self.reconcile_protection(pointer.as_ref()).await;
        }
        drop(lock);
        result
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

    #[tokio::test]
    async fn client_release_activate_retains_the_lock_during_a_cancelled_writer()
     {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::at(dir.path());
        let epoch = Epoch::default();
        let (begun, started) = tokio::sync::oneshot::channel();
        let (resume, finish) = std::sync::mpsc::channel();
        let writer = tokio::spawn(async move {
            store
                .commit_value(None, epoch.advance(), move |path, data| {
                    begun.send(()).unwrap();
                    finish.recv().unwrap();
                    write_private(path, data)
                })
                .await
        });
        started.await.unwrap();
        writer.abort();
        assert!(writer.await.unwrap_err().is_cancelled());

        let probe = std::fs::OpenOptions::new()
            .read(true)
            .write(true)
            .open(dir.path().join("client-active.lock"))
            .unwrap();
        let held = probe.try_lock();
        drop(probe);
        resume.send(()).unwrap();
        assert!(matches!(held, Err(std::fs::TryLockError::WouldBlock)));
        let _lock =
            AccountLock::acquire(&dir.path().join("client-active.lock"))
                .await
                .unwrap();
        assert_eq!(std::fs::read(pointer_path(dir.path())).unwrap(), b"null");
    }

    fn near_limit_archive(generation: u8) -> (Notice, Vec<u8>) {
        use heiko_ui_client::bundle::{HEADER, Metadata, bundle_digest};
        let package = PackageId::new("layout");
        let metadata = Metadata {
            package: package.clone(),
            api: ApiVersion::V1,
            version: "1.0.0".into(),
            entry: "src/client.luau".into(),
            imports: Default::default(),
        };
        let source = b"local ui = require('heiko').ui; return ui.root { id = 'window', render = function() return ui.text('test') end }";
        let asset = vec![generation; 4 * 1024 * 1024 - 4096];
        let decode_digest = |bytes: &[u8]| {
            let hex = bundle_digest(bytes);
            (0..hex.len())
                .step_by(2)
                .map(|index| {
                    u8::from_str_radix(&hex[index..index + 2], 16).unwrap()
                })
                .collect::<Vec<_>>()
        };
        let mut archive = HEADER.to_vec();
        for field in [
            serde_json::to_vec(&metadata).unwrap().as_slice(),
            b"{}",
            &2u64.to_be_bytes(),
            b"assets/cover.bin",
            &decode_digest(&asset),
            &asset,
            metadata.entry.as_bytes(),
            &decode_digest(source),
            source,
        ] {
            archive.extend((field.len() as u64).to_be_bytes());
            archive.extend(field);
        }
        let notice = Notice {
            format: release::FORMAT,
            host: "desk".into(),
            publisher: "publisher".into(),
            package,
            generation: u64::from(generation).try_into().unwrap(),
            release: release::Release::Published {
                api: ApiVersion::V1,
                bytes: archive.len() as u64,
                digest: bundle_digest(&archive),
                grants: Vec::new(),
                services: Default::default(),
            },
        };
        (notice, archive)
    }

    async fn complete_transfer(cache: &Cache, key: &Key, bytes: &[u8]) {
        use heiko_ui_client::release::chunks::{
            Chunk,
            ChunkAnswer,
            ChunkReply,
        };

        for request in cache.pending(key.clone()).await.unwrap() {
            let range = request.checked_range(bytes.len() as u64).unwrap();
            cache
                .accept(
                    key.clone(),
                    "desk".into(),
                    ChunkReply {
                        answer: ChunkAnswer::Ready {
                            chunk: Chunk {
                                total: bytes.len() as u64,
                                offset: request.offset,
                                bytes: bytes[range].to_vec(),
                            },
                        },
                        request,
                    },
                )
                .await
                .unwrap();
        }
        assert_eq!(
            cache.ready(key.clone()).await.unwrap().unwrap().as_bytes(),
            bytes
        );
    }

    #[tokio::test]
    async fn client_release_activate_reclaims_old_protection_at_the_real_limit()
    {
        let generations: Vec<_> = (1..=4).map(near_limit_archive).collect();
        let reservation = |bytes: &[u8]| 2 * bytes.len() + MAX_NOTICE_BYTES;
        let reserved: Vec<_> = generations
            .iter()
            .map(|(_, bytes)| reservation(bytes))
            .collect();
        assert!(reserved[0..3].iter().sum::<usize>() < 32 * 1024 * 1024);
        assert!(reserved.iter().sum::<usize>() > 32 * 1024 * 1024);
        for recover in [false, true] {
            let dir = tempfile::tempdir().unwrap();
            let epoch = Epoch::default();
            let store = Store::at(dir.path());
            let cache = &store.cache;
            let mut keys = Vec::new();
            for (notice, bytes) in &generations[..3] {
                let key =
                    cache.begin("desk".into(), notice.clone()).await.unwrap();
                complete_transfer(cache, &key, bytes).await;
                let next =
                    store.candidate("desk", notice.clone()).await.unwrap();
                assert!(store.commit(&next, epoch.advance()).await.unwrap());
                keys.push(key);
            }
            let expect = BTreeSet::from([keys[1].clone(), keys[2].clone()]);
            let protection_path =
                dir.path().join("client-releases/activation-protected.json");
            let read_protection = || {
                serde_json::from_slice::<BTreeSet<Key>>(
                    &std::fs::read(&protection_path).unwrap(),
                )
                .unwrap()
            };
            assert_eq!(read_protection(), expect);
            let latest = read_pointer(dir.path()).unwrap().unwrap();
            assert_eq!(latest.notice, generations[2].0);
            assert_eq!(latest.previous, Some(generations[1].0.clone()));

            // Simulate a crash between the pointer rename and cleanup.
            write_private(
                &protection_path,
                &serde_json::to_vec(&keys).unwrap(),
            )
            .unwrap();
            let recovered = Store::at(dir.path());
            assert_eq!(
                recovered
                    .reopen("desk")
                    .await
                    .unwrap()
                    .unwrap()
                    .archive()
                    .as_bytes(),
                &generations[2].1
            );
            assert_eq!(read_protection(), expect);
            let (notice, bytes) = &generations[3];
            if recover {
                cache
                    .protect(BTreeSet::from([keys[2].clone()]))
                    .await
                    .unwrap();
                assert!(recovered.recover(epoch.advance()).await.unwrap());
                assert!(recovered.reopen("desk").await.unwrap().is_none());
                assert!(read_protection().is_empty());
            } else {
                cache
                    .protect(BTreeSet::from([keys[0].clone()]))
                    .await
                    .unwrap();
                let full = cache
                    .begin("desk".into(), notice.clone())
                    .await
                    .unwrap_err();
                assert!(full.to_string().contains("cache is full"));
                cache.protect(BTreeSet::new()).await.unwrap();
            }
            let new = cache.begin("desk".into(), notice.clone()).await.unwrap();
            complete_transfer(cache, &new, bytes).await;
            assert_eq!(
                cache
                    .ready(keys[2].clone())
                    .await
                    .unwrap()
                    .unwrap()
                    .as_bytes(),
                &generations[2].1
            );
            if !recover {
                assert!(cache.ready(keys[0].clone()).await.unwrap().is_none());
                assert_eq!(
                    cache
                        .ready(keys[1].clone())
                        .await
                        .unwrap()
                        .unwrap()
                        .as_bytes(),
                    &generations[1].1
                );
            }
        }
    }
}

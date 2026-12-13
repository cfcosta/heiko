//! Device-local release staging. Only the catalog notice enters the replica.

use std::{
    cmp::Reverse,
    collections::{BTreeMap, BTreeSet},
    fs::{self, File},
    io::{self, Read},
    path::{Path, PathBuf},
};

use heiko_ai::files::{AccountLock, write_private};
use heiko_remote::outbox::ClientScope;
use heiko_ui_client::{
    PackageId,
    bundle::{MAX_BUNDLE_BYTES, Pin, Verified, bundle_digest},
    release::{
        MAX_NOTICE_BYTES,
        Notice,
        Release,
        chunks::{ChunkAnswer, ChunkReply, ChunkRequest, MAX_CHUNK_BYTES},
    },
};
use serde::{Deserialize, Serialize};

use crate::client_release_activation::Ticket;

const MAX_PROTECTED_BYTES: usize = 64 * 1024;
const MAX_INSTALLED_NOTICES: usize = 128;
const MAX_STAGING: usize = 4;
const MAX_RESERVED_BYTES: u64 = 32 * 1024 * 1024;

#[derive(
    Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize,
)]
#[serde(deny_unknown_fields)]
pub struct Key {
    host: String,
    publisher: String,
    package: PackageId,
    digest: String,
}

impl Key {
    pub(crate) fn for_notice(notice: &Notice) -> Option<Self> {
        let Release::Published { digest, .. } = &notice.release else {
            return None;
        };
        Some(Self {
            host: notice.host.clone(),
            publisher: notice.publisher.clone(),
            package: notice.package.clone(),
            digest: digest.clone(),
        })
    }

    fn file_name(&self) -> String {
        bundle_digest(
            &serde_json::to_vec(self).expect("a release key serializes"),
        )
    }
}

const PHONE_DOWNLOAD: &str = "phone-download.json";

#[derive(Clone, Deserialize, PartialEq, Eq, Serialize)]
#[serde(deny_unknown_fields)]
struct Transfer {
    key: Key,
    pairing: String,
    generation: std::num::NonZeroU64,
    lease: uuid::Uuid,
}

impl Transfer {
    fn belongs_to(&self, scope: &ClientScope) -> bool {
        self.key.host == scope.host.to_string() && self.pairing == scope.pairing
    }
}

/// Retains a resumable transfer while waiting for this peer's catalog.
pub enum DownloadChoice {
    Stop(ClientScope),
    AwaitingOffer(ClientScope),
    Selected { scope: ClientScope, notice: Notice },
}

pub struct PhoneDownload {
    cache: Cache,
    transfer: Transfer,
    ticket: Ticket,
}

impl PhoneDownload {
    fn require(
        cache: &Cache,
        transfer: &Transfer,
        ticket: &Ticket,
    ) -> io::Result<()> {
        require_ticket(ticket)?;
        if cache.phone_transfer()?.as_ref() != Some(transfer) {
            return Err(io::Error::new(
                io::ErrorKind::Interrupted,
                "the download owner changed",
            ));
        }
        Ok(())
    }

    pub async fn pending(&self) -> io::Result<Vec<ChunkRequest>> {
        let transfer = self.transfer.clone();
        let ticket = self.ticket.clone();
        self.cache
            .locked(move |cache| {
                Self::require(cache, &transfer, &ticket)?;
                cache.pending_for(&transfer.key)
            })
            .await
    }

    pub async fn accept(
        &self,
        reply: ChunkReply,
    ) -> io::Result<Option<Verified>> {
        let transfer = self.transfer.clone();
        let ticket = self.ticket.clone();
        self.cache
            .locked(move |cache| {
                Self::require(cache, &transfer, &ticket)?;
                cache.store_chunk(
                    &transfer.key,
                    &transfer.key.host,
                    reply,
                    write_private,
                )
            })
            .await
    }

    pub async fn ready(&self) -> io::Result<bool> {
        let transfer = self.transfer.clone();
        let ticket = self.ticket.clone();
        self.cache
            .locked(move |cache| {
                Self::require(cache, &transfer, &ticket)?;
                Ok(cache.entry(&transfer.key)?.verified()?.is_some())
            })
            .await
    }
}

fn require_ticket(ticket: &Ticket) -> io::Result<()> {
    if ticket.is_current() {
        Ok(())
    } else {
        Err(io::Error::new(
            io::ErrorKind::Interrupted,
            "the selected release changed",
        ))
    }
}

#[derive(Clone)]
pub struct Cache {
    dir: PathBuf,
    chunk_bytes: u32,
    max_staging: usize,
    max_reserved_bytes: u64,
}

impl Cache {
    pub fn at(device_dir: &Path) -> Self {
        Self {
            dir: device_dir.join("client-releases"),
            chunk_bytes: MAX_CHUNK_BYTES,
            max_staging: MAX_STAGING,
            max_reserved_bytes: MAX_RESERVED_BYTES,
        }
    }

    #[cfg(test)]
    pub(crate) fn with_test_chunk_bytes(self, chunk_bytes: u32) -> Self {
        Self {
            chunk_bytes,
            ..self
        }
    }

    /// Stages a notice from the authenticated host. Re-admitting an identical
    /// archive keeps its chunks, including when the host reuses its digest.
    pub async fn begin(&self, host: String, notice: Notice) -> io::Result<Key> {
        self.locked(move |cache| cache.admit(&host, notice)).await
    }

    pub async fn begin_phone_download(
        &self,
        scope: ClientScope,
        notice: Notice,
        ticket: Ticket,
    ) -> io::Result<PhoneDownload> {
        let current = ticket.clone();
        let transfer = self
            .locked(move |cache| {
                require_ticket(&current)?;
                let host = scope.host.to_string();
                notice.validate(&host).map_err(invalid)?;
                let key = Key::for_notice(&notice).ok_or_else(|| {
                    invalid("a withdrawal cannot be downloaded")
                })?;
                let previous = cache.phone_transfer()?;
                if let Some(old) = &previous {
                    if old.belongs_to(&scope)
                        && (old.generation > notice.generation
                            || (old.generation == notice.generation
                                && old.key != key))
                    {
                        return Err(invalid(
                            "the selected download was superseded",
                        ));
                    }
                    if !old.belongs_to(&scope) || old.key != key {
                        require_ticket(&current)?;
                        cache.retire_phone_transfer(old)?;
                    } else if old.generation == notice.generation {
                        cache.admit(&host, notice)?;
                        return Ok(old.clone());
                    }
                }
                let transfer = Transfer {
                    key,
                    pairing: scope.pairing,
                    generation: notice.generation,
                    lease: uuid::Uuid::new_v4(),
                };
                require_ticket(&current)?;
                // Persist the intended owner before creating a staged directory.
                // Retrying an interrupted admission reuses this same lease.
                cache.write_phone_transfer(&transfer)?;
                cache.admit(&host, notice)?;
                Ok(transfer)
            })
            .await?;
        Ok(PhoneDownload {
            cache: self.clone(),
            transfer,
            ticket,
        })
    }

    pub async fn reconcile_phone_download(
        &self,
        choice: DownloadChoice,
        ticket: Ticket,
    ) -> io::Result<()> {
        self.locked(move |cache| {
            require_ticket(&ticket)?;
            let Some(old) = cache.phone_transfer()? else {
                return Ok(());
            };
            let keep = match choice {
                DownloadChoice::Stop(scope) => !old.belongs_to(&scope),
                DownloadChoice::AwaitingOffer(scope) => old.belongs_to(&scope),
                DownloadChoice::Selected { scope, notice } => {
                    old.belongs_to(&scope)
                        && Key::for_notice(&notice).as_ref() == Some(&old.key)
                        && notice.generation >= old.generation
                }
            };
            if !keep {
                require_ticket(&ticket)?;
                cache.retire_phone_transfer(&old)?;
                match fs::remove_file(cache.dir.join(PHONE_DOWNLOAD)) {
                    Ok(()) => {}
                    Err(error) if error.kind() == io::ErrorKind::NotFound => {}
                    Err(error) => return Err(error),
                }
            }
            Ok(())
        })
        .await
    }

    fn phone_transfer(&self) -> io::Result<Option<Transfer>> {
        match bounded_read(&self.dir.join(PHONE_DOWNLOAD), MAX_PROTECTED_BYTES)
        {
            Ok(data) => {
                serde_json::from_slice(&data).map(Some).map_err(invalid)
            }
            Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(None),
            Err(error) => Err(error),
        }
    }

    fn write_phone_transfer(&self, transfer: &Transfer) -> io::Result<()> {
        write_private(
            &self.dir.join(PHONE_DOWNLOAD),
            &serde_json::to_vec(transfer).map_err(invalid)?,
        )
    }

    fn retire_phone_transfer(&self, old: &Transfer) -> io::Result<()> {
        let dir = self.dir.join(old.key.file_name());
        if regular_file(&dir.join("release.bundle"))?
            || self.protected("protected.json")?.contains(&old.key)
            || self
                .protected("activation-protected.json")?
                .contains(&old.key)
        {
            return Ok(());
        }
        match fs::remove_dir_all(dir) {
            Ok(()) => Ok(()),
            Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(()),
            Err(error) => Err(error),
        }
    }

    pub async fn pending(&self, key: Key) -> io::Result<Vec<ChunkRequest>> {
        self.locked(move |cache| cache.pending_for(&key)).await
    }

    fn pending_for(&self, key: &Key) -> io::Result<Vec<ChunkRequest>> {
        let entry = self.entry(key)?;
        if self.open_for_transfer(&entry)?.is_some() {
            return Ok(Vec::new());
        }
        let missing = entry.missing(self.chunk_bytes)?;
        if missing.is_empty() {
            entry.promote(self.chunk_bytes, write_private)?;
        }
        Ok(missing)
    }

    /// Accept one correlated reply. Returns the verified archive after the
    /// last range is durably promoted, including an identical final retry.
    pub async fn accept(
        &self,
        key: Key,
        host: String,
        reply: ChunkReply,
    ) -> io::Result<Option<Verified>> {
        self.locked(move |cache| {
            cache.store_chunk(&key, &host, reply, write_private)
        })
        .await
    }

    pub async fn ready(&self, key: Key) -> io::Result<Option<Verified>> {
        self.locked(move |cache| match cache.entry(&key) {
            Ok(entry) => entry.verified(),
            Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(None),
            Err(error) => Err(error),
        })
        .await
    }

    pub(crate) async fn ready_for_notice(
        &self,
        key: Key,
        notice: Notice,
    ) -> io::Result<Option<Verified>> {
        self.locked(move |cache| match cache.entry(&key) {
            Ok(entry) => entry.verified_for(&notice),
            Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(None),
            Err(error) => Err(error),
        })
        .await
    }

    /// Device-local candidates from this host. Approval and component staging
    /// are separate from finding an archive in the cache.
    pub fn installed_notices(&self, host: &str) -> io::Result<Vec<Notice>> {
        self.installed_notices_for(host, &[])
    }

    /// Keeps exact desktop preferences first, then persisted protections,
    /// then the newest remaining offers for this host.
    pub fn installed_notices_for(
        &self,
        host: &str,
        selected: &[&crate::client_release_selection::Identity],
    ) -> io::Result<Vec<Notice>> {
        let entries = match fs::read_dir(&self.dir) {
            Ok(entries) => entries,
            Err(error) if error.kind() == io::ErrorKind::NotFound => {
                return Ok(Vec::new());
            }
            Err(error) => return Err(error),
        };
        let active = self.protected("activation-protected.json")?;
        let pinned = self.protected("protected.json")?;
        let mut latest = BTreeMap::new();
        for item in entries {
            let item = item?;
            if !item.file_type()?.is_dir()
                || !regular_file(&item.path().join("release.bundle"))?
            {
                continue;
            }
            let entry = match Entry::load(item.path()) {
                Ok(entry) if entry.notice.host == host => entry,
                Ok(_) => continue,
                Err(error)
                    if matches!(
                        error.kind(),
                        io::ErrorKind::InvalidData | io::ErrorKind::NotFound
                    ) =>
                {
                    continue;
                }
                Err(error) => return Err(error),
            };
            let identity =
                crate::client_release_selection::Identity::from_notice(
                    &entry.notice,
                )
                .expect("cache stores published notices");
            let priority = if selected.contains(&&identity) {
                0
            } else if active.contains(&entry.key) {
                1
            } else if pinned.contains(&entry.key) {
                2
            } else {
                3
            };
            latest.insert(
                (
                    priority,
                    Reverse(identity.generation),
                    identity.package,
                    identity.publisher,
                    identity.digest,
                ),
                entry.notice,
            );
            if latest.len() > MAX_INSTALLED_NOTICES {
                latest.pop_last();
            }
        }
        let mut notices: Vec<_> = latest.into_values().collect();
        notices.sort_by(|a, b| {
            (&a.package, &a.publisher, Reverse(a.generation)).cmp(&(
                &b.package,
                &b.publisher,
                Reverse(b.generation),
            ))
        });
        Ok(notices)
    }

    /// Opens the exact promoted archive named by an authenticated local
    /// notice. Verification also covers its pinned service contracts.
    pub fn installed_archive(
        &self,
        host: &str,
        notice: &Notice,
    ) -> io::Result<Option<Verified>> {
        notice.validate(host).map_err(invalid)?;
        let key = Key::for_notice(notice)
            .ok_or_else(|| invalid("a withdrawn release has no archive"))?;
        match self.entry(&key) {
            Ok(entry) if &entry.notice == notice => entry.verified(),
            Ok(_) => Err(invalid("the installed client notice has changed")),
            Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(None),
            Err(error) => Err(error),
        }
    }

    /// Installed and explicitly approved rollback keys survive every eviction.
    pub async fn protect(&self, keys: BTreeSet<Key>) -> io::Result<()> {
        self.locked(move |cache| cache.write_protected("protected.json", &keys))
            .await
    }

    /// Checks the complete archive and protects it before a pointer can
    /// refer to it. Existing active and rollback protections stay in place.
    pub(crate) async fn protect_ready(
        &self,
        key: Key,
        mut keep: BTreeSet<Key>,
    ) -> io::Result<()> {
        self.locked(move |cache| {
            cache.entry(&key)?.verified()?.ok_or_else(|| {
                io::Error::new(
                    io::ErrorKind::NotFound,
                    "release is still downloading",
                )
            })?;
            keep.insert(key);
            cache.write_protected("activation-protected.json", &keep)
        })
        .await
    }

    pub(crate) async fn protect_activation(
        &self,
        keys: BTreeSet<Key>,
    ) -> io::Result<()> {
        self.locked(move |cache| {
            let filename = "activation-protected.json";
            if cache
                .protected(filename)
                .is_ok_and(|current| current == keys)
            {
                return Ok(());
            }
            cache.write_protected(filename, &keys)
        })
        .await
    }

    fn protected(&self, filename: &str) -> io::Result<BTreeSet<Key>> {
        match bounded_read(&self.dir.join(filename), MAX_PROTECTED_BYTES) {
            Ok(bytes) => serde_json::from_slice(&bytes).map_err(invalid),
            Err(error) if error.kind() == io::ErrorKind::NotFound => {
                Ok(BTreeSet::new())
            }
            Err(error) => Err(error),
        }
    }

    fn write_protected(
        &self,
        filename: &str,
        keys: &BTreeSet<Key>,
    ) -> io::Result<()> {
        let data = serde_json::to_vec(keys).map_err(invalid)?;
        if data.len() > MAX_PROTECTED_BYTES {
            return Err(invalid("too many protected releases"));
        }
        write_private(&self.dir.join(filename), &data)
    }

    async fn locked<T: Send + 'static>(
        &self,
        task: impl FnOnce(&Self) -> io::Result<T> + Send + 'static,
    ) -> io::Result<T> {
        let cache = self.clone();
        let lock = AccountLock::acquire(&cache.dir.join("cache.lock")).await?;
        tokio::task::spawn_blocking(move || {
            let _lock = lock;
            task(&cache)
        })
        .await
        .map_err(io::Error::other)?
    }

    fn admit(&self, host: &str, notice: Notice) -> io::Result<Key> {
        notice.validate(host).map_err(invalid)?;
        let key = Key::for_notice(&notice)
            .ok_or_else(|| invalid("release was withdrawn"))?;
        let dir = self.dir.join(key.file_name());
        let next = Entry {
            key: key.clone(),
            notice,
            dir,
        };
        match self.entry(&key) {
            Ok(old) => {
                if next.bytes() != old.bytes()
                    || next.notice.generation < old.notice.generation
                    || (next.notice.generation == old.notice.generation
                        && next.notice != old.notice)
                {
                    return Err(invalid(
                        "release changed within a staged digest",
                    ));
                }
                if next.notice == old.notice {
                    return Ok(key);
                }
            }
            Err(error) if damaged_notice(&error) => {
                match fs::symlink_metadata(&next.dir) {
                    Ok(metadata) if metadata.is_dir() => {
                        self.recover_notice(&next)?;
                    }
                    Ok(_) => {
                        return Err(invalid(
                            "release cache entry is not a directory",
                        ));
                    }
                    Err(error) if error.kind() == io::ErrorKind::NotFound => {
                        self.make_room(next.reserved_bytes())?;
                    }
                    Err(error) => return Err(error),
                }
            }
            Err(error) => return Err(error),
        }
        write_private(
            &next.dir.join("notice.json"),
            &serde_json::to_vec(&next.notice).map_err(invalid)?,
        )?;
        Ok(key)
    }

    fn recover_notice(&self, entry: &Entry) -> io::Result<()> {
        let archive = entry.dir.join("release.bundle");
        let ready = match bounded_read(&archive, MAX_BUNDLE_BYTES) {
            Ok(bytes) if bundle_digest(&bytes) == entry.key.digest => {
                verify_notice_archive(&bytes, &entry.notice)?;
                true
            }
            Ok(_) => false,
            Err(error) if damaged_notice(&error) => false,
            Err(error) => return Err(error),
        };
        // Replacing this exact entry can reclaim its old reservation. Keep
        // verified bytes, but do not trust ranges recorded without a notice.
        let retained = if ready {
            directory_bytes(&entry.dir)?
        } else {
            0
        };
        self.make_room_for(
            entry.reserved_bytes().max(retained),
            !ready,
            Some(&entry.dir),
        )?;
        if !ready {
            fs::remove_dir_all(&entry.dir)?;
        }
        Ok(())
    }

    fn make_room(&self, requested: u64) -> io::Result<()> {
        self.make_room_for(requested, true, None)
    }

    fn make_room_for(
        &self,
        requested: u64,
        needs_staging: bool,
        replacing: Option<&Path>,
    ) -> io::Result<()> {
        self.make_room_with(
            requested,
            needs_staging,
            replacing,
            directory_bytes,
        )
    }

    fn make_room_with(
        &self,
        requested: u64,
        needs_staging: bool,
        replacing: Option<&Path>,
        retained_bytes: impl Fn(&Path) -> io::Result<u64>,
    ) -> io::Result<()> {
        let mut staged = 0;
        let mut reserved = 0u64;
        let mut evictable = Vec::new();
        let mut protected = self.protected("protected.json")?;
        protected.extend(self.protected("activation-protected.json")?);
        let protected_dirs: BTreeSet<_> =
            protected.iter().map(Key::file_name).collect();
        for item in fs::read_dir(&self.dir)? {
            let item = item?;
            let path = item.path();
            if !item.file_type()?.is_dir() || Some(path.as_path()) == replacing
            {
                continue;
            }
            let (damaged, ready, reservation) = match Entry::load(path.clone())
            {
                Ok(entry) => (
                    false,
                    regular_file(&path.join("release.bundle"))?,
                    entry.reserved_bytes(),
                ),
                Err(error) if damaged_notice(&error) => (true, false, 0),
                Err(error) => return Err(error),
            };
            let size = reservation.max(retained_bytes(&path)?);
            reserved = reserved.saturating_add(size);
            if damaged || ready {
                let is_protected = item
                    .file_name()
                    .to_str()
                    .is_some_and(|name| protected_dirs.contains(name));
                if !is_protected {
                    evictable.push((!damaged, path, size));
                }
            } else {
                staged += 1;
            }
        }
        if needs_staging && staged >= self.max_staging {
            return Err(io::Error::other("too many staged client releases"));
        }
        evictable.sort();
        let reclaimable = evictable
            .iter()
            .fold(0u64, |total, (_, _, size)| total.saturating_add(*size));
        if reserved
            .saturating_sub(reclaimable)
            .saturating_add(requested)
            > self.max_reserved_bytes
        {
            return Err(io::Error::other("client release cache is full"));
        }
        for (_, dir, size) in evictable {
            if reserved.saturating_add(requested) <= self.max_reserved_bytes {
                break;
            }
            fs::remove_dir_all(dir)?;
            reserved -= size;
        }
        Ok(())
    }

    fn entry(&self, key: &Key) -> io::Result<Entry> {
        let entry = Entry::load(self.dir.join(key.file_name()))?;
        if &entry.key != key {
            return Err(invalid("cache entry identity changed"));
        }
        Ok(entry)
    }

    /// Only transfer operations can replace a damaged promoted file. An
    /// incompatible notice for bytes that still match the digest stays an error.
    fn open_for_transfer(&self, entry: &Entry) -> io::Result<Option<Verified>> {
        let problem = match entry.verified() {
            Err(error) if error.kind() == io::ErrorKind::InvalidData => error,
            result => return result,
        };
        let path = entry.dir.join("release.bundle");
        match bounded_read(&path, MAX_BUNDLE_BYTES) {
            Ok(bytes) if bundle_digest(&bytes) == entry.key.digest => {
                return Err(problem);
            }
            Ok(_) => {}
            Err(error) if error.kind() == io::ErrorKind::InvalidData => {}
            Err(error) if error.kind() == io::ErrorKind::NotFound => {
                return Ok(None);
            }
            Err(error) => return Err(error),
        }
        // The entry becomes incomplete again and consumes one staging slot.
        self.make_room(0)?;
        fs::remove_file(path)?;
        Ok(None)
    }

    fn store_chunk(
        &self,
        key: &Key,
        host: &str,
        reply: ChunkReply,
        persist: impl Fn(&Path, &[u8]) -> io::Result<()>,
    ) -> io::Result<Option<Verified>> {
        if key.host != host {
            return Err(invalid("release chunk belongs to another host"));
        }
        let entry = self.entry(key)?;
        let request = reply.request;
        let total = request
            .advertised_size(&entry.notice)
            .map_err(|_| invalid("unexpected release range"))?;
        let aligned =
            request.offset.is_multiple_of(u64::from(self.chunk_bytes));
        let expected = entry.request(request.offset, self.chunk_bytes);
        let ChunkAnswer::Ready { chunk } = reply.answer else {
            return Err(invalid("release range was refused"));
        };
        if !aligned
            || request != expected
            || chunk.total != total
            || !request.matches_chunk(&chunk)
        {
            return Err(invalid(
                "release range does not match the staged request",
            ));
        }
        if let Some(verified) = self.open_for_transfer(&entry)? {
            let range = request
                .checked_range(total)
                .map_err(|_| invalid("invalid release range"))?;
            if verified.as_bytes()[range] != chunk.bytes {
                return Err(invalid("conflicting ready release chunk"));
            }
            return Ok(Some(verified));
        }
        let path = entry.chunk_path(request.offset);
        match entry.staged(&request)? {
            Some(old) if old != chunk.bytes => {
                return Err(invalid("conflicting staged release chunk"));
            }
            Some(_) => {}
            None => persist(&path, &chunk.bytes)?,
        }
        entry.promote(self.chunk_bytes, persist)
    }
}

struct Entry {
    key: Key,
    notice: Notice,
    dir: PathBuf,
}

impl Entry {
    fn load(dir: PathBuf) -> io::Result<Self> {
        if !fs::symlink_metadata(&dir)?.is_dir() {
            return Err(invalid("release cache entry is not a directory"));
        }
        let data = bounded_read(&dir.join("notice.json"), MAX_NOTICE_BYTES)?;
        let notice: Notice = serde_json::from_slice(&data).map_err(invalid)?;
        notice.validate(&notice.host).map_err(invalid)?;
        let key = Key::for_notice(&notice)
            .ok_or_else(|| invalid("cached withdrawal has no bytes"))?;
        if dir.file_name().and_then(std::ffi::OsStr::to_str)
            != Some(key.file_name().as_str())
        {
            return Err(invalid("release cache path and identity differ"));
        }
        Ok(Self { key, notice, dir })
    }

    fn bytes(&self) -> u64 {
        let Release::Published { bytes, .. } = &self.notice.release else {
            unreachable!("cache entries always describe published archives")
        };
        *bytes
    }

    fn reserved_bytes(&self) -> u64 {
        // Promotion briefly stores both the staged ranges and the final file.
        self.bytes() * 2 + MAX_NOTICE_BYTES as u64
    }

    fn request(&self, offset: u64, chunk_bytes: u32) -> ChunkRequest {
        ChunkRequest {
            generation: self.notice.generation,
            package: self.key.package.clone(),
            digest: self.key.digest.clone(),
            offset,
            length: (self.bytes() - offset).min(u64::from(chunk_bytes)) as u32,
        }
    }

    fn requests(&self, chunk_bytes: u32) -> impl Iterator<Item = ChunkRequest> {
        (0..self.bytes())
            .step_by(chunk_bytes as usize)
            .map(move |offset| self.request(offset, chunk_bytes))
    }

    fn chunk_path(&self, offset: u64) -> PathBuf {
        self.dir.join(format!("range-{offset}"))
    }

    fn missing(&self, chunk_bytes: u32) -> io::Result<Vec<ChunkRequest>> {
        self.requests(chunk_bytes)
            .filter_map(|request| {
                match fs::metadata(self.chunk_path(request.offset)) {
                    Ok(meta)
                        if meta.is_file()
                            && meta.len() == u64::from(request.length) =>
                    {
                        None
                    }
                    Ok(_) => Some(Err(invalid("incorrect staged range size"))),
                    Err(error) if error.kind() == io::ErrorKind::NotFound => {
                        Some(Ok(request))
                    }
                    Err(error) => Some(Err(error)),
                }
            })
            .collect()
    }

    fn promote(
        &self,
        chunk_bytes: u32,
        persist: impl Fn(&Path, &[u8]) -> io::Result<()>,
    ) -> io::Result<Option<Verified>> {
        if !self.missing(chunk_bytes)?.is_empty() {
            return Ok(None);
        }
        let mut bytes = Vec::with_capacity(self.bytes() as usize);
        for request in self.requests(chunk_bytes) {
            let Some(range) = self.staged(&request)? else {
                return Ok(None);
            };
            bytes.extend(range);
        }
        let verified = match self.verify(&bytes) {
            Ok(verified) => verified,
            Err(error) => {
                self.clear_chunks(chunk_bytes)?;
                return Err(error);
            }
        };
        persist(&self.dir.join("release.bundle"), &bytes)?;
        let _ = self.clear_chunks(chunk_bytes);
        Ok(Some(verified))
    }

    fn staged(&self, request: &ChunkRequest) -> io::Result<Option<Vec<u8>>> {
        match bounded_read(
            &self.chunk_path(request.offset),
            request.length as usize,
        ) {
            Ok(bytes) if bytes.len() == request.length as usize => {
                Ok(Some(bytes))
            }
            Ok(_) => Err(invalid("truncated staged range")),
            Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(None),
            Err(error) => Err(error),
        }
    }

    fn clear_chunks(&self, chunk_bytes: u32) -> io::Result<()> {
        for request in self.requests(chunk_bytes) {
            match fs::remove_file(self.chunk_path(request.offset)) {
                Ok(()) => {}
                Err(error) if error.kind() == io::ErrorKind::NotFound => {}
                Err(error) => return Err(error),
            }
        }
        Ok(())
    }

    fn verified(&self) -> io::Result<Option<Verified>> {
        self.verified_for(&self.notice)
    }

    fn verified_for(&self, notice: &Notice) -> io::Result<Option<Verified>> {
        match bounded_read(&self.dir.join("release.bundle"), MAX_BUNDLE_BYTES) {
            Ok(bytes) => verify_notice_archive(&bytes, notice).map(Some),
            Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(None),
            Err(error) => Err(error),
        }
    }

    fn verify(&self, bytes: &[u8]) -> io::Result<Verified> {
        verify_notice_archive(bytes, &self.notice)
    }
}

pub(crate) fn verify_notice_archive(
    bytes: &[u8],
    notice: &Notice,
) -> io::Result<Verified> {
    let Release::Published {
        api,
        services,
        digest,
        bytes: expected,
        ..
    } = &notice.release
    else {
        return Err(invalid("client release was withdrawn"));
    };
    if bytes.len() as u64 != *expected {
        return Err(invalid("client archive size does not match"));
    }
    let verified = Verified::verify(bytes, digest).map_err(invalid)?;
    let pins = verified.pins().iter().filter_map(|(alias, pin)| match pin {
        Pin::Available(pin) => Some((alias, pin.as_ref())),
        Pin::OptionalUnavailable(_) => None,
    });
    if verified.metadata().package != notice.package
        || verified.metadata().api != *api
        || !pins.eq(services.iter())
    {
        return Err(invalid(
            "client archive identity does not match its notice",
        ));
    }
    Ok(verified)
}
fn damaged_notice(error: &io::Error) -> bool {
    matches!(
        error.kind(),
        io::ErrorKind::InvalidData | io::ErrorKind::NotFound
    )
}

fn directory_bytes(dir: &Path) -> io::Result<u64> {
    let mut pending = vec![dir.to_path_buf()];
    let mut bytes = 0u64;
    while let Some(path) = pending.pop() {
        for item in fs::read_dir(path)? {
            let item = item?;
            let metadata = fs::symlink_metadata(item.path())?;
            if metadata.is_dir() {
                pending.push(item.path());
            } else {
                bytes = bytes.saturating_add(metadata.len());
            }
        }
    }
    Ok(bytes)
}

fn regular_file(path: &Path) -> io::Result<bool> {
    match fs::symlink_metadata(path) {
        Ok(metadata) => Ok(metadata.is_file()),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(false),
        Err(error) => Err(error),
    }
}

fn bounded_read(path: &Path, limit: usize) -> io::Result<Vec<u8>> {
    if !fs::symlink_metadata(path)?.is_file() {
        return Err(invalid("release cache path is not a regular file"));
    }
    let mut bytes = Vec::new();
    File::open(path)?
        .take(limit as u64 + 1)
        .read_to_end(&mut bytes)?;
    if bytes.len() > limit {
        return Err(invalid(
            "client release cache file exceeds its size limit",
        ));
    }
    Ok(bytes)
}

fn invalid(error: impl ToString) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, error.to_string())
}

#[cfg(test)]
mod tests {
    use std::num::NonZeroU64;

    use heiko_crdt::dot::{HlcClock, ReplicaId};
    use heiko_ui_client::{
        ApiVersion,
        release::{FORMAT, chunks::Chunk, required_grants},
    };

    use super::*;
    use crate::{
        class_b::{PersistedReplica, REPLICA_FILE},
        workspace::Synced,
    };

    const ARCHIVE: &[u8] =
        include_bytes!("../../heiko-ui-client/tests/fixtures/client-v1.bundle");
    const DIGEST: &str =
        "6e787ae5ca529d898fa28fcf268aa988ae0ad3669a7372fac2e9dff01dd9cf00";
    const HOST: &str = "host-a";

    fn notice(publisher: &str) -> Notice {
        let verified = Verified::verify(ARCHIVE, DIGEST).unwrap();
        let services = verified
            .pins()
            .iter()
            .filter_map(|(alias, pin)| match pin {
                Pin::Available(pin) => {
                    Some((alias.clone(), pin.as_ref().clone()))
                }
                Pin::OptionalUnavailable(_) => None,
            })
            .collect();
        Notice {
            format: FORMAT,
            host: HOST.into(),
            generation: NonZeroU64::MIN,
            package: verified.metadata().package.clone(),
            publisher: publisher.into(),
            release: Release::Published {
                digest: DIGEST.into(),
                bytes: ARCHIVE.len() as u64,
                api: ApiVersion::V1,
                grants: required_grants(&services),
                services,
            },
        }
    }

    fn cache(root: &Path) -> Cache {
        Cache {
            chunk_bytes: 128,
            ..Cache::at(root)
        }
    }

    fn reply(request: &ChunkRequest) -> ChunkReply {
        reply_from(request, ARCHIVE)
    }

    fn reply_from(request: &ChunkRequest, archive: &[u8]) -> ChunkReply {
        let range = request.checked_range(archive.len() as u64).unwrap();
        ChunkReply {
            request: request.clone(),
            answer: ChunkAnswer::Ready {
                chunk: Chunk {
                    total: archive.len() as u64,
                    offset: request.offset,
                    bytes: archive[range].to_vec(),
                },
            },
        }
    }

    async fn finish(cache: &Cache, key: &Key) {
        for request in cache.pending(key.clone()).await.unwrap() {
            cache
                .accept(key.clone(), HOST.into(), reply(&request))
                .await
                .unwrap();
        }
        assert_eq!(
            cache.ready(key.clone()).await.unwrap().unwrap().as_bytes(),
            ARCHIVE
        );
    }

    #[tokio::test]
    async fn client_release_cache_resumes_out_of_order_and_failed_writes() {
        let root = tempfile::tempdir().unwrap();
        let first = cache(root.path());
        let release = notice("publisher");
        let key = first.begin(HOST.into(), release.clone()).await.unwrap();
        let mut pending = first.pending(key.clone()).await.unwrap();
        let last = pending.pop().unwrap();
        assert!(last.length < first.chunk_bytes && last.length > 0);
        assert!(
            first
                .accept(key.clone(), HOST.into(), reply(&last))
                .await
                .unwrap()
                .is_none()
        );
        assert!(
            first
                .accept(key.clone(), HOST.into(), reply(&last))
                .await
                .unwrap()
                .is_none()
        );
        let chunk_to_fail = reply(&pending[0]);
        let cache_key = key.clone();
        let disk_full = first
            .locked(move |cache| {
                cache.store_chunk(&cache_key, HOST, chunk_to_fail, |_, _| {
                    Err(io::Error::from_raw_os_error(28))
                })
            })
            .await
            .unwrap_err();
        assert_eq!(disk_full.raw_os_error(), Some(28));
        drop(first);

        let reopened = cache(root.path());
        assert_eq!(reopened.pending(key.clone()).await.unwrap(), pending);
        assert!(reopened.ready(key.clone()).await.unwrap().is_none());
        let first_range = pending.remove(0);
        for request in pending.into_iter().rev() {
            assert!(
                reopened
                    .accept(key.clone(), HOST.into(), reply(&request))
                    .await
                    .unwrap()
                    .is_none()
            );
        }
        let cache_key = key.clone();
        let last_write = reply(&first_range);
        let disk_full = reopened
            .locked(move |cache| {
                cache.store_chunk(
                    &cache_key,
                    HOST,
                    last_write,
                    |path, bytes| {
                        if path.ends_with("release.bundle") {
                            Err(io::Error::from_raw_os_error(28))
                        } else {
                            write_private(path, bytes)
                        }
                    },
                )
            })
            .await
            .unwrap_err();
        assert_eq!(disk_full.raw_os_error(), Some(28));
        drop(reopened);

        let recovered = cache(root.path());
        assert!(recovered.ready(key.clone()).await.unwrap().is_none());
        assert!(recovered.pending(key.clone()).await.unwrap().is_empty());
        let completed = recovered
            .accept(key.clone(), HOST.into(), reply(&last))
            .await
            .unwrap()
            .unwrap();
        assert_eq!(completed.as_bytes(), ARCHIVE);

        let mut synced = Synced::default();
        synced.catalog.set_client_release(HOST, Some(release));
        let state = PersistedReplica::new(
            HlcClock::new(ReplicaId::from_bytes([3; 16])),
            synced,
            Default::default(),
        );
        state.store_async(root.path()).await.unwrap();
        let replica = tokio::fs::read(root.path().join(REPLICA_FILE))
            .await
            .unwrap();
        let source = completed.file("src/client.luau").unwrap();
        assert!(!replica.windows(source.len()).any(|part| part == source));
    }

    #[hegel::test(test_cases = 24)]
    fn client_release_cache_redownloads_a_damaged_promoted_archive(
        tc: hegel::TestCase,
    ) {
        use hegel::generators as gs;

        let position =
            tc.draw(gs::integers::<usize>().max_value(ARCHIVE.len() - 1));
        let truncate = tc.draw(gs::booleans());
        let resume_by_accepting = tc.draw(gs::booleans());
        let reverse = tc.draw(gs::booleans());
        let duplicate = tc.draw(gs::booleans());
        let fail_promotion = tc.draw(gs::booleans());
        let invalid_transfer = tc.draw(gs::booleans());
        tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap()
            .block_on(async {
                let root = tempfile::tempdir().unwrap();
                let started = cache(root.path());
                let active = notice("publisher");
                let main =
                    started.begin(HOST.into(), active.clone()).await.unwrap();
                let adjacent = started
                    .begin(HOST.into(), notice("another"))
                    .await
                    .unwrap();
                let original = started.pending(main.clone()).await.unwrap();
                finish(&started, &main).await;
                finish(&started, &adjacent).await;

                let path =
                    started.dir.join(main.file_name()).join("release.bundle");
                let mut damaged = ARCHIVE.to_vec();
                if truncate {
                    damaged.truncate(position);
                } else {
                    damaged[position] ^= 1;
                }
                fs::write(&path, &damaged).unwrap();
                let restored = cache(root.path());
                assert!(restored.ready(main.clone()).await.is_err());
                assert_eq!(
                    restored.begin(HOST.into(), active).await.unwrap(),
                    main
                );
                assert!(
                    restored
                        .accept(
                            main.clone(),
                            "foreign".into(),
                            reply(&original[0])
                        )
                        .await
                        .is_err()
                );
                let mut stale = reply(&original[0]);
                stale.request.generation = 2.try_into().unwrap();
                assert!(
                    restored
                        .accept(main.clone(), HOST.into(), stale)
                        .await
                        .is_err()
                );
                assert_eq!(fs::read(&path).unwrap(), damaged);

                if resume_by_accepting {
                    assert!(
                        restored
                            .accept(
                                main.clone(),
                                HOST.into(),
                                reply(&original[0])
                            )
                            .await
                            .unwrap()
                            .is_none()
                    );
                }
                if invalid_transfer {
                    for request in &original[..original.len() - 1] {
                        assert!(
                            restored
                                .accept(
                                    main.clone(),
                                    HOST.into(),
                                    reply(request)
                                )
                                .await
                                .unwrap()
                                .is_none()
                        );
                    }
                    let mut invalid = reply(original.last().unwrap());
                    let ChunkAnswer::Ready { chunk } = &mut invalid.answer
                    else {
                        unreachable!()
                    };
                    chunk.bytes[0] ^= 1;
                    assert_eq!(
                        restored
                            .accept(main.clone(), HOST.into(), invalid)
                            .await
                            .unwrap_err()
                            .kind(),
                        io::ErrorKind::InvalidData
                    );
                    assert!(
                        restored.ready(main.clone()).await.unwrap().is_none()
                    );
                }
                let mut requests =
                    restored.pending(main.clone()).await.unwrap();
                assert_eq!(
                    requests.as_slice(),
                    if resume_by_accepting && !invalid_transfer {
                        &original[1..]
                    } else {
                        &original
                    }
                );
                if reverse {
                    requests.reverse();
                }
                let final_request = requests.pop().unwrap();
                for request in &requests {
                    assert!(
                        restored
                            .accept(main.clone(), HOST.into(), reply(request))
                            .await
                            .unwrap()
                            .is_none()
                    );
                    assert!(
                        restored.ready(main.clone()).await.unwrap().is_none()
                    );
                    if duplicate {
                        assert!(
                            restored
                                .accept(
                                    main.clone(),
                                    HOST.into(),
                                    reply(request)
                                )
                                .await
                                .unwrap()
                                .is_none()
                        );
                    }
                }
                if fail_promotion {
                    let key = main.clone();
                    let last = reply(&final_request);
                    let error = restored
                        .locked(move |cache| {
                            cache.store_chunk(
                                &key,
                                HOST,
                                last,
                                |path, bytes| {
                                    if path.ends_with("release.bundle") {
                                        Err(io::Error::from_raw_os_error(28))
                                    } else {
                                        write_private(path, bytes)
                                    }
                                },
                            )
                        })
                        .await
                        .unwrap_err();
                    assert_eq!(error.raw_os_error(), Some(28));
                    assert!(
                        restored.ready(main.clone()).await.unwrap().is_none()
                    );
                }
                let reopened = cache(root.path());
                let complete = reopened
                    .accept(main.clone(), HOST.into(), reply(&final_request))
                    .await
                    .unwrap()
                    .unwrap();
                assert_eq!(complete.as_bytes(), ARCHIVE);
                assert_eq!(
                    reopened.ready(main).await.unwrap().unwrap().as_bytes(),
                    ARCHIVE
                );
                assert_eq!(
                    reopened.ready(adjacent).await.unwrap().unwrap().as_bytes(),
                    ARCHIVE
                );
            });
    }

    #[hegel::test(test_cases = 32)]
    fn client_release_cache_rejects_holes_overlaps_and_cross_host_replies(
        tc: hegel::TestCase,
    ) {
        use hegel::generators as gs;

        let slot = tc.draw(gs::integers::<usize>().max_value(5));
        let rotate = tc.draw(gs::integers::<usize>().max_value(5));
        tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap()
            .block_on(async {
                let root = tempfile::tempdir().unwrap();
                let cache = cache(root.path());
                let key = cache
                    .begin(HOST.into(), notice("publisher"))
                    .await
                    .unwrap();
                let mut requests = cache.pending(key.clone()).await.unwrap();
                let selected = requests.remove(slot);
                assert!(
                    cache
                        .accept(key.clone(), "host-b".into(), reply(&selected))
                        .await
                        .is_err()
                );
                let mut overlap = selected.clone();
                overlap.offset += 1;
                overlap.length -= 1;
                assert!(
                    cache
                        .accept(key.clone(), HOST.into(), reply(&overlap))
                        .await
                        .is_err()
                );
                requests.rotate_left(rotate);
                for request in &requests {
                    assert!(
                        cache
                            .accept(key.clone(), HOST.into(), reply(request))
                            .await
                            .unwrap()
                            .is_none()
                    );
                }
                let mut changed = reply(&requests[0]);
                if let ChunkAnswer::Ready { chunk } = &mut changed.answer {
                    chunk.bytes[0] ^= 1;
                }
                assert!(
                    cache
                        .accept(key.clone(), HOST.into(), changed)
                        .await
                        .is_err()
                );
                assert_eq!(
                    cache.pending(key.clone()).await.unwrap(),
                    [selected.clone()]
                );
                assert!(cache.ready(key.clone()).await.unwrap().is_none());
                assert_eq!(
                    cache
                        .accept(key.clone(), HOST.into(), reply(&selected))
                        .await
                        .unwrap()
                        .unwrap()
                        .as_bytes(),
                    ARCHIVE
                );

                let mut damaged = notice("other-publisher");
                let Release::Published { digest, .. } = &mut damaged.release
                else {
                    unreachable!()
                };
                *digest = "12".repeat(32);
                let bad = cache.begin(HOST.into(), damaged).await.unwrap();
                let mut ranges = cache.pending(bad.clone()).await.unwrap();
                let final_range = ranges.pop().unwrap();
                for request in &ranges {
                    cache
                        .accept(bad.clone(), HOST.into(), reply(request))
                        .await
                        .unwrap();
                }
                assert!(
                    cache
                        .accept(bad.clone(), HOST.into(), reply(&final_range))
                        .await
                        .is_err()
                );
                assert!(cache.ready(bad.clone()).await.unwrap().is_none());
                assert_eq!(
                    cache.pending(bad).await.unwrap().len(),
                    ranges.len() + 1
                );
                assert!(cache.ready(key).await.unwrap().is_some());
            });
    }

    #[tokio::test]
    async fn client_release_cache_keeps_protected_archives_during_eviction_and_failures()
     {
        let root = tempfile::tempdir().unwrap();
        let cache = Cache {
            max_reserved_bytes: 3
                * (ARCHIVE.len() as u64 * 2 + MAX_NOTICE_BYTES as u64),
            max_staging: 1,
            ..cache(root.path())
        };
        let installed =
            cache.begin(HOST.into(), notice("installed")).await.unwrap();
        assert!(
            cache
                .begin(HOST.into(), notice("concurrent"))
                .await
                .is_err()
        );
        finish(&cache, &installed).await;
        let rollback =
            cache.begin(HOST.into(), notice("rollback")).await.unwrap();
        finish(&cache, &rollback).await;
        let evictable =
            cache.begin(HOST.into(), notice("evictable")).await.unwrap();
        finish(&cache, &evictable).await;
        cache
            .protect([installed.clone(), rollback.clone()].into())
            .await
            .unwrap();

        let reopened = cache.clone();
        drop(cache);
        let staged =
            reopened.begin(HOST.into(), notice("staged")).await.unwrap();
        assert!(reopened.ready(evictable).await.unwrap().is_none());
        assert!(reopened.begin(HOST.into(), notice("extra")).await.is_err());
        assert!(reopened.ready(staged).await.unwrap().is_none());
        assert_eq!(
            reopened.ready(installed).await.unwrap().unwrap().as_bytes(),
            ARCHIVE
        );
        assert_eq!(
            reopened.ready(rollback).await.unwrap().unwrap().as_bytes(),
            ARCHIVE
        );
    }
    #[hegel::test(test_cases = 24)]
    fn client_release_cache_isolates_damaged_metadata_and_recovers_its_exact_owner(
        tc: hegel::TestCase,
    ) {
        use hegel::generators as gs;
        let damage = tc.draw(gs::integers::<u8>().max_value(3));
        let cross_host = tc.draw(gs::booleans());
        let promoted = tc.draw(gs::booleans());
        let pin = tc.draw(gs::booleans());
        let retained_junk = tc.draw(gs::integers::<usize>().max_value(96));
        tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap()
            .block_on(async {
                let root = tempfile::tempdir().unwrap();
                let first = cache(root.path());
                let target = notice("recovering");
                let sibling = notice("healthy");
                let key =
                    first.begin(HOST.into(), target.clone()).await.unwrap();
                let other =
                    first.begin(HOST.into(), sibling.clone()).await.unwrap();
                finish(&first, &other).await;
                if promoted {
                    finish(&first, &key).await;
                } else {
                    let one =
                        first.pending(key.clone()).await.unwrap().remove(0);
                    first
                        .accept(key.clone(), HOST.into(), reply(&one))
                        .await
                        .unwrap();
                }
                let target_dir = first.dir.join(key.file_name());
                let meta = target_dir.join("notice.json");
                let mut different = notice("wrong-key");
                match damage {
                    0 => fs::write(&meta, b"{").unwrap(),
                    1 => {
                        let mut unsupported =
                            serde_json::to_value(&target).unwrap();
                        unsupported["format"] = 999.into();
                        fs::write(
                            &meta,
                            serde_json::to_vec(&unsupported).unwrap(),
                        )
                        .unwrap();
                    }
                    2 => fs::write(
                        &meta,
                        serde_json::to_vec(&different).unwrap(),
                    )
                    .unwrap(),
                    _ => fs::remove_file(&meta).unwrap(),
                }
                fs::write(target_dir.join("retained"), vec![0; retained_junk])
                    .unwrap();
                first
                    .protect_activation(BTreeSet::from([other.clone()]))
                    .await
                    .unwrap();
                if pin {
                    first.protect(BTreeSet::from([key.clone()])).await.unwrap();
                }
                let size = Entry::load(first.dir.join(other.file_name()))
                    .unwrap()
                    .reserved_bytes();
                let reopened = Cache {
                    max_reserved_bytes: size * 3,
                    ..cache(root.path())
                };
                assert_eq!(
                    reopened.installed_notices(HOST).unwrap(),
                    vec![sibling]
                );
                assert!(
                    reopened.ready(key.clone()).await.unwrap_or(None).is_none()
                );
                if cross_host {
                    different.host = "another-host".into();
                }
                let Release::Published { ref mut digest, .. } =
                    different.release
                else {
                    unreachable!()
                };
                let mut fresh_archive = ARCHIVE.to_vec();
                let version = b"\"version\":\"0.1.0\"";
                let position = fresh_archive
                    .windows(version.len())
                    .position(|part| part == version)
                    .unwrap();
                fresh_archive[position..position + version.len()]
                    .copy_from_slice(b"\"version\":\"0.2.0\"");
                *digest = bundle_digest(&fresh_archive);
                let foreign_host = different.host.clone();
                let foreign_key = Key::for_notice(&different).unwrap();
                assert_eq!(
                    reopened
                        .begin(foreign_host.clone(), different)
                        .await
                        .unwrap(),
                    foreign_key
                );
                for request in
                    reopened.pending(foreign_key.clone()).await.unwrap()
                {
                    reopened
                        .accept(
                            foreign_key.clone(),
                            foreign_host.clone(),
                            reply_from(&request, &fresh_archive),
                        )
                        .await
                        .unwrap();
                }
                assert_eq!(
                    reopened
                        .ready(foreign_key.clone())
                        .await
                        .unwrap()
                        .unwrap()
                        .as_bytes(),
                    fresh_archive
                );
                let (a, b) = tokio::join!(
                    reopened.begin(HOST.into(), target.clone()),
                    reopened.begin(HOST.into(), target)
                );
                assert_eq!(a.unwrap(), key);
                assert_eq!(b.unwrap(), key);
                assert_eq!(
                    reopened.pending(key.clone()).await.unwrap().is_empty(),
                    promoted
                );
                if !promoted {
                    assert_eq!(
                        reopened
                            .pending(key.clone())
                            .await
                            .unwrap()
                            .first()
                            .unwrap()
                            .offset,
                        0
                    );
                    finish(&reopened, &key).await;
                }
                assert_eq!(
                    reopened
                        .ready(other.clone())
                        .await
                        .unwrap()
                        .unwrap()
                        .as_bytes(),
                    ARCHIVE
                );
                assert!(reopened.dir.join(foreign_key.file_name()).exists());
                let total = [key, other, foreign_key]
                    .iter()
                    .map(|key| {
                        let entry = reopened.entry(key).unwrap();
                        entry
                            .reserved_bytes()
                            .max(directory_bytes(&entry.dir).unwrap())
                    })
                    .sum::<u64>();
                assert_eq!(total, reopened.max_reserved_bytes);
            });
    }

    #[tokio::test]
    async fn client_release_cache_accounts_for_damaged_protected_bytes_and_reports_io()
     {
        let root = tempfile::tempdir().unwrap();
        let first = cache(root.path());
        let victim = first.begin(HOST.into(), notice("victim")).await.unwrap();
        let kept = first.begin(HOST.into(), notice("protected")).await.unwrap();
        finish(&first, &victim).await;
        finish(&first, &kept).await;
        first
            .protect_activation(BTreeSet::from([kept.clone()]))
            .await
            .unwrap();
        let victim_dir = first.dir.join(victim.file_name());
        let size = first.entry(&kept).unwrap().reserved_bytes();
        fs::write(victim_dir.join("notice.json"), b"{").unwrap();
        fs::write(victim_dir.join("retained"), vec![0; size as usize]).unwrap();
        let reopened = Cache {
            max_reserved_bytes: 2 * size,
            ..cache(root.path())
        };
        first
            .protect(BTreeSet::from([victim.clone()]))
            .await
            .unwrap();
        let incoming = notice("incoming");
        assert_eq!(
            reopened
                .begin(HOST.into(), incoming.clone())
                .await
                .unwrap_err()
                .to_string(),
            "client release cache is full"
        );
        let injected = reopened.make_room_with(size, true, None, |path| {
            if path == victim_dir {
                Err(io::Error::from_raw_os_error(5))
            } else {
                directory_bytes(path)
            }
        });
        assert_eq!(injected.unwrap_err().raw_os_error(), Some(5));
        assert!(victim_dir.exists());
        first.protect(BTreeSet::new()).await.unwrap();
        let incoming = reopened.begin(HOST.into(), incoming).await.unwrap();
        assert!(!victim_dir.exists());
        assert_eq!(
            reopened.ready(kept).await.unwrap().unwrap().as_bytes(),
            ARCHIVE
        );
        assert!(!reopened.pending(incoming).await.unwrap().is_empty());
    }
    #[hegel::test(test_cases = 12)]
    fn client_release_cache_inventory_matches_bounded_protection_order(
        tc: hegel::TestCase,
    ) {
        use hegel::generators as gs;
        const COUNT: u64 = 136;
        let offset = tc.draw(gs::integers::<u64>().max_value(COUNT - 1));
        let descending = tc.draw(gs::booleans());
        let active = tc.draw(gs::integers::<u64>().min_value(1).max_value(3));
        let pinned = tc.draw(gs::integers::<u64>().min_value(4).max_value(6));
        let selected = 7;
        let retain_pin = tc.draw(gs::booleans());
        tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap()
            .block_on(async {
                let root = tempfile::tempdir().unwrap();
                let cache = Cache::at(root.path());
                let notices = (1..=COUNT)
                    .map(|generation| {
                        let mut release =
                            notice(&format!("publisher-{generation}"));
                        release.generation = generation.try_into().unwrap();
                        release
                    })
                    .collect::<Vec<_>>();
                for index in 0..COUNT {
                    let index =
                        if descending { COUNT - 1 - index } else { index };
                    let notice = &notices[((index + offset) % COUNT) as usize];
                    let key = cache
                        .begin(HOST.to_owned(), notice.clone())
                        .await
                        .unwrap();
                    finish(&cache, &key).await;
                }
                let notice_at =
                    |generation| &notices[(generation - 1) as usize];
                cache
                    .protect_activation(BTreeSet::from([Key::for_notice(
                        notice_at(active),
                    )
                    .unwrap()]))
                    .await
                    .unwrap();
                cache
                    .protect(BTreeSet::from([Key::for_notice(notice_at(
                        pinned,
                    ))
                    .unwrap()]))
                    .await
                    .unwrap();
                if !retain_pin {
                    cache.protect(BTreeSet::new()).await.unwrap();
                }
                let choice =
                    crate::client_release_selection::Identity::from_notice(
                        notice_at(selected),
                    )
                    .unwrap();
                let reopened = Cache::at(root.path());
                let existing =
                    reopened.installed_notices_for(HOST, &[&choice]).unwrap();
                let expected = [selected, active]
                    .into_iter()
                    .chain(retain_pin.then_some(pinned))
                    .chain((8..=COUNT).rev())
                    .take(MAX_INSTALLED_NOTICES)
                    .collect::<BTreeSet<_>>();
                assert_eq!(existing.len(), MAX_INSTALLED_NOTICES);
                assert_eq!(
                    existing
                        .iter()
                        .map(|notice| notice.generation.get())
                        .collect::<BTreeSet<_>>(),
                    expected
                );
                assert!(existing.iter().all(|notice| notice.host == HOST));
                assert_eq!(
                    reopened
                        .installed_archive(HOST, notice_at(selected))
                        .unwrap()
                        .unwrap()
                        .as_bytes(),
                    ARCHIVE
                );
            });
    }
    fn downloaded_offer(
        scope: &ClientScope,
        generation: u8,
    ) -> (Notice, Vec<u8>) {
        let mut bytes = ARCHIVE.to_vec();
        let mut count = heiko_ui_client::bundle::HEADER.len();
        for _ in 0..2 {
            let size =
                u64::from_be_bytes(bytes[count..count + 8].try_into().unwrap());
            count += 8 + size as usize;
        }
        assert_eq!(
            u64::from_be_bytes(bytes[count..count + 8].try_into().unwrap()),
            8
        );
        let count = &mut bytes[count + 8..count + 16];
        let files = u64::from_be_bytes((&*count).try_into().unwrap());
        count.copy_from_slice(&(files + 1).to_be_bytes());
        let asset = vec![generation; 2 * MAX_CHUNK_BYTES as usize];
        let digest = bundle_digest(&asset);
        let hash: Vec<_> = (0..digest.len())
            .step_by(2)
            .map(|i| u8::from_str_radix(&digest[i..i + 2], 16).unwrap())
            .collect();
        for value in [b"assets/verify.bin".as_slice(), &hash, &asset] {
            bytes.extend_from_slice(&(value.len() as u64).to_be_bytes());
            bytes.extend_from_slice(value);
        }
        let mut release = notice("publisher");
        release.host = scope.host.to_string();
        release.generation = u64::from(generation).try_into().unwrap();
        let Release::Published {
            digest,
            bytes: size,
            ..
        } = &mut release.release
        else {
            unreachable!()
        };
        *digest = bundle_digest(&bytes);
        *size = bytes.len() as u64;
        (release, bytes)
    }

    #[tokio::test]
    async fn client_release_cache_retires_four_obsolete_phone_transfers_without_losing_live_ones()
     {
        use crate::client_release_activation::Epoch;

        let root = tempfile::tempdir().unwrap();
        let dir = root.path();
        let scope = ClientScope {
            host: ReplicaId([9; 16]),
            pairing: "phone".into(),
        };
        let cache = Cache::at(dir);
        let protected =
            cache.begin(HOST.into(), notice("protected")).await.unwrap();
        finish(&cache, &protected).await;
        cache
            .protect(BTreeSet::from([protected.clone()]))
            .await
            .unwrap();

        let mut independent = Vec::new();
        for id in ["live-one", "live-two", "live-three"] {
            let key = cache.begin(HOST.into(), notice(id)).await.unwrap();
            independent.push(key);
        }

        let mut retired: Option<(PhoneDownload, ChunkReply)> = None;
        let epoch = Epoch::default();
        for generation in 1..=5 {
            let reopened = Cache::at(dir);
            let (offer, bytes) = downloaded_offer(&scope, generation);
            let key = Key::for_notice(&offer).unwrap();
            let ticket = epoch.advance();
            let transfer = reopened
                .begin_phone_download(
                    scope.clone(),
                    offer.clone(),
                    ticket.clone(),
                )
                .await
                .unwrap();
            let requests = transfer.pending().await.unwrap();
            assert_eq!(requests.len(), 3);
            if let Some((old, reply)) = retired.take() {
                assert_eq!(
                    old.accept(reply).await.unwrap_err().kind(),
                    io::ErrorKind::Interrupted
                );
                assert!(
                    !reopened.dir.join(old.transfer.key.file_name()).exists()
                );
            }
            let first = reply_from(&requests[0], &bytes);
            assert!(transfer.accept(first).await.unwrap().is_none());
            let resumed = Cache::at(dir);
            resumed
                .reconcile_phone_download(
                    DownloadChoice::AwaitingOffer(scope.clone()),
                    ticket.clone(),
                )
                .await
                .unwrap();
            let resumed = resumed
                .begin_phone_download(scope.clone(), offer, ticket)
                .await
                .unwrap();
            assert_eq!(resumed.pending().await.unwrap(), requests[1..]);
            assert_eq!(resumed.transfer.key, key);
            if generation == 5 {
                for request in &requests[1..] {
                    resumed.accept(reply_from(request, &bytes)).await.unwrap();
                }
                assert!(resumed.ready().await.unwrap());
                assert_eq!(
                    reopened
                        .ready(key.clone())
                        .await
                        .unwrap()
                        .unwrap()
                        .as_bytes(),
                    bytes
                );
            } else {
                retired = Some((resumed, reply_from(&requests[1], &bytes)));
            }
        }
        let fourth =
            cache.begin(HOST.into(), notice("live-four")).await.unwrap();
        assert_eq!(
            cache
                .begin(HOST.into(), notice("blocked"))
                .await
                .unwrap_err()
                .to_string(),
            "too many staged client releases"
        );
        independent.push(fourth);
        for key in independent {
            assert_eq!(cache.pending(key).await.unwrap().len(), 1);
        }
        assert_eq!(
            cache.ready(protected).await.unwrap().unwrap().as_bytes(),
            ARCHIVE
        );
    }
    #[hegel::test(test_cases = 24)]
    fn client_release_cache_download_leases_match_restart_and_retirement_model(
        tc: hegel::TestCase,
    ) {
        use hegel::generators as gs;

        use crate::client_release_activation::Epoch;

        let different_pair = tc.draw(gs::booleans());
        let different_host = tc.draw(gs::booleans());
        let obsolete = tc.draw(gs::booleans());
        let canceled = tc.draw(gs::booleans());
        let position = tc.draw(gs::integers::<usize>().max_value(2));
        tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap()
            .block_on(async {
                let root = tempfile::tempdir().unwrap();
                let dir = root.path();
                let scope = ClientScope {
                    host: ReplicaId([1; 16]),
                    pairing: "original".into(),
                };
                let first_cache = Cache::at(dir);
                let (offer, bytes) = downloaded_offer(&scope, 1);
                let first_ticket = Epoch::default().advance();
                let first = first_cache
                    .begin_phone_download(
                        scope.clone(),
                        offer,
                        first_ticket.clone(),
                    )
                    .await
                    .unwrap();
                let requests = first.pending().await.unwrap();
                assert_eq!(requests.len(), 3);
                let lease_file = first_cache.dir.join(PHONE_DOWNLOAD);
                let stored = fs::read(&lease_file).unwrap();
                let serialized: serde_json::Value =
                    serde_json::from_slice(&stored).unwrap();
                assert_eq!(
                    serialized["lease"],
                    first.transfer.lease.to_string()
                );
                let transfer: Transfer =
                    serde_json::from_slice(&stored).unwrap();
                assert!(transfer == first.transfer);
                let reencoded = serde_json::to_vec(&transfer).unwrap();
                assert!(
                    serde_json::from_slice::<Transfer>(&reencoded).unwrap()
                        == first.transfer
                );
                first
                    .accept(reply_from(&requests[position], &bytes))
                    .await
                    .unwrap();

                let restored = Cache::at(dir);
                let mut next_scope = scope.clone();
                if different_pair {
                    next_scope.pairing = "re-paired".into();
                }
                if different_host {
                    next_scope.host = ReplicaId([2; 16]);
                }
                // Distinct Epochs model independent phone processes. An old
                // epoch staying current must not restore a retired disk lease.
                let ticket = Epoch::default().advance();
                let generation = if obsolete { 2 } else { 1 };
                let (offer, _) = downloaded_offer(&next_scope, generation);
                let expected_resume =
                    next_scope == scope && !canceled && !obsolete;
                let decision = if canceled {
                    DownloadChoice::Stop(scope)
                } else {
                    DownloadChoice::AwaitingOffer(next_scope.clone())
                };
                restored
                    .reconcile_phone_download(decision, ticket.clone())
                    .await
                    .unwrap();
                let current = restored
                    .begin_phone_download(next_scope, offer, ticket)
                    .await
                    .unwrap();
                assert!(first_ticket.is_current());
                let pending = current.pending().await.unwrap();
                let mut expected = requests
                    .iter()
                    .map(|request| request.offset)
                    .collect::<Vec<_>>();
                if expected_resume {
                    expected.remove(position);
                    assert_eq!(first.transfer.lease, current.transfer.lease);
                } else {
                    assert_ne!(first.transfer.lease, current.transfer.lease);
                    assert_eq!(
                        first
                            .accept(reply_from(
                                &requests[(position + 1) % 3],
                                &bytes
                            ))
                            .await
                            .unwrap_err()
                            .kind(),
                        io::ErrorKind::Interrupted
                    );
                }
                let on_disk: Transfer =
                    serde_json::from_slice(&fs::read(lease_file).unwrap())
                        .unwrap();
                assert!(on_disk == current.transfer);
                assert_eq!(
                    pending
                        .iter()
                        .map(|request| request.offset)
                        .collect::<Vec<_>>(),
                    expected
                );
                let disk = fs::read_dir(&restored.dir)
                    .unwrap()
                    .filter_map(Result::ok)
                    .filter(|entry| entry.file_type().unwrap().is_dir())
                    .collect::<Vec<_>>();
                assert_eq!(disk.len(), 1);
                let entry = restored.entry(&current.transfer.key).unwrap();
                assert_eq!(disk[0].path(), entry.dir);
                assert!(
                    directory_bytes(&entry.dir).unwrap()
                        <= entry.reserved_bytes()
                );
            });
    }
}

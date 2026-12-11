//! The phones paired with a host, kept in `phones.cbor` as canonical binary
//! CBOR (ADR 0072): the host's stable [`ReplicaId`], each paired phone's
//! name, replica id and SHA-256 token digest (never the token itself), and
//! the durable [`ExecutedIntents`] set keyed by phone [`ReplicaId`].
//!
//! Revoking a phone removes its token entry while preserving its executed
//! intent dots, so re-pairing rotates credentials without re-executing
//! previously accepted intents.

use std::{
    io,
    path::{Path, PathBuf},
    sync::Arc,
    time::{Duration, Instant},
};

use base64::{Engine as _, engine::general_purpose::URL_SAFE_NO_PAD};
use heiko_crdt::{
    canonical::{self, CanonicalError},
    dot::{Dot, DotContext, ReplicaId},
    types::ExecutedIntents,
};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use crate::{clock::Clock, pairing::PairingSecret, wire::Refusal};

/// File name of the host's paired-devices and executed-intents store.
pub const FILE: &str = "phones.cbor";

/// How long a pairing secret stays good.
pub const SECRET_LIFETIME: Duration = Duration::from_secs(5 * 60);

/// Maximum consecutive failed pairing guesses before the active pairing secret
/// is invalidated to prevent online brute force.
pub const MAX_SECRET_FAILURES: u32 = 5;

const FORMAT_VERSION: u32 = 1;

fn format_version() -> u32 {
    FORMAT_VERSION
}

/// Constant-time byte-slice equality for secrets and token digests.
fn ct_eq(a: &[u8], b: &[u8]) -> bool {
    constant_time_eq::constant_time_eq(a, b)
}

/// A paired phone, as the host lists it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Device {
    pub id: String,
    pub name: String,
    /// RFC 3339, UTC.
    pub paired_at: String,
    /// When it last connected; RFC 3339, UTC.
    pub last_seen: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub(crate) struct Stored {
    device: Device,
    /// The phone's stable replica identity, kept across re-pairings.
    replica: ReplicaId,
    /// Hexadecimal SHA-256 of the device token.
    token_sha256: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct DevicesData {
    #[serde(default = "format_version")]
    version: u32,
    host_id: ReplicaId,
    devices: Vec<Stored>,
    executed: ExecutedIntents,
}

#[derive(Debug, thiserror::Error)]
pub enum DevicesError {
    #[error("could not read or write the paired phones: {0}")]
    Io(#[from] io::Error),
    #[error("the paired phones' file is not valid: {0}")]
    Cbor(#[from] CanonicalError),
}

/// Reads the paired devices currently persisted in `dir/phones.cbor`, or an
/// empty list if the file does not exist yet.
pub fn read_devices(dir: &Path) -> Result<Vec<Device>, DevicesError> {
    let bytes = match std::fs::read(dir.join(FILE)) {
        Ok(bytes) => bytes,
        Err(error) if error.kind() == io::ErrorKind::NotFound => {
            return Ok(Vec::new());
        }
        Err(error) => return Err(error.into()),
    };
    let data: DevicesData = canonical::decode(&bytes)?;
    Ok(data.devices.into_iter().map(|s| s.device).collect())
}

pub struct Devices {
    path: PathBuf,
    host_id: ReplicaId,
    list: Vec<Stored>,
    executed: ExecutedIntents,
    secret: Option<(PairingSecret, Instant)>,
    /// Consecutive wrong pairing guesses against the currently open secret.
    secret_failures: u32,
    /// How often the secret was opened, closed or used: a pairing put
    /// back opens its secret again only if this is as it left it.
    secret_turns: u64,
    clock: Arc<dyn Clock>,
}

/// What puts back a change to the devices that could not be saved.
#[derive(Debug)]
pub struct Undo(UndoInner);

impl Undo {
    pub(crate) fn take(dot: Dot) -> Self {
        Self(UndoInner::Take { dot })
    }
}

#[derive(Debug)]
enum UndoInner {
    /// Device `id` paired, with `secret`, the one open before, at the
    /// secret's turn `turns`.
    Pair {
        id: String,
        secret: Option<(PairingSecret, Instant)>,
        turns: u64,
    },
    /// Device `id` resumed, and was last seen at `last_seen` before.
    Resume {
        id: String,
        last_seen: Option<String>,
    },
    /// A new intent `dot` was recorded as taken in memory and must be
    /// removed if the save failed.
    Take { dot: Dot },
    /// Device `stored` was revoked at `index` in `list` and must be restored
    /// if the save failed.
    Revoke { stored: Box<Stored>, index: usize },
    /// Device `id` was renamed from `previous` and must be restored if the
    /// save failed.
    Rename { id: String, previous: String },
}

/// The devices, as the server keeps them, and their file: each change
/// is made in memory, then saved with [`DevicesFile::save`].
pub(crate) struct DevicesFile {
    devices: std::sync::Mutex<Devices>,
    /// Snapshot of `executed` as of the most recent durable `phones.cbor`
    /// write, so heartbeats never advertise an in-flight uncommitted intent.
    durable_executed: std::sync::Mutex<ExecutedIntents>,
    /// The saves, one at a time, each writing the state as it is when
    /// its turn comes: so they never land out of order.
    saving: tokio::sync::Mutex<()>,
}

impl DevicesFile {
    pub(crate) async fn load(
        dir: &Path,
        clock: Arc<dyn Clock>,
    ) -> Result<Self, DevicesError> {
        let loaded = Devices::load(dir, clock).await?;
        let durable_executed = loaded.executed.clone();
        Ok(Self {
            devices: std::sync::Mutex::new(loaded),
            durable_executed: std::sync::Mutex::new(durable_executed),
            saving: tokio::sync::Mutex::new(()),
        })
    }

    /// The devices, to read or change in memory. Never held across a
    /// save.
    pub(crate) fn lock(&self) -> std::sync::MutexGuard<'_, Devices> {
        self.devices.lock().expect("not poisoned")
    }

    /// Returns the durably persisted executed-intent frontier for `device_id`,
    /// scoped strictly to that device's replica.
    pub(crate) fn executed_for_device(&self, device_id: &str) -> DotContext {
        let replica = {
            let devices = self.lock();
            devices
                .list
                .iter()
                .find(|stored| stored.device.id == device_id)
                .map(|stored| stored.replica)
        };
        let Some(replica) = replica else {
            return DotContext::new();
        };
        self.durable_executed
            .lock()
            .expect("not poisoned")
            .for_replica(replica)
    }

    /// Writes the state as it is now, through tokio's files (ADR 0028).
    /// It holds token digests: only its owner may read it.
    #[cfg(test)]
    pub(crate) async fn save(&self) -> Result<(), DevicesError> {
        let _turn = self.saving.lock().await;
        self.write().await
    }

    /// Saves as [`DevicesFile::save`] does, and if that fails, puts
    /// back the change `undo` is for, before any other save may write
    /// it.
    pub(crate) async fn save_or_undo(
        &self,
        undo: Undo,
    ) -> Result<(), DevicesError> {
        let _turn = self.saving.lock().await;
        let saved = self.write().await;
        if saved.is_err() {
            self.lock().undo(undo);
        }
        saved
    }

    /// Writes the state as it is now; the caller holds the turn.
    async fn write(&self) -> Result<(), DevicesError> {
        let (path, data) = {
            let devices = self.lock();
            let data = DevicesData {
                version: FORMAT_VERSION,
                host_id: devices.host_id,
                devices: devices.list.clone(),
                executed: devices.executed.clone(),
            };
            (devices.path.clone(), data)
        };
        let bytes = canonical::encode(&data)?;
        heiko_ai::files::write_private_async(&path, &bytes).await?;
        *self.durable_executed.lock().expect("not poisoned") = data.executed;
        Ok(())
    }
}

impl Devices {
    /// Creates an empty, in-memory device registry with no backing file on
    /// disk, for pure sans-I/O drivers and tests.
    pub fn in_memory(clock: Arc<dyn Clock>) -> Self {
        Self {
            path: PathBuf::new(),
            host_id: ReplicaId::random(),
            list: Vec::new(),
            executed: ExecutedIntents::new(),
            secret: None,
            secret_failures: 0,
            secret_turns: 0,
            clock,
        }
    }

    /// Encodes the durable device registry and executed-intent log as
    /// canonical CBOR bytes (the exact on-disk `phones.cbor` format).
    pub fn encode(&self) -> Result<Vec<u8>, DevicesError> {
        let data = DevicesData {
            version: FORMAT_VERSION,
            host_id: self.host_id,
            devices: self.list.clone(),
            executed: self.executed.clone(),
        };
        Ok(canonical::encode(&data)?)
    }

    /// Decodes a canonical CBOR `phones.cbor` snapshot into an in-memory
    /// [`Devices`] instance (e.g., to simulate a host restart without disk).
    pub fn decode(
        bytes: &[u8],
        clock: Arc<dyn Clock>,
    ) -> Result<Self, DevicesError> {
        let data: DevicesData = canonical::decode(bytes)?;
        Ok(Self {
            path: PathBuf::new(),
            host_id: data.host_id,
            list: data.devices,
            executed: data.executed,
            secret: None,
            secret_failures: 0,
            secret_turns: 0,
            clock,
        })
    }

    pub(crate) async fn load(
        dir: &Path,
        clock: Arc<dyn Clock>,
    ) -> Result<Self, DevicesError> {
        let path = dir.join(FILE);
        let data = match tokio::fs::read(&path).await {
            Ok(bytes) => match canonical::decode::<DevicesData>(&bytes) {
                Ok(data) => data,
                Err(error) => {
                    heiko_ai::files::backup_corrupt_async(&path, &error).await;
                    DevicesData {
                        version: FORMAT_VERSION,
                        host_id: ReplicaId::random(),
                        devices: Vec::new(),
                        executed: ExecutedIntents::new(),
                    }
                }
            },
            Err(error) if error.kind() == io::ErrorKind::NotFound => {
                DevicesData {
                    version: FORMAT_VERSION,
                    host_id: ReplicaId::random(),
                    devices: Vec::new(),
                    executed: ExecutedIntents::new(),
                }
            }
            Err(error) => return Err(error.into()),
        };
        Ok(Self {
            path,
            host_id: data.host_id,
            list: data.devices,
            executed: data.executed,
            secret: None,
            secret_failures: 0,
            secret_turns: 0,
            clock,
        })
    }

    pub fn host_id(&self) -> ReplicaId {
        self.host_id
    }

    pub fn list(&self) -> Vec<Device> {
        self.list
            .iter()
            .map(|stored| stored.device.clone())
            .collect()
    }

    /// Executed intent dots recorded for `replica` (persisted across
    /// host restarts and device revocations).
    pub fn executed_for(&self, replica: ReplicaId) -> DotContext {
        self.executed.for_replica(replica)
    }

    /// Executed intent dots recorded for paired device `device_id`, scoped
    /// strictly to that device's replica.
    pub fn executed_for_device(&self, device_id: &str) -> DotContext {
        self.list
            .iter()
            .find(|stored| stored.device.id == device_id)
            .map(|stored| self.executed.for_replica(stored.replica))
            .unwrap_or_default()
    }

    /// A new pairing secret, in place of any open one.
    pub fn open_secret(&mut self) -> PairingSecret {
        let secret = PairingSecret::random();
        self.secret = Some((secret.clone(), self.clock.instant()));
        self.secret_failures = 0;
        self.secret_turns += 1;
        secret
    }

    pub fn close_secret(&mut self) {
        self.secret = None;
        self.secret_failures = 0;
        self.secret_turns += 1;
    }

    /// Trades the open secret for a new device and its token, bound to the
    /// phone's stable `replica`, and what puts them back. The secret works
    /// once and closes automatically after [`MAX_SECRET_FAILURES`] failed
    /// guesses. Like every change here, it is made in memory:
    /// [`DevicesFile::save`] writes it.
    pub fn pair(
        &mut self,
        secret: &str,
        name: &str,
        replica: ReplicaId,
    ) -> Result<(Device, String, Undo), Refusal> {
        let live = self.secret.as_ref().is_some_and(|(_, at)| {
            self.clock.instant().saturating_duration_since(*at)
                < SECRET_LIFETIME
        });
        let matched = live
            && self.secret.as_ref().is_some_and(|(open, _)| {
                PairingSecret::typed(secret).is_ok_and(|typed| {
                    ct_eq(typed.as_str().as_bytes(), open.as_str().as_bytes())
                })
            });
        if !matched {
            if live {
                self.secret_failures += 1;
                if self.secret_failures >= MAX_SECRET_FAILURES {
                    self.close_secret();
                }
            }
            return Err(Refusal::BadSecret);
        }
        let open = self.secret.take();
        self.secret_failures = 0;
        self.secret_turns += 1;
        let token = random_text(32);
        let now = heiko_ai::time::rfc3339(heiko_ai::time::now_seconds());
        let name = name.trim();
        let device = Device {
            id: random_text(9),
            name: if name.is_empty() { "Phone" } else { name }.to_owned(),
            paired_at: now.clone(),
            last_seen: Some(now),
        };
        self.list.push(Stored {
            device: device.clone(),
            replica,
            token_sha256: digest(&token),
        });
        let undo = Undo(UndoInner::Pair {
            id: device.id.clone(),
            secret: open,
            turns: self.secret_turns,
        });
        Ok((device, token, undo))
    }

    /// The device a token and `replica` belong to, marked as seen now, and
    /// what puts back when it was seen before.
    pub fn resume(
        &mut self,
        token: &str,
        replica: ReplicaId,
    ) -> Option<(Device, Undo)> {
        let hash = digest(token);
        let stored = self.list.iter_mut().find(|stored| {
            ct_eq(stored.token_sha256.as_bytes(), hash.as_bytes())
                && stored.replica == replica
        })?;
        let last_seen = stored
            .device
            .last_seen
            .replace(heiko_ai::time::rfc3339(heiko_ai::time::now_seconds()));
        let undo = Undo(UndoInner::Resume {
            id: stored.device.id.clone(),
            last_seen,
        });
        Some((stored.device.clone(), undo))
    }

    /// Puts back a change that could not be saved: the device paired is
    /// gone and its secret pairs again, unless another was opened or
    /// closed since; the device resumed was last seen when it was
    /// before; the request taken is not.
    pub fn undo(&mut self, undo: Undo) {
        match undo.0 {
            UndoInner::Pair { id, secret, turns } => {
                self.list.retain(|stored| stored.device.id != id);
                if self.secret_turns == turns {
                    self.secret = secret;
                }
            }
            UndoInner::Resume { id, last_seen } => {
                if let Some(stored) =
                    self.list.iter_mut().find(|stored| stored.device.id == id)
                {
                    stored.device.last_seen = last_seen;
                }
            }
            UndoInner::Take { dot } => {
                self.executed.remove(dot);
            }
            UndoInner::Revoke { stored, index } => {
                if !self.list.iter().any(|s| s.device.id == stored.device.id) {
                    let at = index.min(self.list.len());
                    self.list.insert(at, *stored);
                }
            }
            UndoInner::Rename { id, previous } => {
                if let Some(stored) =
                    self.list.iter_mut().find(|stored| stored.device.id == id)
                {
                    stored.device.name = previous;
                }
            }
        }
    }

    /// Forgets a device; its token is refused from now on, while its
    /// replica's executed intents remain recorded so re-pairing never
    /// duplicates an already-executed request.
    pub fn revoke(&mut self, id: &str) -> Option<Undo> {
        let index =
            self.list.iter().position(|stored| stored.device.id == id)?;
        let stored = self.list.remove(index);
        Some(Undo(UndoInner::Revoke {
            stored: Box::new(stored),
            index,
        }))
    }

    /// Returns the paired [`Device`] for `id`, or `None` if revoked/unknown.
    pub fn device(&self, id: &str) -> Option<Device> {
        self.list
            .iter()
            .find(|stored| stored.device.id == id)
            .map(|stored| stored.device.clone())
    }

    /// Whether `dot` has already been durably recorded as executed (or is the
    /// invalid zero counter).
    pub fn is_executed(&self, dot: Dot) -> bool {
        dot.counter == 0 || self.executed.contains(dot)
    }

    /// Records `dot` as executed in memory regardless of whether the device is
    /// still paired (revoked replicas still preserve their executed dots so
    /// re-pairing never duplicates an already-committed request). Returns
    /// `true` if `dot` was newly inserted.
    pub fn record_executed(&mut self, dot: Dot) -> bool {
        self.executed.take(dot)
    }

    /// Whether request `dot` from currently-paired device `id` is new and
    /// so taken now: one taken already (even before revocation + re-pair)
    /// is not taken again. Returns `None` if `id` is no longer paired.
    #[cfg(test)]
    pub(crate) fn take(
        &mut self,
        id: &str,
        dot: Dot,
    ) -> Option<(bool, Device)> {
        let device = self
            .list
            .iter()
            .find(|stored| stored.device.id == id)?
            .device
            .clone();
        let taken = self.executed.take(dot);
        Some((taken, device))
    }

    pub fn rename(&mut self, id: &str, name: &str) -> Option<Undo> {
        let stored =
            self.list.iter_mut().find(|stored| stored.device.id == id)?;
        let previous =
            std::mem::replace(&mut stored.device.name, name.trim().to_owned());
        Some(Undo(UndoInner::Rename {
            id: id.to_owned(),
            previous,
        }))
    }
}

fn digest(token: &str) -> String {
    Sha256::digest(token.as_bytes())
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect()
}

/// `len` random bytes, as base64url.
fn random_text(len: usize) -> String {
    let mut bytes = vec![0; len];
    crate::random(&mut bytes);
    URL_SAFE_NO_PAD.encode(bytes)
}

#[cfg(test)]
#[allow(
    clippy::disallowed_methods,
    reason = "a test is a synchronous entry point (ADR 0028)"
)]
mod tests {
    use std::fs;

    use super::*;

    /// Runs `future` to its end, for the tests.
    fn run<T>(future: impl std::future::Future<Output = T>) -> T {
        tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap()
            .block_on(future)
    }

    /// The devices kept in `dir`, after `change` and a save.
    fn changed<T>(dir: &Path, change: impl FnOnce(&mut Devices) -> T) -> T {
        run(async {
            let file = DevicesFile::load(dir, Arc::new(crate::SystemClock))
                .await
                .unwrap();
            let made = change(&mut file.lock());
            file.save().await.unwrap();
            made
        })
    }

    fn contains_slice(haystack: &[u8], needle: &[u8]) -> bool {
        !needle.is_empty()
            && haystack
                .windows(needle.len())
                .any(|window| window == needle)
    }

    #[test]
    fn a_secret_pairs_once_and_the_token_resumes() {
        let dir = tempfile::tempdir().unwrap();
        let replica = ReplicaId::random();
        let file =
            run(DevicesFile::load(dir.path(), Arc::new(crate::SystemClock)))
                .unwrap();
        let mut devices = file.lock();
        let secret = devices.open_secret();
        assert_eq!(
            devices.pair("22222222", "Pixel", replica).unwrap_err(),
            Refusal::BadSecret
        );
        let (device, token, _) = devices
            .pair(&secret.to_string().to_lowercase(), " Pixel ", replica)
            .unwrap();
        assert_eq!(device.name, "Pixel");
        assert_eq!(
            devices.pair(secret.as_str(), "again", replica).unwrap_err(),
            Refusal::BadSecret
        );
        drop(devices);
        run(file.save()).unwrap();
        // What is kept is read back, and holds no raw token.
        let bytes = fs::read(dir.path().join(FILE)).unwrap();
        assert!(!contains_slice(&bytes, token.as_bytes()));
        changed(dir.path(), |read| {
            assert_eq!(read.resume(&token, replica).unwrap().0.id, device.id);
            assert!(read.resume(&token, ReplicaId::random()).is_none());
            assert!(read.rename(&device.id, "Pixel 9").is_some());
        });
        changed(dir.path(), |read| {
            assert_eq!(read.list()[0].name, "Pixel 9");
            assert!(read.revoke(&device.id).is_some());
        });
        changed(dir.path(), |read| {
            assert!(read.resume(&token, replica).is_none());
        });
    }

    /// A request taken stays taken across a restart of the host AND across
    /// revocation + re-pairing of the same replica: sent again, it is not
    /// taken twice.
    #[test]
    fn a_request_is_taken_once_across_restarts_and_repairs() {
        let dir = tempfile::tempdir().unwrap();
        let replica = ReplicaId::random();
        let (host_id, device) = changed(dir.path(), |devices| {
            let secret = devices.open_secret();
            let (device, ..) =
                devices.pair(secret.as_str(), "Pixel", replica).unwrap();
            assert!(devices.take(&device.id, Dot::new(replica, 7)).unwrap().0);
            assert!(!devices.take(&device.id, Dot::new(replica, 7)).unwrap().0);
            (devices.host_id(), device)
        });
        changed(dir.path(), |read| {
            assert_eq!(read.host_id(), host_id);
            assert!(
                !read.take(&device.id, Dot::new(replica, 7)).unwrap().0,
                "taken before the restart"
            );
            assert!(read.take(&device.id, Dot::new(replica, 8)).unwrap().0);
            assert!(read.revoke(&device.id).is_some());
        });
        // Re-pair same replica: previously executed dots remain recorded!
        changed(dir.path(), |read| {
            let secret = read.open_secret();
            let (new_device, ..) =
                read.pair(secret.as_str(), "Pixel", replica).unwrap();
            assert_ne!(new_device.id, device.id);
            let executed = read.executed_for(replica);
            assert!(executed.contains(Dot::new(replica, 7)));
            assert!(executed.contains(Dot::new(replica, 8)));
            assert!(
                !read.take(&new_device.id, Dot::new(replica, 7)).unwrap().0
            );
            assert!(read.take(&new_device.id, Dot::new(replica, 9)).unwrap().0);
        });
    }

    /// A code closed while a pairing with it could not be saved stays
    /// closed: the property found the pairing put back opening it
    /// again.
    #[test]
    fn a_code_closed_meanwhile_stays_closed() {
        secret_turns(&[Turn::Open, Turn::Pair, Turn::Close, Turn::Unsaved]);
    }

    /// What happens to the pairing secret, in turn.
    #[derive(Debug, Clone, Copy)]
    enum Turn {
        /// A new code is shown, in place of any.
        Open,
        /// The code shown is closed.
        Close,
        /// A phone pairs with the code shown last.
        Pair,
        /// The last pairing not yet put back could not be saved.
        Unsaved,
    }

    hegel::pretty_print_as_debug!(Turn);

    /// The secret open, against a model: a pairing put back opens its
    /// secret again only when nothing opened, closed or used a secret
    /// since; a code closed or replaced meanwhile stays so.
    #[hegel::test(test_cases = 300)]
    fn a_pairing_put_back_reopens_only_its_own_secret(tc: hegel::TestCase) {
        let turns = tc.draw(
            hegel::generators::vecs(hegel::generators::sampled_from(vec![
                Turn::Open,
                Turn::Close,
                Turn::Pair,
                Turn::Pair,
                Turn::Unsaved,
            ]))
            .max_size(10),
        );
        secret_turns(&turns);
    }

    fn secret_turns(turns: &[Turn]) {
        let dir = tempfile::tempdir().unwrap();
        let file =
            run(DevicesFile::load(dir.path(), Arc::new(crate::SystemClock)))
                .unwrap();
        let mut devices = file.lock();
        let mut shown: Option<PairingSecret> = None;
        let mut open: Option<PairingSecret> = None;
        let mut paired: Vec<(Undo, Option<PairingSecret>)> = Vec::new();
        for turn in turns {
            match turn {
                Turn::Open => {
                    let secret = devices.open_secret();
                    shown = Some(secret.clone());
                    open = Some(secret);
                    for (_, used) in &mut paired {
                        *used = None;
                    }
                }
                Turn::Close => {
                    devices.close_secret();
                    open = None;
                    for (_, used) in &mut paired {
                        *used = None;
                    }
                }
                Turn::Pair => {
                    let Some(secret) = &shown else { continue };
                    let made = devices.pair(
                        secret.as_str(),
                        "Pixel",
                        ReplicaId::random(),
                    );
                    assert_eq!(made.is_ok(), open.as_ref() == Some(secret));
                    if let Ok((.., undo)) = made {
                        for (_, used) in &mut paired {
                            *used = None;
                        }
                        paired.push((undo, open.take()));
                    }
                }
                Turn::Unsaved => {
                    let Some((undo, used)) = paired.pop() else {
                        continue;
                    };
                    devices.undo(undo);
                    if used.is_some() {
                        open = used;
                    }
                }
            }
            assert_eq!(
                devices.secret.as_ref().map(|(secret, _)| secret),
                open.as_ref(),
                "the secret open after {turn:?}, in {turns:?}"
            );
            assert_eq!(devices.list().len(), paired.len());
        }
    }

    #[test]
    fn secret_locks_out_after_max_failed_guesses() {
        let dir = tempfile::tempdir().unwrap();
        let file =
            run(DevicesFile::load(dir.path(), Arc::new(crate::SystemClock)))
                .unwrap();
        let mut devices = file.lock();
        let secret = devices.open_secret();
        for _ in 0..(MAX_SECRET_FAILURES - 1) {
            assert_eq!(
                devices
                    .pair("wrong-guess", "Bad", ReplicaId::random())
                    .unwrap_err(),
                Refusal::BadSecret
            );
            assert!(devices.secret.is_some());
        }
        // Final wrong guess closes the open secret.
        assert_eq!(
            devices
                .pair("wrong-guess", "Bad", ReplicaId::random())
                .unwrap_err(),
            Refusal::BadSecret
        );
        assert!(devices.secret.is_none());
        // Even the real secret is now rejected until a fresh one is opened.
        assert_eq!(
            devices
                .pair(secret.as_str(), "Good", ReplicaId::random())
                .unwrap_err(),
            Refusal::BadSecret
        );
        // Opening a new secret resets the failure counter.
        let fresh = devices.open_secret();
        assert!(
            devices
                .pair(fresh.as_str(), "Good", ReplicaId::random())
                .is_ok()
        );
    }

    #[test]
    fn corrupt_phones_cbor_is_backed_up_and_recovers() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join(FILE);
        std::fs::write(&path, b"corrupt-garbage").unwrap();
        let loaded =
            run(Devices::load(dir.path(), Arc::new(crate::SystemClock)))
                .unwrap();
        assert!(loaded.list().is_empty());
        assert!(!path.exists());
        assert_eq!(
            std::fs::read(dir.path().join(format!("{FILE}.corrupt"))).unwrap(),
            b"corrupt-garbage"
        );
    }

    /// Regression: `revoke` and `rename` must roll back their in-memory
    /// mutations when `save_or_undo` fails to persist `phones.cbor`.
    #[test]
    fn revoke_and_rename_roll_back_when_save_fails() {
        let dir = tempfile::tempdir().unwrap();
        let replica = ReplicaId::random();
        let file =
            run(DevicesFile::load(dir.path(), Arc::new(crate::SystemClock)))
                .unwrap();
        let (device, token) = {
            let mut d = file.lock();
            let secret = d.open_secret();
            let (device, token, _) =
                d.pair(secret.as_str(), "Pixel", replica).unwrap();
            (device, token)
        };
        run(file.save()).unwrap();

        // Replace `phones.cbor` with a non-empty directory so subsequent
        // atomic renames onto it fail with an I/O error (`EISDIR` / `ENOTEMPTY`).
        let path = dir.path().join(FILE);
        fs::remove_file(&path).unwrap();
        fs::create_dir(&path).unwrap();
        fs::write(path.join("block"), b"x").unwrap();

        let rename_undo = file.lock().rename(&device.id, "Broken").unwrap();
        assert!(run(file.save_or_undo(rename_undo)).is_err());
        assert_eq!(file.lock().list()[0].name, "Pixel");

        let revoke_undo = file.lock().revoke(&device.id).unwrap();
        assert!(run(file.save_or_undo(revoke_undo)).is_err());
        assert_eq!(file.lock().list().len(), 1);
        assert!(file.lock().resume(&token, replica).is_some());
    }
}

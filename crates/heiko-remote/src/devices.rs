//! The phones paired with a host, kept in `phones.json`: by name, with
//! the SHA-256 of each one's token, never the token itself. And the one
//! pairing secret that may be open at a time.

use std::{
    io,
    path::{Path, PathBuf},
    sync::Arc,
    time::{Duration, Instant},
};

use base64::{Engine as _, engine::general_purpose::URL_SAFE_NO_PAD};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use crate::{clock::Clock, pairing::PairingSecret, wire::Refusal};

const FILE: &str = "phones.json";

/// How long a pairing secret stays good.
pub const SECRET_LIFETIME: Duration = Duration::from_secs(5 * 60);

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
struct Stored {
    #[serde(flatten)]
    device: Device,
    /// Hexadecimal SHA-256 of the device token.
    token_sha256: String,
    /// The number of the last request taken from it (`crate::outbox`).
    #[serde(default)]
    last_up: Option<u64>,
}

#[derive(Debug, thiserror::Error)]
pub enum DevicesError {
    #[error("could not read or write the paired phones: {0}")]
    Io(#[from] io::Error),
    #[error("the paired phones' file is not valid: {0}")]
    Json(#[from] serde_json::Error),
}

pub(crate) struct Devices {
    path: PathBuf,
    list: Vec<Stored>,
    secret: Option<(PairingSecret, Instant)>,
    /// How often the secret was opened, closed or used: a pairing put
    /// back opens its secret again only if this is as it left it.
    secret_turns: u64,
    clock: Arc<dyn Clock>,
}

/// What puts back a change to the devices that could not be saved.
#[derive(Debug)]
pub(crate) enum Undo {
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
    /// A request was taken from device `id`, whose last one taken was
    /// `before`.
    Take { id: String, before: Option<u64> },
}

/// The devices, as the server keeps them, and their file: each change
/// is made in memory, then saved with [`DevicesFile::save`].
pub(crate) struct DevicesFile {
    devices: std::sync::Mutex<Devices>,
    /// The saves, one at a time, each writing the list as it is when
    /// its turn comes: so they never land out of order.
    saving: tokio::sync::Mutex<()>,
}

impl DevicesFile {
    pub(crate) async fn load(
        dir: &Path,
        clock: Arc<dyn Clock>,
    ) -> Result<Self, DevicesError> {
        Ok(Self {
            devices: std::sync::Mutex::new(Devices::load(dir, clock).await?),
            saving: tokio::sync::Mutex::new(()),
        })
    }

    /// The devices, to read or change in memory. Never held across a
    /// save.
    pub(crate) fn lock(&self) -> std::sync::MutexGuard<'_, Devices> {
        self.devices.lock().expect("not poisoned")
    }

    /// Writes the list as it is now, through tokio's files (ADR 0028).
    /// It holds token digests: only its owner may read it.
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

    /// Writes the list as it is now; the caller holds the turn.
    async fn write(&self) -> Result<(), DevicesError> {
        let (path, list) = {
            let devices = self.lock();
            (
                devices.path.clone(),
                serde_json::to_vec_pretty(&devices.list)?,
            )
        };
        heiko_ai::files::write_private_async(&path, &list).await?;
        Ok(())
    }
}

impl Devices {
    pub(crate) async fn load(
        dir: &Path,
        clock: Arc<dyn Clock>,
    ) -> Result<Self, DevicesError> {
        let path = dir.join(FILE);
        let list = match tokio::fs::read(&path).await {
            Ok(bytes) => serde_json::from_slice(&bytes)?,
            Err(error) if error.kind() == io::ErrorKind::NotFound => Vec::new(),
            Err(error) => return Err(error.into()),
        };
        Ok(Self {
            path,
            list,
            secret: None,
            secret_turns: 0,
            clock,
        })
    }

    pub(crate) fn list(&self) -> Vec<Device> {
        self.list
            .iter()
            .map(|stored| stored.device.clone())
            .collect()
    }

    /// A new pairing secret, in place of any open one.
    pub(crate) fn open_secret(&mut self) -> PairingSecret {
        let secret = PairingSecret::random();
        self.secret = Some((secret.clone(), self.clock.instant()));
        self.secret_turns += 1;
        secret
    }

    pub(crate) fn close_secret(&mut self) {
        self.secret = None;
        self.secret_turns += 1;
    }

    /// Trades the open secret for a new device and its token, and what
    /// puts them back. The secret works once. Like every change here, it
    /// is made in memory: [`DevicesFile::save`] writes it.
    pub(crate) fn pair(
        &mut self,
        secret: &str,
        name: &str,
    ) -> Result<(Device, String, Undo), Refusal> {
        let open = self.secret.as_ref().is_some_and(|(open, at)| {
            self.clock.instant().saturating_duration_since(*at)
                < SECRET_LIFETIME
                && PairingSecret::typed(secret).as_ref() == Ok(open)
        });
        if !open {
            return Err(Refusal::BadSecret);
        }
        let open = self.secret.take();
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
            token_sha256: digest(&token),
            last_up: None,
        });
        let undo = Undo::Pair {
            id: device.id.clone(),
            secret: open,
            turns: self.secret_turns,
        };
        Ok((device, token, undo))
    }

    /// The device a token belongs to, marked as seen now, and what puts
    /// back when it was seen before.
    pub(crate) fn resume(&mut self, token: &str) -> Option<(Device, Undo)> {
        let hash = digest(token);
        let stored = self
            .list
            .iter_mut()
            .find(|stored| stored.token_sha256 == hash)?;
        let last_seen = stored.device.last_seen.replace(
            heiko_ai::time::rfc3339(heiko_ai::time::now_seconds()),
        );
        let undo = Undo::Resume {
            id: stored.device.id.clone(),
            last_seen,
        };
        Some((stored.device.clone(), undo))
    }

    /// Puts back a change that could not be saved: the device paired is
    /// gone and its secret pairs again, unless another was opened or
    /// closed since; the device resumed was last seen when it was
    /// before; the request taken is not.
    pub(crate) fn undo(&mut self, undo: Undo) {
        match undo {
            Undo::Pair { id, secret, turns } => {
                self.list.retain(|stored| stored.device.id != id);
                if self.secret_turns == turns {
                    self.secret = secret;
                }
            }
            Undo::Resume { id, last_seen } => {
                if let Some(stored) =
                    self.list.iter_mut().find(|stored| stored.device.id == id)
                {
                    stored.device.last_seen = last_seen;
                }
            }
            Undo::Take { id, before } => {
                if let Some(stored) =
                    self.list.iter_mut().find(|stored| stored.device.id == id)
                {
                    stored.last_up = before;
                }
            }
        }
    }

    /// Forgets a device; its token is refused from now on.
    pub(crate) fn revoke(&mut self, id: &str) -> bool {
        let before = self.list.len();
        self.list.retain(|stored| stored.device.id != id);
        self.list.len() != before
    }

    /// Whether request `up` from phone `id` is new, and so taken now: one
    /// taken already is not taken again.
    pub(crate) fn take(&mut self, id: &str, up: u64) -> bool {
        let Some(stored) =
            self.list.iter_mut().find(|stored| stored.device.id == id)
        else {
            return false;
        };
        if !crate::outbox::is_new(stored.last_up, up) {
            return false;
        }
        stored.last_up = Some(up);
        true
    }

    /// The number of the last request taken from phone `id`.
    pub(crate) fn last_up(&self, id: &str) -> Option<u64> {
        self.list
            .iter()
            .find(|stored| stored.device.id == id)
            .and_then(|stored| stored.last_up)
    }

    pub(crate) fn rename(&mut self, id: &str, name: &str) -> bool {
        let Some(stored) =
            self.list.iter_mut().find(|stored| stored.device.id == id)
        else {
            return false;
        };
        stored.device.name = name.trim().to_owned();
        true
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

    #[test]
    fn a_secret_pairs_once_and_the_token_resumes() {
        let dir = tempfile::tempdir().unwrap();
        let file =
            run(DevicesFile::load(dir.path(), Arc::new(crate::SystemClock)))
                .unwrap();
        let mut devices = file.lock();
        let secret = devices.open_secret();
        assert_eq!(
            devices.pair("22222222", "Pixel").unwrap_err(),
            Refusal::BadSecret
        );
        let (device, token, _) = devices
            .pair(&secret.to_string().to_lowercase(), " Pixel ")
            .unwrap();
        assert_eq!(device.name, "Pixel");
        assert_eq!(
            devices.pair(secret.as_str(), "again").unwrap_err(),
            Refusal::BadSecret
        );
        drop(devices);
        run(file.save()).unwrap();
        // What is kept is read back, and holds no token.
        let text = fs::read_to_string(dir.path().join(FILE)).unwrap();
        assert!(!text.contains(&token));
        changed(dir.path(), |read| {
            assert_eq!(read.resume(&token).unwrap().0.id, device.id);
            assert!(read.rename(&device.id, "Pixel 9"));
        });
        changed(dir.path(), |read| {
            assert_eq!(read.list()[0].name, "Pixel 9");
            assert!(read.revoke(&device.id));
        });
        changed(dir.path(), |read| {
            assert!(read.resume(&token).is_none());
        });
    }

    /// A request taken stays taken across a restart of the host: sent
    /// again, it is not taken twice.
    #[test]
    fn a_request_is_taken_once_across_restarts() {
        let dir = tempfile::tempdir().unwrap();
        let device = changed(dir.path(), |devices| {
            let secret = devices.open_secret();
            let (device, ..) = devices.pair(secret.as_str(), "Pixel").unwrap();
            assert!(devices.take(&device.id, 7));
            assert!(!devices.take(&device.id, 7));
            device
        });
        changed(dir.path(), |read| {
            assert!(!read.take(&device.id, 7), "taken before the restart");
            assert!(!read.take(&device.id, 6));
            assert!(read.take(&device.id, 8));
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
    fn a_pairing_put_back_reopens_only_its_own_secret(
        tc: hegel::TestCase,
    ) {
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
        // Each pairing not put back: its undo, and the secret it used
        // if nothing has changed the secret since.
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
                    let made = devices.pair(secret.as_str(), "Pixel");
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
}

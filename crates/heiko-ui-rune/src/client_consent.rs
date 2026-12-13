//! Authorization of a downloaded interface is local to this device.

use std::{
    collections::BTreeMap,
    fs::File,
    io::{self, Read},
    path::{Path, PathBuf},
    sync::{Arc, mpsc},
};

use heiko_ui_client::{
    PackageId,
    release::{Notice, Release},
    resolve::PublicPin,
};
use heiko_ui_state::{
    client_release_selection::Choice as DeviceChoice,
    pairing::ClientScope,
};
use serde::{Deserialize, Serialize};
use uuid::Uuid;

const MAX_DECISIONS_BYTES: usize = 1024 * 1024;

type Services = BTreeMap<String, PublicPin>;

#[derive(
    Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize,
)]
#[serde(deny_unknown_fields)]
struct Key {
    host: String,
    publisher: String,
    package: PackageId,
}

impl From<&Notice> for Key {
    fn from(notice: &Notice) -> Self {
        Self {
            host: notice.host.clone(),
            publisher: notice.publisher.clone(),
            package: notice.package.clone(),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
enum Decision {
    Once { digest: String, services: Services },
    Follow { services: Services },
    Denied { digest: String },
    Revoked,
}

#[derive(Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Record {
    key: Key,
    decision: Decision,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Approval {
    AllowedOnce,
    AllowedFollow,
    NeedsDecision,
    Denied,
    Withdrawn,
}

#[derive(Default, Clone)]
pub struct Decisions(BTreeMap<Key, Decision>);

impl Decisions {
    pub fn approval(&self, notice: &Notice) -> Approval {
        let Release::Published {
            digest, services, ..
        } = &notice.release
        else {
            return Approval::Withdrawn;
        };
        match self.0.get(&Key::from(notice)) {
            Some(Decision::Once {
                digest: approved_digest,
                services: approved,
            }) if approved_digest == digest
                && within_scope(services, approved) =>
            {
                Approval::AllowedOnce
            }
            Some(Decision::Follow { services: approved })
                if within_scope(services, approved) =>
            {
                Approval::AllowedFollow
            }
            Some(Decision::Revoked) => Approval::Denied,
            Some(Decision::Denied { digest: denied }) if digest == denied => {
                Approval::Denied
            }
            _ => Approval::NeedsDecision,
        }
    }

    pub(crate) fn record(&mut self, notice: &Notice, choice: Choice) -> bool {
        let Release::Published {
            digest, services, ..
        } = &notice.release
        else {
            return false;
        };
        let decision = match choice {
            Choice::Once => Decision::Once {
                digest: digest.clone(),
                services: services.clone(),
            },
            Choice::Follow => Decision::Follow {
                services: services.clone(),
            },
            Choice::Deny => Decision::Denied {
                digest: digest.clone(),
            },
            Choice::Revoke => Decision::Revoked,
        };
        self.0.insert(Key::from(notice), decision);
        true
    }
}

fn within_scope(wanted: &Services, approved: &Services) -> bool {
    wanted.values().all(|want| {
        approved.values().any(|allow| {
            want.provider == allow.provider
                && want.name == allow.name
                && want.version == allow.version
                && want.scope == allow.scope
                && want.row == allow.row
                && want
                    .queries
                    .iter()
                    .all(|(name, query)| allow.queries.get(name) == Some(query))
                && want.commands.iter().all(|(name, command)| {
                    allow.commands.get(name) == Some(command)
                })
        })
    })
}

pub trait Store: Send + Sync + 'static {
    fn load(&self) -> io::Result<Decisions>;
    fn persist(&self, decisions: &Decisions) -> io::Result<()>;
}

pub struct DiskStore(PathBuf);

impl DiskStore {
    pub fn at(dir: &Path) -> Self {
        Self(dir.join("client-approval.json"))
    }
}

impl Store for DiskStore {
    fn load(&self) -> io::Result<Decisions> {
        let source = match File::open(&self.0) {
            Ok(source) => source,
            Err(error) if error.kind() == io::ErrorKind::NotFound => {
                return Ok(Decisions::default());
            }
            Err(error) => return Err(error),
        };
        let mut bytes = Vec::new();
        source
            .take(MAX_DECISIONS_BYTES as u64 + 1)
            .read_to_end(&mut bytes)?;
        if bytes.len() > MAX_DECISIONS_BYTES {
            return Err(io::Error::other(
                "client approval file exceeds its size limit",
            ));
        }
        let entries: Vec<Record> =
            serde_json::from_slice(&bytes).map_err(io::Error::other)?;
        let count = entries.len();
        let decisions: BTreeMap<_, _> = entries
            .into_iter()
            .map(|entry| (entry.key, entry.decision))
            .collect();
        if decisions.len() != count {
            return Err(io::Error::other("duplicate client approval"));
        }
        Ok(Decisions(decisions))
    }

    fn persist(&self, decisions: &Decisions) -> io::Result<()> {
        let entries: Vec<_> = decisions
            .0
            .iter()
            .map(|(key, decision)| Record {
                key: key.clone(),
                decision: decision.clone(),
            })
            .collect();
        let bytes = serde_json::to_vec(&entries).map_err(io::Error::other)?;
        if bytes.len() > MAX_DECISIONS_BYTES {
            return Err(io::Error::other("too many local client approvals"));
        }
        heiko_ai::files::write_private(&self.0, &bytes)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Choice {
    Once,
    Follow,
    Deny,
    Revoke,
}

#[derive(Clone)]
pub(crate) struct Offer {
    pub id: Uuid,
    pub notice: Notice,
}

type SaveResult = (Decisions, io::Result<()>);

#[derive(Clone)]
pub(crate) struct DownloadRetry {
    pub token: Arc<()>,
    pub notice: Notice,
    pub requested: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PhoneReleaseSelection {
    pub scope: ClientScope,
    pub notice: Option<Notice>,
    pub choice: DeviceChoice,
}

#[derive(Clone, PartialEq, Eq)]
pub(crate) struct PhoneReleases {
    pub scope: ClientScope,
    pub choice: DeviceChoice,
    pub active: Option<Notice>,
    pub rollback: Option<Notice>,
    pub writing: bool,
    pub error: Option<&'static str>,
}

#[derive(Default, Clone)]
pub(crate) struct Consent {
    store: Option<Arc<dyn Store>>,
    decisions: Decisions,
    pub notice: Option<Notice>,
    pub offer: Option<Offer>,
    pub phone_releases: Option<PhoneReleases>,
    pub phone_selection: Option<(PhoneReleaseSelection, Option<Approval>)>,
    pub download_retry: Option<DownloadRetry>,
    save: Option<Arc<std::sync::Mutex<mpsc::Receiver<SaveResult>>>>,
    pending_denial: Option<Key>,
    pub error: Option<String>,
    pub waker: Option<rune::Waker>,
}

impl Consent {
    pub fn configure(&mut self, store: Arc<dyn Store>) -> io::Result<()> {
        self.decisions = store.load()?;
        self.store = Some(store);
        Ok(())
    }

    pub fn observe(&mut self, notice: Option<&Notice>) {
        if notice == self.notice.as_ref() || self.store.is_none() {
            return;
        }
        self.offer = None;
        self.notice = notice.cloned();
        if self.notice.as_ref().is_some_and(|notice| {
            self.decisions.approval(notice) == Approval::NeedsDecision
        }) {
            self.review();
        }
    }

    pub(crate) fn take_phone_selection(
        &mut self,
    ) -> Option<PhoneReleaseSelection> {
        let (_, approved) = self.phone_selection.as_ref()?;
        if approved.is_some() && self.save.is_some() {
            return None;
        }
        let (selection, approved) = self.phone_selection.take()?;
        if let Some(approved) = approved
            && !selection
                .notice
                .as_ref()
                .is_some_and(|notice| self.approval_for(notice) == approved)
        {
            return None;
        }
        Some(selection)
    }

    pub fn approval(&self) -> Option<Approval> {
        self.notice.as_ref().map(|notice| self.approval_for(notice))
    }

    pub fn approval_for(&self, notice: &Notice) -> Approval {
        if self.pending_denial.as_ref() == Some(&Key::from(notice)) {
            return Approval::Denied;
        }
        self.decisions.approval(notice)
    }

    pub(crate) fn visible_retry(&self) -> Option<&DownloadRetry> {
        self.download_retry.as_ref().filter(|retry| {
            !retry.requested
                && self.notice.as_ref() == Some(&retry.notice)
                && matches!(
                    self.approval(),
                    Some(Approval::AllowedOnce | Approval::AllowedFollow)
                )
        })
    }

    pub(crate) fn request_retry(&mut self, token: &Arc<()>) {
        if self.offer.is_none()
            && self
                .visible_retry()
                .is_some_and(|retry| Arc::ptr_eq(&retry.token, token))
            && let Some(retry) = &mut self.download_retry
        {
            retry.requested = true;
        }
    }

    pub(super) fn review(&mut self) {
        if let Some(notice) = &self.notice
            && matches!(notice.release, Release::Published { .. })
        {
            self.offer = Some(Offer {
                id: Uuid::new_v4(),
                notice: notice.clone(),
            });
            self.error = None;
        }
    }

    pub(super) fn respond(&mut self, shown: Uuid, choice: Choice) -> bool {
        let Some(offer) =
            self.offer.as_ref().filter(|current| current.id == shown)
        else {
            return false;
        };
        let Some(store) = self.store.clone().filter(|_| self.save.is_none())
        else {
            return false;
        };
        let mut decisions = self.decisions.clone();
        if !decisions.record(&offer.notice, choice) {
            return false;
        }
        let (sender, receiver) = mpsc::sync_channel(1);
        let waker = self.waker.clone();
        let worker = std::thread::Builder::new()
            .name("heiko-client-approval".into())
            .spawn(move || {
                let result = store.persist(&decisions);
                let _ = sender.send((decisions, result));
                if let Some(waker) = waker {
                    waker();
                }
            });
        match worker {
            Ok(_) => {
                self.save = Some(Arc::new(std::sync::Mutex::new(receiver)));
                if matches!(choice, Choice::Deny | Choice::Revoke) {
                    self.pending_denial = Some(Key::from(&offer.notice));
                }
                self.offer = None;
                true
            }
            Err(error) => {
                self.error = Some(error.to_string());
                false
            }
        }
    }

    pub fn poll(&mut self) -> bool {
        let Some(save) = &self.save else { return false };
        let result = save.lock().expect("approval receiver").try_recv();
        match result {
            Ok((decisions, Ok(()))) => {
                self.decisions = decisions;
                self.error = None;
            }
            Ok((_, Err(error))) => self.error = Some(error.to_string()),
            Err(mpsc::TryRecvError::Empty) => return false,
            Err(mpsc::TryRecvError::Disconnected) => {
                self.error = Some("Could not save the local approval".into());
            }
        }
        self.save = None;
        self.pending_denial = None;
        true
    }
}

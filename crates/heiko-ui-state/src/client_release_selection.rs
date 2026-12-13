//! Chooses what a device can run before a client VM begins staging.

use std::{
    collections::BTreeMap,
    fs::File,
    io::{self, Read},
    num::NonZeroU64,
    path::Path,
};

use heiko_ui_client::{
    PackageId,
    bundle::bundle_digest,
    release::{Notice, Release},
};
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Identity {
    pub host: String,
    pub publisher: String,
    pub package: PackageId,
    pub digest: String,
    pub generation: NonZeroU64,
}

impl Identity {
    pub fn from_notice(notice: &Notice) -> Option<Self> {
        let Release::Published { digest, .. } = &notice.release else {
            return None;
        };
        Some(Self {
            host: notice.host.clone(),
            publisher: notice.publisher.clone(),
            package: notice.package.clone(),
            digest: digest.clone(),
            generation: notice.generation,
        })
    }

    fn same_archive(&self, other: &Self) -> bool {
        self.host == other.host
            && self.publisher == other.publisher
            && self.package == other.package
            && self.digest == other.digest
    }
}

#[derive(Debug, Default, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "mode", rename_all = "snake_case", deny_unknown_fields)]
pub enum Choice {
    #[default]
    Bundled,
    Pinned {
        release: Identity,
    },
    Follow {
        host: String,
    },
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Trusted {
    host: String,
    generation: NonZeroU64,
    fingerprint: String,
    #[serde(default)]
    withdrawals: BTreeMap<PackageId, NonZeroU64>,
}

/// Durable device preference. Archive status and authority are probed locally.
#[derive(Debug, Default, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Preference {
    pub choice: Choice,
    trusted: Option<Trusted>,
}

impl Preference {
    const MAX_BYTES: usize = 64 * 1024;

    pub async fn load(dir: &Path) -> io::Result<Self> {
        let path = dir.join("client-choice.json");
        tokio::task::spawn_blocking(move || {
            let file = match File::open(path) {
                Ok(file) => file,
                Err(error) if error.kind() == io::ErrorKind::NotFound => {
                    return Ok(Self::default());
                }
                Err(error) => return Err(error),
            };
            let mut data = Vec::new();
            file.take(Self::MAX_BYTES as u64 + 1)
                .read_to_end(&mut data)?;
            if data.len() > Self::MAX_BYTES {
                return Err(io::Error::new(
                    io::ErrorKind::InvalidData,
                    "invalid client choice size",
                ));
            }
            serde_json::from_slice(&data).map_err(io::Error::other)
        })
        .await
        .map_err(io::Error::other)?
    }

    pub async fn store(&self, dir: &Path) -> io::Result<()> {
        let bytes = serde_json::to_vec(self).map_err(io::Error::other)?;
        if bytes.len() > Self::MAX_BYTES {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "invalid client choice size",
            ));
        }
        heiko_ai::files::write_private_async(
            &dir.join("client-choice.json"),
            &bytes,
        )
        .await
    }

    /// Commits the device choice only while the initiating peer and offer remain current.
    pub async fn store_choice(
        dir: &Path,
        choice: Choice,
        ticket: crate::client_release_activation::Ticket,
    ) -> io::Result<bool> {
        let lock = heiko_ai::files::AccountLock::acquire(
            &dir.join("client-choice.lock"),
        )
        .await?;
        let mut preference = Self::load(dir).await?;
        let previous =
            serde_json::to_vec(&preference).map_err(io::Error::other)?;
        preference.choice = choice;
        let next = serde_json::to_vec(&preference).map_err(io::Error::other)?;
        let path = dir.join("client-choice.json");
        tokio::task::spawn_blocking(move || {
            let _lock = lock;
            if !ticket.is_current() {
                return Ok(false);
            }
            heiko_ai::files::write_private(&path, &next)?;
            if ticket.is_current() {
                return Ok(true);
            }
            heiko_ai::files::write_private(&path, &previous)?;
            Ok(false)
        })
        .await
        .map_err(io::Error::other)?
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Consent {
    Approved,
    Needed,
    Denied,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Install {
    Missing,
    Staged,
    Ready,
    Broken,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Component {
    Unspecified,
    Ready,
    Broken,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Inspection {
    pub consent: Consent,
    pub installed: Install,
    pub enabled: bool,
    pub supported_api: bool,
    pub required_service_available: bool,
    pub optional_services_missing: Vec<String>,
    pub component: Component,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Failure {
    DifferentHost,
    Withdrawn,
    Disabled,
    Denied,
    IncompatibleApi,
    RequiredService,
    BrokenComponent,
    InvalidArchive,
    Offline,
    NotAdvertised,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Effect {
    Stay {
        release: Option<Identity>,
        optional_services_missing: Vec<String>,
    },
    Fetch {
        release: Identity,
    },
    RequestConsent {
        release: Identity,
    },
    Stage {
        release: Identity,
        component: Component,
        optional_services_missing: Vec<String>,
    },
    ShowError {
        failure: Failure,
        keep: Option<Identity>,
    },
    Recover {
        failure: Failure,
    },
}

pub struct Selection {
    preference: Preference,
    latest: Option<Notice>,
}

impl Selection {
    pub fn new(preference: Preference) -> Self {
        Self {
            preference,
            latest: None,
        }
    }

    pub fn preference(&self) -> &Preference {
        &self.preference
    }

    pub fn choose(&mut self, choice: Choice) {
        self.preference.choice = choice;
    }

    /// Checks a previously committed release against the current policy.
    /// Follow may keep an eligible older root while its successor is staged.
    pub fn may_restore(
        &self,
        host: &str,
        notice: &Notice,
        inspection: &Inspection,
    ) -> bool {
        let Some(identity) = Identity::from_notice(notice) else {
            return false;
        };
        let chosen = match &self.preference.choice {
            Choice::Bundled => false,
            Choice::Pinned { release } => identity == *release,
            Choice::Follow { host: followed } => host == followed,
        };
        chosen
            && notice.validate(host).is_ok()
            && self.review(&identity, Some(host), inspection).is_ok()
            && inspection.consent == Consent::Approved
            && inspection.installed == Install::Ready
    }

    /// Records the ordered advertisement, including a withdrawal. The
    /// fingerprint lets a restart distinguish the same advertisement from
    /// different content claiming the same generation.
    pub fn observe(
        &mut self,
        host: &str,
        notice: Notice,
    ) -> Result<bool, String> {
        notice.validate(host)?;
        let encoded =
            serde_json::to_vec(&notice).map_err(|error| error.to_string())?;
        let fingerprint = bundle_digest(&encoded);
        if let Some(old) = self
            .preference
            .trusted
            .as_ref()
            .filter(|old| old.host == host)
        {
            if notice.generation < old.generation {
                return Ok(false);
            }
            if notice.generation == old.generation
                && fingerprint != old.fingerprint
            {
                return Err(
                    "conflicting advertisement at the trusted generation"
                        .into(),
                );
            }
        }
        if self.latest.as_ref() == Some(&notice) {
            return Ok(false);
        }
        let mut withdrawals = self
            .preference
            .trusted
            .as_ref()
            .filter(|old| old.host == host)
            .map(|old| old.withdrawals.clone())
            .unwrap_or_default();
        if notice.release == Release::Withdrawn {
            withdrawals.insert(notice.package.clone(), notice.generation);
        }
        self.preference.trusted = Some(Trusted {
            host: host.to_owned(),
            generation: notice.generation,
            fingerprint,
            withdrawals,
        });
        self.latest = Some(notice);
        Ok(true)
    }

    pub fn decide(
        &self,
        paired_host: Option<&str>,
        connected: bool,
        active: Option<&Identity>,
        inspect: impl Fn(&Identity) -> Inspection,
    ) -> Effect {
        if self.preference.choice == Choice::Bundled {
            return Effect::Stay {
                release: None,
                optional_services_missing: Vec::new(),
            };
        }
        let notice = self
            .latest
            .as_ref()
            .filter(|notice| Some(notice.host.as_str()) == paired_host);
        let active_result = active.map(|id| {
            self.review(id, paired_host, &inspect(id))
                .and_then(|state| {
                    if state.consent != Consent::Approved {
                        Err(Failure::Denied)
                    } else if state.installed != Install::Ready {
                        Err(Failure::InvalidArchive)
                    } else {
                        Ok(id)
                    }
                })
        });
        if let Some(Err(failure)) = active_result {
            return Effect::Recover { failure };
        }
        let keep = active_result.and_then(Result::ok).cloned();
        let failure = |failure| Effect::ShowError {
            failure,
            keep: keep.clone(),
        };
        let published = notice.and_then(Identity::from_notice);
        let target = match &self.preference.choice {
            Choice::Bundled => {
                unreachable!("bundled selection has no external release")
            }
            Choice::Pinned { release } => release.clone(),
            Choice::Follow { host } => {
                if Some(host.as_str()) != paired_host {
                    return failure(Failure::DifferentHost);
                }
                let Some(published) = published.as_ref() else {
                    return failure(if notice.is_some() {
                        Failure::Withdrawn
                    } else {
                        Failure::NotAdvertised
                    });
                };
                published.clone()
            }
        };
        let checked = match self.review(&target, paired_host, &inspect(&target))
        {
            Ok(state) => state,
            Err(reason) => return failure(reason),
        };
        if checked.consent == Consent::Needed {
            return Effect::RequestConsent { release: target };
        }
        let missing = checked.optional_services_missing;
        match checked.installed {
            Install::Missing => {
                if let Some(advertised) =
                    published.filter(|id| id.same_archive(&target))
                {
                    if connected {
                        Effect::Fetch {
                            release: advertised,
                        }
                    } else {
                        failure(Failure::Offline)
                    }
                } else {
                    failure(Failure::NotAdvertised)
                }
            }
            Install::Ready
                if keep.as_ref().is_some_and(|id| id.same_archive(&target)) =>
            {
                Effect::Stay {
                    release: Some(target),
                    optional_services_missing: missing,
                }
            }
            Install::Staged | Install::Ready => Effect::Stage {
                release: target,
                component: checked.component,
                optional_services_missing: missing,
            },
            Install::Broken => failure(Failure::InvalidArchive),
        }
    }

    fn review(
        &self,
        release: &Identity,
        host: Option<&str>,
        checked: &Inspection,
    ) -> Result<Inspection, Failure> {
        if Some(release.host.as_str()) != host {
            return Err(Failure::DifferentHost);
        }
        if self
            .preference
            .trusted
            .as_ref()
            .filter(|trusted| trusted.host == release.host)
            .and_then(|trusted| trusted.withdrawals.get(&release.package))
            .is_some_and(|retired| *retired >= release.generation)
        {
            return Err(Failure::Withdrawn);
        }
        if !checked.enabled {
            return Err(Failure::Disabled);
        }
        if checked.consent == Consent::Denied {
            return Err(Failure::Denied);
        }
        if !checked.supported_api {
            return Err(Failure::IncompatibleApi);
        }
        if !checked.required_service_available {
            return Err(Failure::RequiredService);
        }
        if checked.component == Component::Broken {
            return Err(Failure::BrokenComponent);
        }
        Ok(checked.clone())
    }
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeMap;

    use heiko_ui_client::{ApiVersion, release::FORMAT};

    use super::*;

    const HOST: &str = "host";

    fn release(generation: u64, content: u8) -> Notice {
        Notice {
            format: FORMAT,
            host: HOST.into(),
            generation: generation.try_into().unwrap(),
            package: PackageId::new("layout"),
            publisher: "publisher".into(),
            release: Release::Published {
                digest: format!("{content:064x}"),
                bytes: 100,
                api: ApiVersion::V1,
                services: BTreeMap::default(),
                grants: Vec::new(),
            },
        }
    }

    fn ready() -> Inspection {
        Inspection {
            consent: Consent::Approved,
            installed: Install::Ready,
            enabled: true,
            supported_api: true,
            required_service_available: true,
            optional_services_missing: Vec::new(),
            component: Component::Ready,
        }
    }

    fn follow() -> Selection {
        Selection::new(Preference {
            choice: Choice::Follow { host: HOST.into() },
            trusted: None,
        })
    }

    #[tokio::test]
    async fn client_release_selection_pins_follows_and_applies_a_new_generation_rollback()
     {
        let one = release(1, 10);
        let two = release(2, 20);
        let rollback = release(3, 10);
        let original = Identity::from_notice(&one).unwrap();
        let newer = Identity::from_notice(&two).unwrap();
        let back = Identity::from_notice(&rollback).unwrap();
        let mut selection = follow();
        selection.observe(HOST, one.clone()).unwrap();
        selection.observe(HOST, two.clone()).unwrap();

        selection.choose(Choice::Pinned {
            release: original.clone(),
        });
        assert_eq!(
            selection.decide(Some(HOST), false, Some(&original), |_| ready()),
            Effect::Stay {
                release: Some(original.clone()),
                optional_services_missing: Vec::new(),
            }
        );
        selection.choose(Choice::Follow { host: HOST.into() });
        let inspect = |id: &Identity| Inspection {
            installed: if id.digest == newer.digest {
                Install::Missing
            } else {
                Install::Ready
            },
            ..ready()
        };
        assert_eq!(
            selection.decide(Some(HOST), false, Some(&original), inspect),
            Effect::ShowError {
                failure: Failure::Offline,
                keep: Some(original.clone()),
            }
        );
        assert_eq!(
            selection.decide(Some(HOST), true, Some(&original), inspect),
            Effect::Fetch {
                release: newer.clone(),
            }
        );
        selection.observe(HOST, rollback.clone()).unwrap();
        assert_eq!(
            selection.decide(Some(HOST), false, Some(&newer), |_| ready()),
            Effect::Stage {
                release: back.clone(),
                component: Component::Ready,
                optional_services_missing: Vec::new(),
            }
        );
        assert_eq!(
            selection.decide(Some(HOST), false, Some(&original), |_| ready()),
            Effect::Stay {
                release: Some(back.clone()),
                optional_services_missing: Vec::new(),
            }
        );

        let dir = tempfile::tempdir().unwrap();
        selection.preference().store(dir.path()).await.unwrap();
        let mut rebooted =
            Selection::new(Preference::load(dir.path()).await.unwrap());
        assert!(!rebooted.observe(HOST, two).unwrap());
        assert!(rebooted.observe(HOST, release(3, 31)).is_err());
        assert!(rebooted.observe(HOST, rollback).unwrap());
        assert_eq!(
            rebooted.decide(Some(HOST), false, Some(&newer), |_| ready()),
            Effect::Stage {
                release: back,
                component: Component::Ready,
                optional_services_missing: Vec::new(),
            }
        );
        rebooted.choose(Choice::Bundled);
        assert_eq!(
            rebooted.decide(Some(HOST), false, Some(&newer), |_| ready()),
            Effect::Stay {
                release: None,
                optional_services_missing: Vec::new(),
            }
        );
    }

    #[test]
    fn client_release_selection_fallback_respects_consent_component_and_services()
     {
        let original = release(1, 10);
        let active = Identity::from_notice(&original).unwrap();
        let replacement = release(2, 20);
        let candidate = Identity::from_notice(&replacement).unwrap();
        let mut selection = follow();
        selection.observe(HOST, original).unwrap();
        selection.observe(HOST, replacement.clone()).unwrap();

        let rows = [
            (
                Inspection {
                    consent: Consent::Needed,
                    ..ready()
                },
                Effect::RequestConsent {
                    release: candidate.clone(),
                },
            ),
            (
                Inspection {
                    consent: Consent::Denied,
                    ..ready()
                },
                Effect::ShowError {
                    failure: Failure::Denied,
                    keep: Some(active.clone()),
                },
            ),
            (
                Inspection {
                    enabled: false,
                    ..ready()
                },
                Effect::ShowError {
                    failure: Failure::Disabled,
                    keep: Some(active.clone()),
                },
            ),
            (
                Inspection {
                    supported_api: false,
                    ..ready()
                },
                Effect::ShowError {
                    failure: Failure::IncompatibleApi,
                    keep: Some(active.clone()),
                },
            ),
            (
                Inspection {
                    required_service_available: false,
                    ..ready()
                },
                Effect::ShowError {
                    failure: Failure::RequiredService,
                    keep: Some(active.clone()),
                },
            ),
            (
                Inspection {
                    installed: Install::Broken,
                    ..ready()
                },
                Effect::ShowError {
                    failure: Failure::InvalidArchive,
                    keep: Some(active.clone()),
                },
            ),
            (
                Inspection {
                    component: Component::Broken,
                    ..ready()
                },
                Effect::ShowError {
                    failure: Failure::BrokenComponent,
                    keep: Some(active.clone()),
                },
            ),
            (
                Inspection {
                    component: Component::Unspecified,
                    optional_services_missing: vec!["optional".into()],
                    ..ready()
                },
                Effect::Stage {
                    release: candidate.clone(),
                    component: Component::Unspecified,
                    optional_services_missing: vec!["optional".into()],
                },
            ),
        ];
        for (candidate, expected) in rows {
            assert_eq!(
                selection.decide(Some(HOST), true, Some(&active), |id| {
                    if id == &active {
                        ready()
                    } else {
                        candidate.clone()
                    }
                }),
                expected
            );
        }
        assert_eq!(
            selection.decide(Some(HOST), true, Some(&active), |id| {
                if id == &active {
                    Inspection {
                        enabled: false,
                        ..ready()
                    }
                } else {
                    ready()
                }
            }),
            Effect::Recover {
                failure: Failure::Disabled
            }
        );

        let mut withdrawn = replacement;
        withdrawn.generation = 3u64.try_into().unwrap();
        withdrawn.release = Release::Withdrawn;
        selection.observe(HOST, withdrawn).unwrap();
        assert_eq!(
            selection.decide(Some(HOST), false, Some(&active), |_| ready()),
            Effect::Recover {
                failure: Failure::Withdrawn
            }
        );
        assert_eq!(
            selection
                .decide(Some("new-host"), true, Some(&active), |_| ready()),
            Effect::Recover {
                failure: Failure::DifferentHost
            }
        );
        let broken = release(4, 40);
        selection.observe(HOST, broken.clone()).unwrap();
        let saved = serde_json::to_vec(selection.preference()).unwrap();
        let mut rebooted =
            Selection::new(serde_json::from_slice(&saved).unwrap());
        rebooted.observe(HOST, broken).unwrap();
        for selection in [&selection, &rebooted] {
            assert_eq!(
                selection.decide(Some(HOST), false, Some(&active), |id| {
                    if id == &active {
                        ready()
                    } else {
                        Inspection {
                            installed: Install::Broken,
                            ..ready()
                        }
                    }
                }),
                Effect::Recover {
                    failure: Failure::Withdrawn
                },
            );
        }
    }

    #[hegel::test(test_cases = 80)]
    fn client_release_selection_matches_ordered_notice_table(
        tc: hegel::TestCase,
    ) {
        use hegel::generators as gs;

        let events = tc.draw(
            gs::vecs(gs::integers::<u8>().max_value(7))
                .min_size(16)
                .max_size(48),
        );
        let mut selection = follow();
        let mut latest = None;
        let mut ready_bytes = false;
        let mut allowed = false;
        let mut connected = false;
        for event in events {
            match event {
                0 | 1 | 2 => {
                    let generation = u64::from(event) + 1;
                    let mut notice = release(generation, event + 10);
                    if event == 2 {
                        notice.release = Release::Withdrawn;
                    }
                    let newer = latest.is_none_or(|old| event > old);
                    assert_eq!(selection.observe(HOST, notice).unwrap(), newer);
                    if newer {
                        latest = Some(event);
                    }
                }
                3 => {
                    let mut forged = release(30, 50);
                    forged.host = "other".into();
                    assert!(selection.observe(HOST, forged).is_err());
                }
                4 => ready_bytes = !ready_bytes,
                5 => allowed = !allowed,
                6 => connected = !connected,
                _ => {
                    let saved =
                        serde_json::to_vec(selection.preference()).unwrap();
                    let mut reboot =
                        Selection::new(serde_json::from_slice(&saved).unwrap());
                    if let Some(previous) = latest {
                        let mut notice =
                            release(u64::from(previous) + 1, previous + 10);
                        if previous == 2 {
                            notice.release = Release::Withdrawn;
                        }
                        reboot.observe(HOST, notice).unwrap();
                    }
                    selection = reboot;
                }
            }
            let next =
                selection.decide(Some(HOST), connected, None, |_| Inspection {
                    consent: if allowed {
                        Consent::Approved
                    } else {
                        Consent::Needed
                    },
                    installed: if ready_bytes {
                        Install::Ready
                    } else {
                        Install::Missing
                    },
                    ..ready()
                });
            let actual = match next {
                Effect::ShowError {
                    failure: Failure::NotAdvertised,
                    keep: None,
                } => "no notice",
                Effect::ShowError {
                    failure: Failure::Withdrawn,
                    keep: None,
                } => "withdrawn",
                Effect::ShowError {
                    failure: Failure::Offline,
                    keep: None,
                } => "offline",
                Effect::RequestConsent { release } => {
                    assert_eq!(
                        release.generation.get(),
                        u64::from(latest.unwrap()) + 1
                    );
                    "consent"
                }
                Effect::Fetch { release } => {
                    assert_eq!(
                        release.generation.get(),
                        u64::from(latest.unwrap()) + 1
                    );
                    "fetch"
                }
                Effect::Stage { release, .. } => {
                    assert_eq!(
                        release.generation.get(),
                        u64::from(latest.unwrap()) + 1
                    );
                    "stage"
                }
                other => panic!("unexpected decision {other:?}"),
            };
            let expected = match (latest, allowed, ready_bytes, connected) {
                (None, _, _, _) => "no notice",
                (Some(2), _, _, _) => "withdrawn",
                (_, false, _, _) => "consent",
                (_, true, true, _) => "stage",
                (_, true, false, true) => "fetch",
                (_, true, false, false) => "offline",
            };
            assert_eq!(actual, expected);
        }
    }
}

//! Immutable client releases from the host's active, approved selection.

mod download;

use std::{
    collections::{BTreeMap, BTreeSet},
    fs::File,
    io::{self, Read},
    num::NonZeroU64,
    path::{Path, PathBuf},
};

use anyhow::{Context, ensure};
use heiko_ai::files::{AccountLock, write_private};
use heiko_ui_client::{
    ApiVersion,
    PackageId,
    bundle::{MAX_BUNDLE_BYTES, Pin, Verified, bundle_digest},
    release::{FORMAT, Notice, Release, required_grants},
    resolve::{PublishedService, Resolutions, resolve},
};
use heiko_ui_plugin::client_services::{
    self,
    Error as ClientError,
    ReleaseBuild,
};
use serde::{Deserialize, Serialize};

use super::{
    Registry,
    State,
    client_authority::{Caller, Policy},
};
use crate::{
    client_bundle::{self, Bundle},
    runtime::Loaded,
};

const MAX_HEAD_BYTES: usize = 8192;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ClientPublication {
    pub host: String,
    pub generation: NonZeroU64,
    pub package: PackageId,
    pub publisher: String,
    pub digest: String,
    pub bytes: u64,
    pub api: ApiVersion,
}

#[derive(Deserialize)]
#[serde(untagged)]
enum Head {
    Published(ClientPublication),
    Withdrawn(Notice),
}

impl Head {
    fn generation(&self) -> NonZeroU64 {
        match self {
            Self::Published(publication) => publication.generation,
            Self::Withdrawn(notice) => notice.generation,
        }
    }
}

struct Selection {
    loaded: Loaded,
    pins: Resolutions,
}

impl Registry {
    /// Publishes the authenticated caller's active client. A rollback first
    /// restores an approved version to active and then publishes it again.
    pub async fn publish_client(
        &self,
        caller: Caller,
    ) -> anyhow::Result<ClientPublication> {
        let selected = self.publication_selection(&caller)?;
        let dir = self.publication_dir();
        let lock = AccountLock::acquire(&dir.join("publish.lock")).await?;
        let registry = self.clone();
        let publication = tokio::task::spawn_blocking(move || {
            let _lock = lock;
            let bundle = client_bundle::pack(
                &selected.loaded.files,
                &selected.pins,
                &[],
                &[],
            )
            .map_err(anyhow::Error::msg)?;
            let archive = Verified::verify(&bundle.bytes, &bundle.digest)
                .map_err(anyhow::Error::msg)?;
            keep_archive(&dir, &bundle)?;
            // Wait for any approval or disable already writing its preferences.
            let _mutation = registry.0.allowing.blocking_lock();
            registry.commit_publication(
                &caller,
                &selected,
                &archive,
                bundle.bytes.len(),
                write_private,
            )
        })
        .await??;
        (self.0.refresh)();
        Ok(publication)
    }

    pub(super) fn release_builds(&self) -> Vec<ReleaseBuild> {
        let policy = self.0.client_service_policy.read().expect("not poisoned");
        let state = self.0.state.read().expect("not poisoned");
        let providers = super::client_installed::inventory(
            &state,
            &policy.selected_providers,
        );
        let packages: BTreeSet<_> = state
            .presentations
            .keys()
            .map(String::as_str)
            .chain(state.active.iter().filter_map(|active| {
                active
                    .loaded
                    .files
                    .manifest
                    .client
                    .as_ref()
                    .map(|_| active.loaded.declaration.name.as_str())
            }))
            .collect();
        packages
            .into_iter()
            .filter_map(|package| {
                native_release_archive(
                    &PackageId::new(package),
                    &state,
                    &policy,
                    &providers,
                )
                .ok()
                .map(|archive| ReleaseBuild::from_archive(&archive))
            })
            .collect()
    }

    /// Publishes from the local installed-presentation inventory. The desktop
    /// supplies the reviewed identity and the host supplies the local principal.
    pub(super) async fn publish_installed_release(
        &self,
        host: String,
        reviewed: ReleaseBuild,
    ) -> Result<Notice, ClientError> {
        let dir = self.publication_dir();
        let lock = AccountLock::acquire(&dir.join("publish.lock"))
            .await
            .map_err(|_| ClientError::Storage)?;
        let registry = self.clone();
        let notice = tokio::task::spawn_blocking(move || {
            let _lock = lock;
            let _mutation = registry.0.allowing.blocking_lock();
            let policy = registry
                .0
                .client_service_policy
                .read()
                .expect("not poisoned");
            let state = registry.0.state.read().expect("not poisoned");
            let providers = super::client_installed::inventory(
                &state,
                &policy.selected_providers,
            );
            let archive = native_release_archive(
                &reviewed.package,
                &state,
                &policy,
                &providers,
            )?;
            if ReleaseBuild::from_archive(&archive) != reviewed {
                return Err(ClientError::ChangedPayload);
            }
            keep_verified(&dir, &archive).map_err(|_| ClientError::Storage)?;
            let caller = Caller {
                host,
                principal: client_services::INSTALLED_PRINCIPAL.to_owned(),
                package: reviewed.package,
            };
            write_publication(
                &dir,
                &caller,
                &archive,
                archive.as_bytes().len(),
                write_private,
            )
            .map(|(_, notice)| notice)
            .map_err(|_| ClientError::Storage)
        })
        .await
        .map_err(|_| ClientError::Storage)??;
        (self.0.refresh)();
        Ok(notice)
    }

    /// The last fully committed publication for this host, including after a
    /// restart. A missing or corrupted archive cannot produce a release notice.
    pub async fn client_publication(
        &self,
        host: &str,
    ) -> anyhow::Result<Option<ClientPublication>> {
        let dir = self.publication_dir();
        let host = host.to_owned();
        tokio::task::spawn_blocking(move || {
            let Some(Head::Published(publication)) = read_head(&dir, &host)?
            else {
                return Ok(None);
            };
            verify_archive(&dir, &publication)?;
            Ok(Some(publication))
        })
        .await?
    }

    pub async fn client_release_notice(
        &self,
        host: &str,
    ) -> anyhow::Result<Option<Notice>> {
        let dir = self.publication_dir();
        let host = host.to_owned();
        tokio::task::spawn_blocking(move || match read_head(&dir, &host)? {
            None => Ok(None),
            Some(Head::Published(publication)) => {
                let archive = verify_archive(&dir, &publication)?;
                Ok(Some(notice(&publication, &archive)?))
            }
            Some(Head::Withdrawn(notice)) => Ok(Some(notice)),
        })
        .await?
    }

    pub async fn withdraw_client(
        &self,
        caller: Caller,
    ) -> anyhow::Result<Notice> {
        let dir = self.publication_dir();
        let lock = AccountLock::acquire(&dir.join("publish.lock")).await?;
        let registry = self.clone();
        let notice = tokio::task::spawn_blocking(move || {
            let _lock = lock;
            let policy = registry
                .0
                .client_service_policy
                .read()
                .expect("not poisoned");
            authorize(&caller, &policy)?;
            let current = read_head(&dir, &caller.host)?
                .context("no release to withdraw")?;
            let publication = match &current {
                Head::Published(publication)
                    if publication.package == caller.package =>
                {
                    publication
                }
                Head::Withdrawn(notice) if notice.package == caller.package => {
                    return Ok(notice.clone());
                }
                _ => anyhow::bail!(
                    "client publisher cannot withdraw another package"
                ),
            };
            let notice = Notice {
                format: FORMAT,
                host: caller.host.clone(),
                generation: next_generation(Some(&current))?,
                package: publication.package.clone(),
                publisher: caller.principal.clone(),
                release: Release::Withdrawn,
            };
            notice.validate(&caller.host).map_err(anyhow::Error::msg)?;
            write_private(
                &head_path(&dir, &caller.host),
                &serde_json::to_vec(&notice)?,
            )?;
            Ok::<_, anyhow::Error>(notice)
        })
        .await??;
        (self.0.refresh)();
        Ok(notice)
    }

    fn publication_dir(&self) -> PathBuf {
        self.0.allowed_path.with_file_name("client-releases")
    }

    fn publication_selection(
        &self,
        caller: &Caller,
    ) -> anyhow::Result<Selection> {
        let policy = self.0.client_service_policy.read().expect("not poisoned");
        let state = self.0.state.read().expect("not poisoned");
        select(caller, &policy, &state)
    }

    fn commit_publication(
        &self,
        caller: &Caller,
        selected: &Selection,
        archive: &Verified,
        bytes: usize,
        persist: impl FnOnce(&Path, &[u8]) -> io::Result<()>,
    ) -> anyhow::Result<ClientPublication> {
        // Read the live selection again after staging the archive. Hold these
        // read locks through the durable rename, so a disable, approval or
        // service-selection change cannot land between the check and commit.
        let policy = self.0.client_service_policy.read().expect("not poisoned");
        let state = self.0.state.read().expect("not poisoned");
        let latest = select(caller, &policy, &state)
            .context("publication selection changed")?;
        ensure!(
            latest.loaded.digest == selected.loaded.digest
                && latest.pins == selected.pins,
            "publication selection changed"
        );
        write_publication(
            &self.publication_dir(),
            caller,
            archive,
            bytes,
            persist,
        )
        .map(|(publication, _)| publication)
    }
}

fn native_release_archive(
    package: &PackageId,
    state: &State,
    policy: &Policy,
    providers: &[PublishedService],
) -> Result<Verified, ClientError> {
    if state.disabled.contains(package.as_str()) {
        return Err(ClientError::Denied);
    }
    let (archive, pins) = if let Some(installed) =
        state.presentations.get(package.as_str())
    {
        if !installed.pins.values().all(|pin| {
            super::client_installed::matches_provider(pin, providers)
        }) {
            return Err(ClientError::Denied);
        }
        (installed.archive.clone(), installed.pins.clone())
    } else {
        let loaded = &state
            .active
            .iter()
            .find(|active| active.loaded.declaration.name == package.as_str())
            .ok_or(ClientError::Denied)?
            .loaded;
        let client = loaded
            .files
            .manifest
            .client
            .as_ref()
            .ok_or(ClientError::Denied)?;
        let (_, exports) = client_bundle::public_exports(&loaded.files)
            .map_err(|_| ClientError::Invalid)?;
        let resolutions = resolve(
            package,
            &exports,
            providers,
            &policy.selected_providers,
            client.imports.clone(),
            &Resolutions::new(),
        )
        .map_err(|_| ClientError::Denied)?;
        let bundle = client_bundle::pack(&loaded.files, &resolutions, &[], &[])
            .map_err(|_| ClientError::Invalid)?;
        let archive = Verified::verify(&bundle.bytes, &bundle.digest)
            .map_err(|_| ClientError::Invalid)?;
        let pins = resolutions
            .into_iter()
            .filter_map(|(alias, pin)| match pin {
                heiko_ui_client::resolve::Resolution::Available(pin) => {
                    Some((alias, pin.public))
                }
                heiko_ui_client::resolve::Resolution::OptionalUnavailable(
                    _,
                ) => None,
            })
            .collect();
        (archive, pins)
    };
    let approval = heiko_ui_client_luau::bundle::Approval {
        package,
        digest: archive.digest(),
        pins: &pins,
    };
    let collection = heiko_ui_client_luau::bundle::load_contributions(
        &archive,
        &approval,
        &heiko_ui_client_luau::Cancellation::default(),
    )
    .map_err(|_| ClientError::Invalid)?;
    heiko_ui_client_luau::root::Root::from_collection(collection, None)
        .map_err(|_| ClientError::Invalid)?;
    Ok(archive)
}

fn write_publication(
    dir: &Path,
    caller: &Caller,
    archive: &Verified,
    bytes: usize,
    persist: impl FnOnce(&Path, &[u8]) -> io::Result<()>,
) -> anyhow::Result<(ClientPublication, Notice)> {
    let generation = next_generation(read_head(dir, &caller.host)?.as_ref())?;
    let publication = ClientPublication {
        host: caller.host.clone(),
        publisher: caller.principal.clone(),
        generation,
        package: archive.metadata().package.clone(),
        digest: archive.digest().to_owned(),
        bytes: bytes as u64,
        api: archive.metadata().api,
    };
    let offer = notice(&publication, archive)?;
    let data = serde_json::to_vec(&publication)?;
    ensure!(
        data.len() <= MAX_HEAD_BYTES,
        "publication metadata is too large"
    );
    persist(&head_path(dir, &caller.host), &data)
        .context("could not commit client publication")?;
    Ok((publication, offer))
}

fn authorize(caller: &Caller, policy: &Policy) -> anyhow::Result<()> {
    ensure!(
        !caller.host.is_empty()
            && caller.host == policy.host
            && !caller.principal.is_empty()
            && caller.principal != client_services::INSTALLED_PRINCIPAL
            && policy
                .approved_clients
                .contains(&(caller.principal.clone(), caller.package.clone())),
        "client publisher is not authorized"
    );
    Ok(())
}

fn select(
    caller: &Caller,
    policy: &Policy,
    state: &State,
) -> anyhow::Result<Selection> {
    authorize(caller, policy)?;
    let package = caller.package.as_str();
    ensure!(
        !state.disabled.contains(package),
        "client package is disabled"
    );
    let loaded = &state
        .active
        .iter()
        .find(|active| active.loaded.declaration.name == package)
        .context("no approved active client package")?
        .loaded;
    let client = loaded
        .files
        .manifest
        .client
        .as_ref()
        .context("active package has no client declaration")?;
    let exports: Vec<_> = loaded
        .services
        .iter()
        .map(|(local, contract)| PublishedService {
            name: format!("{package}.{local}"),
            provider: caller.package.clone(),
            schema: contract.schema.clone(),
        })
        .collect();
    let inventory: Vec<_> = policy
        .selected_providers
        .iter()
        .filter_map(|(name, provider)| {
            let (_, local) = name.split_once('.')?;
            let active = state.active.iter().find(|active| {
                active.loaded.declaration.name == provider.as_str()
                    && !state.disabled.contains(provider.as_str())
            })?;
            let schema = active.loaded.services.get(local)?.schema.clone();
            Some(PublishedService {
                name: name.clone(),
                provider: provider.clone(),
                schema,
            })
        })
        .collect();
    let pins = resolve(
        &caller.package,
        &exports,
        &inventory,
        &policy.selected_providers,
        client.imports.clone(),
        &BTreeMap::new(),
    )
    .map_err(|error| anyhow::anyhow!("{error}"))?;
    Ok(Selection {
        loaded: loaded.clone(),
        pins,
    })
}

fn archive_path(dir: &Path, digest: &str) -> PathBuf {
    dir.join("archives").join(format!("{digest}.bundle"))
}

fn head_path(dir: &Path, host: &str) -> PathBuf {
    dir.join("heads")
        .join(format!("{}.json", bundle_digest(host.as_bytes())))
}

fn keep_archive(dir: &Path, bundle: &Bundle) -> anyhow::Result<()> {
    keep_bytes(dir, &bundle.digest, &bundle.bytes)
}

fn keep_verified(dir: &Path, archive: &Verified) -> anyhow::Result<()> {
    keep_bytes(dir, archive.digest(), archive.as_bytes())
}

fn keep_bytes(dir: &Path, digest: &str, bytes: &[u8]) -> anyhow::Result<()> {
    let path = archive_path(dir, digest);
    match bounded_read(&path, MAX_BUNDLE_BYTES) {
        Ok(data) => {
            ensure!(data == bytes, "immutable client archive changed")
        }
        Err(error) if error.kind() == io::ErrorKind::NotFound => {
            write_private(&path, bytes)
                .context("could not stage client archive")?;
        }
        Err(error) => {
            return Err(error).context("could not read client archive");
        }
    }
    Ok(())
}

fn next_generation(head: Option<&Head>) -> anyhow::Result<NonZeroU64> {
    match head {
        Some(old) => old
            .generation()
            .checked_add(1)
            .context("publication generation exhausted"),
        None => Ok(NonZeroU64::MIN),
    }
}

fn notice(
    publication: &ClientPublication,
    archive: &Verified,
) -> anyhow::Result<Notice> {
    let services: BTreeMap<_, _> = archive
        .pins()
        .iter()
        .filter_map(|(alias, pin)| match pin {
            Pin::Available(pin) => Some((alias.clone(), pin.as_ref().clone())),
            Pin::OptionalUnavailable(_) => None,
        })
        .collect();
    let notice = Notice {
        format: FORMAT,
        host: publication.host.clone(),
        generation: publication.generation,
        package: publication.package.clone(),
        publisher: publication.publisher.clone(),
        release: Release::Published {
            digest: publication.digest.clone(),
            bytes: publication.bytes,
            api: publication.api,
            grants: required_grants(&services),
            services,
        },
    };
    notice
        .validate(&publication.host)
        .map_err(anyhow::Error::msg)?;
    Ok(notice)
}

fn verify_archive(
    dir: &Path,
    publication: &ClientPublication,
) -> anyhow::Result<Verified> {
    let data = bounded_read(
        &archive_path(dir, &publication.digest),
        MAX_BUNDLE_BYTES,
    )?;
    ensure!(
        data.len() as u64 == publication.bytes,
        "published client byte count changed"
    );
    let archive = Verified::verify(&data, &publication.digest)
        .map_err(anyhow::Error::msg)?;
    ensure!(
        archive.metadata().package == publication.package
            && archive.metadata().api == publication.api,
        "published client identity changed"
    );
    Ok(archive)
}

fn read_head(dir: &Path, host: &str) -> anyhow::Result<Option<Head>> {
    let data = match bounded_read(&head_path(dir, host), MAX_HEAD_BYTES) {
        Ok(data) => data,
        Err(error) if error.kind() == io::ErrorKind::NotFound => {
            return Ok(None);
        }
        Err(error) => {
            return Err(error).context("could not read publication head");
        }
    };
    let head: Head =
        serde_json::from_slice(&data).context("invalid publication head")?;
    let Head::Published(publication) = &head else {
        if let Head::Withdrawn(notice) = &head {
            ensure!(notice.release == Release::Withdrawn, "invalid withdrawal");
            notice.validate(host).map_err(anyhow::Error::msg)?;
        }
        return Ok(Some(head));
    };
    ensure!(
        publication.host == host,
        "publication head belongs to a different host"
    );
    ensure!(
        publication.digest.len() == 64
            && publication.digest.bytes().all(|b| b.is_ascii_hexdigit()),
        "invalid publication digest"
    );
    ensure!(
        publication.bytes > 0 && publication.bytes <= MAX_BUNDLE_BYTES as u64,
        "invalid publication size"
    );
    Ok(Some(head))
}

fn bounded_read(path: &Path, limit: usize) -> io::Result<Vec<u8>> {
    let mut data = Vec::new();
    File::open(path)?
        .take(limit as u64 + 1)
        .read_to_end(&mut data)?;
    if data.len() > limit {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "file exceeds publication limit",
        ));
    }
    Ok(data)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        agent::Active,
        runtime::{Files, PLUGIN, load},
    };

    async fn prepare(registry: &Registry, label: &str) {
        let sources = vec![
            ("heiko.toml".into(), b"name = \"layout\"\nversion = \"0.1.0\"\ndescription = \"Fixture\"\n[client]\napi = 1\n".to_vec()),
            ("src/plugin.luau".into(), b"return require(\"heiko\").plugin {}".to_vec()),
            ("src/client.luau".into(), format!(
                r#"local h = require("heiko")
return h.ui.root {{ id = "window", render = function() return h.ui.text("{label}") end }}"#
            ).into_bytes()),
        ];
        let files = Files::from_paths(&sources, PLUGIN).unwrap();
        let loaded = load("layout", files).await.unwrap();
        registry.0.state.write().unwrap().active = vec![Active {
            loaded,
            settings: serde_json::Value::Null,
        }];
    }

    #[tokio::test]
    async fn client_publish_selection_cannot_commit_partial_or_concurrently_disabled_archives()
     {
        let root = tempfile::tempdir().unwrap();
        let registry = Registry::at(
            root.path().join("plugins"),
            root.path().join("allowed.json"),
            || {},
        );
        let caller = Caller {
            host: "host".into(),
            principal: "owner".into(),
            package: PackageId::new("layout"),
        };
        prepare(&registry, "first").await;
        assert!(registry.publish_client(caller.clone()).await.is_err());
        registry.set_client_service_policy(Policy {
            host: caller.host.clone(),
            approved_clients: [(
                caller.principal.clone(),
                caller.package.clone(),
            )]
            .into(),
            ..Policy::default()
        });
        let dir = registry.publication_dir();
        let archives = dir.join("archives");
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(&archives, b"injected archive failure").unwrap();
        assert!(registry.publish_client(caller.clone()).await.is_err());
        assert_eq!(
            registry.client_publication(&caller.host).await.unwrap(),
            None
        );
        std::fs::remove_file(&archives).unwrap();
        let first = registry.publish_client(caller.clone()).await.unwrap();
        assert_eq!(first.generation.get(), 1);
        let mut stale_length = first.clone();
        stale_length.bytes -= 1;
        assert!(
            verify_archive(&dir, &stale_length)
                .unwrap_err()
                .to_string()
                .contains("byte count changed")
        );

        prepare(&registry, "second").await;
        let held = registry.publication_selection(&caller).unwrap();
        let bundle =
            client_bundle::pack(&held.loaded.files, &held.pins, &[], &[])
                .unwrap();
        let checked = Verified::verify(&bundle.bytes, &bundle.digest).unwrap();
        keep_archive(&dir, &bundle).unwrap();
        let error = registry
            .commit_publication(
                &caller,
                &held,
                &checked,
                bundle.bytes.len(),
                |_, _| Err(io::Error::other("injected head write failure")),
            )
            .unwrap_err();
        assert!(format!("{error:#}").contains("injected head write failure"));
        assert_eq!(
            registry.client_publication(&caller.host).await.unwrap(),
            Some(first.clone())
        );
        registry.set_enabled("layout", false).await.unwrap();
        assert!(
            registry
                .commit_publication(
                    &caller,
                    &held,
                    &checked,
                    bundle.bytes.len(),
                    write_private
                )
                .is_err()
        );
        assert!(registry.publish_client(caller.clone()).await.is_err());
        assert_eq!(
            registry.client_publication(&caller.host).await.unwrap(),
            Some(first)
        );
    }
}

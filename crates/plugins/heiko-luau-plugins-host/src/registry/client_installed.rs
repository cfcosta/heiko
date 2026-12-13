//! Verifies installed presentation code independently of a host actor.

use std::{
    collections::BTreeMap,
    path::{Path, PathBuf},
    sync::Arc,
};

use heiko_ui_client::{
    PackageId,
    bundle::Verified,
    resolve::{PublicPin, PublishedService, Resolution, Resolutions, resolve},
};
use heiko_ui_client_luau::{
    Cancellation,
    bundle::{Approval, load_contributions},
};

use super::{Allowed, Registry, State};
use crate::{
    client_bundle,
    client_fixture::PIN_FILE,
    client_pins::SchemaPins,
    runtime::Files,
};

#[derive(Clone)]
pub(super) struct Presentation {
    pub digest: String,
    bytes: Arc<Vec<u8>>,
    pub archive: Verified,
    pub byte_len: u64,
    pub pins: BTreeMap<String, PublicPin>,
}

pub(super) fn inventory(
    state: &State,
    selected: &BTreeMap<String, PackageId>,
) -> Vec<PublishedService> {
    let mut services = BTreeMap::new();
    for active in &state.active {
        let name = &active.loaded.declaration.name;
        if state.disabled.contains(name) {
            continue;
        }
        for (local, found) in &active.loaded.services {
            let public = format!("{name}.{local}");
            let provider = PackageId::new(name);
            if selected
                .get(&public)
                .is_none_or(|chosen| chosen == &provider)
            {
                services.insert(
                    public.clone(),
                    PublishedService {
                        name: public,
                        provider,
                        schema: found.schema.clone(),
                    },
                );
            }
        }
    }
    for (name, provider) in selected {
        let Some((_, local)) = name.split_once('.') else {
            continue;
        };
        let Some(active) = state.active.iter().find(|active| {
            active.loaded.declaration.name == provider.as_str()
                && !state.disabled.contains(provider.as_str())
        }) else {
            continue;
        };
        if let Some(found) = active.loaded.services.get(local) {
            services.insert(
                name.clone(),
                PublishedService {
                    name: name.clone(),
                    provider: provider.clone(),
                    schema: found.schema.clone(),
                },
            );
        }
    }
    services.into_values().collect()
}

pub(super) fn prepare(
    files: Files,
    paths: &[(String, Vec<u8>)],
    available: &[PublishedService],
    selected: &BTreeMap<String, PackageId>,
) -> Result<Presentation, String> {
    let client = files
        .manifest
        .client
        .as_ref()
        .ok_or("no client declaration")?;
    let (package, exports) = client_bundle::public_exports(&files)?;
    let pins = resolve(
        &package,
        &exports,
        available,
        selected,
        client.imports.clone(),
        &Resolutions::new(),
    )
    .map_err(|error| error.to_string())?;
    if let Some((_, bytes)) = paths.iter().find(|(path, _)| path == PIN_FILE) {
        let claimed: SchemaPins = serde_json::from_slice(bytes)
            .map_err(|error| format!("{PIN_FILE}: {error}"))?;
        claimed.check(&client.imports)?;
        let declared = pins
            .iter()
            .filter(|(alias, _)| client.imports.contains_key(*alias))
            .map(|(alias, pin)| (alias.clone(), pin.clone()))
            .collect();
        claimed.compare_live(&declared)?;
    }
    let assets = paths
        .iter()
        .find(|(path, _)| path == "client-assets.txt")
        .map(|(_, bytes)| {
            std::str::from_utf8(bytes).map(|list| {
                list.lines()
                    .map(str::trim)
                    .filter(|line| !line.is_empty())
                    .map(str::to_owned)
                    .collect::<Vec<_>>()
            })
        })
        .transpose()
        .map_err(|error| format!("client-assets.txt: {error}"))?
        .unwrap_or_default();
    let resources = paths
        .iter()
        .filter(|(name, _)| assets.contains(name))
        .cloned()
        .collect::<Vec<_>>();
    let bundle = client_bundle::pack(&files, &pins, &assets, &resources)?;
    let archive = Verified::verify(&bundle.bytes, &bundle.digest)?;
    let public = pins
        .into_iter()
        .filter_map(|(alias, pin)| match pin {
            Resolution::Available(pin) => Some((alias, pin.public)),
            Resolution::OptionalUnavailable(_) => None,
        })
        .collect();
    let approval = Approval {
        package: &package,
        digest: &bundle.digest,
        pins: &public,
    };
    load_contributions(&archive, &approval, &Cancellation::default())
        .map_err(|error| error.safe_summary())?;
    Ok(Presentation {
        digest: files.digest(),
        archive,
        byte_len: bundle.bytes.len() as u64,
        bytes: Arc::new(bundle.bytes),
        pins: public,
    })
}

fn archive_path(data: &Path, digest: &str) -> Option<PathBuf> {
    (digest.len() == 64
        && digest
            .bytes()
            .all(|byte| byte.is_ascii_digit() || matches!(byte, b'a'..=b'f')))
    .then(|| {
        data.join("approved-client-archives")
            .join(format!("{digest}.bundle"))
    })
}

impl Presentation {
    pub async fn keep(&self, data: &Path) -> std::io::Result<()> {
        let path =
            archive_path(data, self.archive.digest()).expect("verified digest");
        heiko_ai::files::write_private_async(&path, &self.bytes).await
    }

    pub async fn restore(
        data: &Path,
        package: &str,
        allowed: &Allowed,
    ) -> Option<Self> {
        use heiko_ui_client::bundle::{MAX_BUNDLE_BYTES, Pin};
        use tokio::io::AsyncReadExt;

        let expected = allowed.client_archive.as_deref()?;
        let path = archive_path(data, expected)?;
        let file = tokio::fs::File::open(path).await.ok()?;
        let mut bytes = Vec::new();
        file.take(MAX_BUNDLE_BYTES as u64 + 1)
            .read_to_end(&mut bytes)
            .await
            .ok()?;
        let archive = Verified::verify(&bytes, expected).ok()?;
        if archive.metadata().package.as_str() != package {
            return None;
        }
        let pins = archive
            .pins()
            .iter()
            .filter_map(|(alias, pin)| match pin {
                Pin::Available(pin) => {
                    Some((alias.clone(), pin.as_ref().clone()))
                }
                Pin::OptionalUnavailable(_) => None,
            })
            .collect();
        let candidate = Self {
            digest: allowed.digest.clone(),
            byte_len: bytes.len() as u64,
            bytes: Arc::new(bytes),
            archive,
            pins,
        };
        if !new_reach(&candidate, Some(allowed), false).is_empty() {
            return None;
        }
        Some(candidate)
    }
}

pub(super) fn new_reach(
    package: &Presentation,
    allowed: Option<&Allowed>,
    overrides_built_in: bool,
) -> Vec<String> {
    let prior = allowed.and_then(|entry| entry.presentation.as_ref());
    let mut reach = Vec::new();
    if overrides_built_in && prior.is_none() {
        reach.push(format!(
            "overriding the built-in `{}`",
            package.archive.metadata().package.as_str()
        ));
    }
    for pin in package.pins.values() {
        let previous = prior.and_then(|prior| {
            prior.values().find(|approved| {
                pin.provider == approved.provider
                    && pin.name == approved.name
                    && pin.version == approved.version
                    && pin.scope == approved.scope
                    && pin.row == approved.row
            })
        });
        for (name, query) in &pin.queries {
            if previous.and_then(|approved| approved.queries.get(name))
                != Some(query)
            {
                reach.push(format!(
                    "read {}.{name} through {}",
                    pin.name,
                    pin.provider.as_str()
                ));
            }
        }
        for (name, command) in &pin.commands {
            if previous.and_then(|approved| approved.commands.get(name))
                != Some(command)
            {
                reach.push(format!(
                    "run {}.{name} through {}",
                    pin.name,
                    pin.provider.as_str()
                ));
            }
        }
    }
    reach.sort();
    reach.dedup();
    reach
}

pub(super) fn matches_provider(
    pin: &PublicPin,
    providers: &[PublishedService],
) -> bool {
    providers.iter().any(|provider| {
        provider.provider == pin.provider
            && provider.name == pin.name
            && pin.version == provider.schema.version
            && pin.scope == provider.schema.scope
            && pin.row == provider.schema.row
            && pin.queries.iter().all(|(name, query)| {
                provider.schema.queries.get(name) == Some(query)
            })
            && pin.commands.iter().all(|(name, command)| {
                provider.schema.commands.get(name) == Some(command)
            })
    })
}

impl Registry {
    /// Only the local desktop asks for executable installed presentations.
    pub fn installed_presentations(
        &self,
    ) -> Vec<heiko_ui_plugin::client_services::InstalledPresentation> {
        let policy = self.0.client_service_policy.read().expect("not poisoned");
        let state = self.0.state.read().expect("not poisoned");
        let providers = inventory(&state, &policy.selected_providers);
        state
            .presentations
            .iter()
            .filter(|(name, presentation)| {
                !state.disabled.contains(*name)
                    && presentation
                        .pins
                        .values()
                        .all(|pin| matches_provider(pin, &providers))
            })
            .map(|(_, presentation)| {
                heiko_ui_plugin::client_services::InstalledPresentation {
                    archive: presentation.archive.clone(),
                    byte_len: presentation.byte_len,
                    pins: presentation.pins.clone(),
                }
            })
            .collect()
    }
}

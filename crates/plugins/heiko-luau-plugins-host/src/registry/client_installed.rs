//! Verifies installed presentation code independently of a host actor.

use std::{
    collections::BTreeMap,
    path::{Path, PathBuf},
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
    pub archive: Verified,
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
    fn as_bytes(&self) -> &[u8] {
        self.archive.as_bytes()
    }

    pub async fn keep(&self, data: &Path) -> std::io::Result<()> {
        let path =
            archive_path(data, self.archive.digest()).expect("verified digest");
        heiko_ai::files::write_private_async(&path, self.as_bytes()).await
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
    pub(super) fn bundled_issue_edit_pin(&self) -> Option<&PublicPin> {
        self.0
            .bundled_issue_edit
            .get_or_init(|| {
                const PROVIDER: &str = "heiko-issues";
                const SERVICE: &str = "heiko-issues.issue_edit";
                let built_in = self
                    .0
                    .built_in
                    .iter()
                    .find(|plugin| plugin.declaration.name == PROVIDER)?;
                let schema = &built_in.services.get("issue_edit")?.schema;
                let provider = PackageId::new(PROVIDER);
                let pins = resolve(
                    &PackageId::new(
                        heiko_ui_client::agent_form::BUNDLED_PACKAGE,
                    ),
                    &[],
                    &[PublishedService {
                        provider,
                        name: SERVICE.into(),
                        schema: schema.clone(),
                    }],
                    &BTreeMap::new(),
                    [(
                        "issue_edit".into(),
                        heiko_ui_client::imports::ServiceImport {
                            service: SERVICE.into(),
                            version: std::num::NonZeroU32::MIN,
                            queries: ["read".into()].into(),
                            commands: ["edit".into()].into(),
                            optional: false,
                        },
                    )],
                    &Resolutions::new(),
                )
                .ok()?;
                let Resolution::Available(pin) = pins.get("issue_edit")? else {
                    return None;
                };
                Some(pin.public.clone())
            })
            .as_ref()
    }

    pub(super) fn admits_bundled_issue_editor(
        &self,
        caller: &super::client_authority::Caller,
        pin: &PublicPin,
    ) -> bool {
        caller.principal
            == heiko_ui_plugin::client_services::INSTALLED_PRINCIPAL
            && caller.package.as_str()
                == heiko_ui_client::agent_form::BUNDLED_PACKAGE
            && self.bundled_issue_edit_pin() == Some(pin)
    }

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
                    byte_len: presentation.as_bytes().len() as u64,
                    pins: presentation.pins.clone(),
                }
            })
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use hegel::{TestCase, generators as gs};
    use heiko_luau_plugins::{Entry, Standing};
    use heiko_testing::block_on_io;

    use super::*;
    use crate::{
        registry::{Active, merge_built_in},
        runtime::{PLUGIN, load},
    };

    async fn provider(name: &str, limit: u32) -> Active {
        let files = Files::from_paths(
            &[
                (
                    "heiko.toml".to_owned(),
                    format!(
                        "name = {name:?}\nversion = \"1.0.0\"\ndescription = \"fixture\"\ncontract = \"src/contract.luau\"\n[client]\napi = 1"
                    )
                    .into_bytes(),
                ),
                (
                    "src/contract.luau".to_owned(),
                    format!(
                        "return {{ tasks = {{ version = 1, scope = 'project', row = {{ title = 'string' }}, queries = {{ list = {{ returns = 'rows', limit = {limit} }} }} }} }}"
                    )
                    .into_bytes(),
                ),
                (
                    "src/plugin.luau".to_owned(),
                    b"local h = require('heiko'); return h.plugin { uses = { store = true }, services = { tasks = { records = { prefix = 'task/' }, queries = { list = h.records.list } } } }".to_vec(),
                ),
                (
                    "src/client.luau".to_owned(),
                    b"local ui = require('heiko').ui; return ui.root { id = 'window', render = function(_, _, body) return body end }".to_vec(),
                ),
            ],
            PLUGIN,
        )
        .unwrap();
        let loaded = load(name, files).await.unwrap();
        let settings = loaded.declaration.default_settings();
        Active { loaded, settings }
    }

    fn entry(provider: &Active, overrides: bool, standing: Standing) -> Entry {
        let declaration = provider.loaded.declaration.clone();
        Entry {
            name: declaration.name.clone(),
            description: declaration.description.clone(),
            version: provider.loaded.files.manifest.version.clone(),
            approval_digest: matches!(&standing, Standing::Waiting { .. })
                .then(|| "reviewed-build".to_owned()),
            standing,
            declaration: Some(declaration),
            tests: Vec::new(),
            keeps_earlier: false,
            built_in: true,
            overrides_built_in: overrides,
            app: None,
        }
    }

    fn project(
        state: &State,
        selected: &BTreeMap<String, PackageId>,
    ) -> BTreeMap<String, (String, u32)> {
        inventory(state, selected)
            .into_iter()
            .map(|service| {
                (
                    service.name,
                    (
                        service.provider.as_str().to_owned(),
                        service.schema.queries["list"].limit.into(),
                    ),
                )
            })
            .collect()
    }

    #[hegel::test(test_cases = 24)]
    fn client_desktop_install_models_eligible_providers_across_reload_order(
        tc: TestCase,
    ) {
        let reversed = tc.draw(gs::booleans());
        let schedule =
            tc.draw(gs::vecs(gs::integers::<u8>().max_value(8)).max_size(24));
        block_on_io(async move {
            let builtin = provider("primary", 10).await;
            let alternate = provider("alternate", 20).await;
            let replacement = provider("primary", 30).await;
            let mut shipped = vec![
                (entry(&builtin, false, Standing::Active), builtin),
                (entry(&alternate, false, Standing::Active), alternate),
            ];
            if reversed {
                shipped.reverse();
            }

            let mut disabled = false;
            let mut confirmed = true;
            let mut preferred = false;
            let mut installed = 0; // shipped, pending actor, approved actor, staged layout
            let required = "primary.tasks".to_owned();
            for step in
                [8, 1, 2, 3, 4, 4, 5, 6, 7, 0].into_iter().chain(schedule)
            {
                match step {
                    0..=3 => installed = step,
                    4 => disabled = !disabled,
                    5 => confirmed = false,
                    6 => confirmed = true,
                    7 => preferred = !preferred,
                    8 => {}
                    _ => unreachable!(),
                }
                let selected = if preferred {
                    BTreeMap::from([(
                        required.clone(),
                        PackageId::new("alternate"),
                    )])
                } else {
                    BTreeMap::new()
                };
                let mut expected = BTreeMap::new();
                if confirmed {
                    expected.insert(
                        "alternate.tasks".to_owned(),
                        ("alternate".to_owned(), 20),
                    );
                    if preferred {
                        expected.insert(
                            required.clone(),
                            ("alternate".to_owned(), 20),
                        );
                    } else if !disabled && matches!(installed, 0 | 2) {
                        expected.insert(
                            required.clone(),
                            (
                                "primary".to_owned(),
                                if installed == 0 { 10 } else { 30 },
                            ),
                        );
                    }
                }
                let mut staged = State {
                    disabled: disabled
                        .then(|| "primary".into())
                        .into_iter()
                        .collect(),
                    disabled_confirmed: confirmed,
                    preferences_error: (!confirmed)
                        .then(|| "preferences unavailable".to_owned()),
                    built_in: shipped.clone(),
                    ..State::default()
                };
                if installed != 0 {
                    staged
                        .trunk
                        .insert("primary".to_owned(), "trunk".to_owned());
                }
                if installed == 1 {
                    staged.overview.plugins.push(entry(
                        &replacement,
                        true,
                        Standing::Waiting {
                            grown: vec!["approval".into()],
                        },
                    ));
                }
                if installed == 2 {
                    staged.active.push(replacement.clone());
                    staged.overview.plugins.push(entry(
                        &replacement,
                        true,
                        Standing::Active,
                    ));
                }

                merge_built_in(&mut staged);
                assert_eq!(
                    project(&staged, &selected),
                    expected,
                    "during preparation, step {step}"
                );
                if installed == 3 {
                    staged.overview.plugins.push(entry(
                        &replacement,
                        true,
                        Standing::Waiting {
                            grown: vec!["presentation".into()],
                        },
                    ));
                }
                merge_built_in(&mut staged);
                assert_eq!(
                    project(&staged, &selected),
                    expected,
                    "after publication, step {step}"
                );
            }
        });
    }
    fn presentation_with_payload(size: usize) -> Presentation {
        let paths = [
            (
                "heiko.toml".to_owned(),
                b"name = \"layout-buffer\"\nversion = \"1.0.0\"\ndescription = \"fixture\"\n[client]\napi = 1".to_vec(),
            ),
            (
                "src/client.luau".to_owned(),
                format!(
                    "local ui = require('heiko').ui; return ui.root {{ id = 'window', render = function() return ui.text({:?}) end }}",
                    "ab".repeat(size),
                ).into_bytes(),
            ),
        ];
        let files = Files::from_paths(&paths, PLUGIN).unwrap();
        prepare(files, &paths, &[], &BTreeMap::new()).unwrap()
    }

    fn has_one_buffer(presentation: &Presentation) {
        let copy = presentation.archive.clone();
        let expected = presentation.archive.as_bytes();
        assert!(!expected.is_empty());
        assert!(
            std::ptr::eq(presentation.as_bytes(), expected),
            "persistence uses a second archive allocation"
        );
        assert!(
            std::ptr::eq(presentation.as_bytes(), copy.as_bytes()),
            "the live clone must share the same archive allocation"
        );
    }

    #[hegel::test(test_cases = 24)]
    fn client_desktop_install_owns_one_buffer_and_restores_only_verified_bytes(
        tc: TestCase,
    ) {
        let size = tc.draw(gs::integers::<usize>().max_value(2048));
        let position = tc.draw(gs::integers::<usize>().max_value(65535));
        let truncate = tc.draw(gs::booleans());
        block_on_io(async move {
            let root = tempfile::tempdir().unwrap();
            let fresh = presentation_with_payload(size);
            has_one_buffer(&fresh);
            let approved = Allowed {
                digest: fresh.digest.clone(),
                declaration: heiko_luau_plugins::Declaration::default(),
                presentation: Some(fresh.pins.clone()),
                client_archive: Some(fresh.archive.digest().to_owned()),
            };
            assert_ne!(&fresh.digest, fresh.archive.digest());
            let path =
                archive_path(root.path(), fresh.archive.digest()).unwrap();
            fresh.keep(root.path()).await.unwrap();
            let bytes = fresh.as_bytes();
            assert_eq!(tokio::fs::read(&path).await.unwrap(), bytes);
            let restored =
                Presentation::restore(root.path(), "layout-buffer", &approved)
                    .await
                    .unwrap();
            has_one_buffer(&restored);
            assert_eq!(restored.digest, fresh.digest);
            assert_eq!(restored.archive.digest(), fresh.archive.digest());
            assert_eq!(restored.as_bytes(), bytes);
            assert_eq!(restored.pins, fresh.pins);

            let mut mutated = bytes.to_vec();
            let index = position % bytes.len();
            if truncate {
                mutated.truncate(index);
            } else {
                mutated[index] ^= 0b1000_0000;
            }
            tokio::fs::write(&path, &mutated).await.unwrap();
            let verifier = Verified::verify(&mutated, fresh.archive.digest());
            let actual =
                Presentation::restore(root.path(), "layout-buffer", &approved)
                    .await;
            assert_eq!(actual.is_some(), verifier.is_ok());
            assert!(actual.is_none());

            let held = restored.archive.clone();
            assert!(std::ptr::eq(held.as_bytes(), restored.as_bytes()));
            assert_eq!(held.as_bytes(), bytes);
        });
    }

    #[tokio::test]
    async fn client_desktop_install_checks_approved_digest_and_archive_size_on_restore()
     {
        let data = tempfile::tempdir().unwrap();
        let fresh = presentation_with_payload(16);
        let wrong = "0".repeat(64);
        let approved = Allowed {
            digest: fresh.digest,
            declaration: heiko_luau_plugins::Declaration::default(),
            presentation: Some(BTreeMap::new()),
            client_archive: Some(wrong.clone()),
        };
        let path = archive_path(data.path(), &wrong).unwrap();
        tokio::fs::create_dir_all(path.parent().unwrap())
            .await
            .unwrap();
        tokio::fs::write(&path, fresh.archive.as_bytes())
            .await
            .unwrap();
        assert!(
            Presentation::restore(data.path(), "layout-buffer", &approved)
                .await
                .is_none()
        );
        let oversized = heiko_ui_client::bundle::MAX_BUNDLE_BYTES as u64 + 1;
        tokio::fs::OpenOptions::new()
            .write(true)
            .open(path)
            .await
            .unwrap()
            .set_len(oversized)
            .await
            .unwrap();
        assert!(
            Presentation::restore(data.path(), "layout-buffer", &approved)
                .await
                .is_none()
        );
    }
}

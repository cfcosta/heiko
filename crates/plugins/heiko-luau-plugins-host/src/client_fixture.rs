//! Disposable project records for client screen tests.

use std::{
    collections::{BTreeMap, BTreeSet},
    path::Path,
    sync::Arc,
};

use heiko_ui_client::{
    PackageId,
    RecordId,
    Revision,
    contract::QueryResult,
    read::{Page, QueryKey, RawPage, RawRecord, ReadState, Record},
    resolve::{
        PublicPin,
        Resolution,
        Resolutions,
        effective_imports,
        exported_services,
        resolve,
    },
};
use heiko_ui_client_luau::{Program, list_page::ListPage};
use heiko_ui_plugin::ProjectCtx;
use serde::Deserialize;
use serde_json::Value;

use crate::{
    client_import_graph,
    client_pins::{Pin, SchemaPins},
    registry::{
        Registry,
        client_authority::{Call, Caller, Grant, Operation, Policy},
        client_records::{self, PageAuthority},
    },
    runtime::{Files, Loaded},
    store::{Kv, Stores},
};

mod execution;

pub use execution::Committed;
pub use heiko_ui_plugin::client_services::PreviewedRelease;

pub const PIN_FILE: &str = "heiko.client.lock.json";

pub struct Package {
    previewed_release: PreviewedRelease,
    loaded: Option<Loaded>,
    program: Program,
    module: String,
    pins: BTreeMap<String, PublicPin>,
}

impl Package {
    pub fn read(loaded: &Loaded, folder: &Path) -> Result<Self, String> {
        let provider = loaded
            .files
            .client
            .as_ref()
            .filter(|client| client.has_host)
            .map(|_| loaded);
        Self::compile(&loaded.files, provider, folder)
    }

    /// Compiles the presentation and its public schemas without loading a
    /// provider entry. All fixture reads and commands will be scripted.
    pub fn preview(files: &Files, folder: &Path) -> Result<Self, String> {
        Self::compile(files, None, folder)
    }

    fn compile(
        files: &Files,
        loaded: Option<&Loaded>,
        folder: &Path,
    ) -> Result<Self, String> {
        let client = files
            .manifest
            .client
            .as_ref()
            .ok_or("no client declaration")?;
        let entry = module_name(&client.entry)?;
        let package = PackageId::new(files.manifest.name.clone());
        let pins = Self::declared_pins(files, folder)?;
        let sources = client_import_graph::resolve(files)?.client.sources;
        let mut modules = BTreeMap::new();
        for (path, bytes) in files.to_paths() {
            if sources.contains(&path) {
                modules.insert(
                    module_name(&path)?,
                    String::from_utf8(bytes)
                        .map_err(|error| error.to_string())?,
                );
            }
        }
        Ok(Self {
            previewed_release:
                heiko_ui_plugin::client_services::PreviewedRelease {
                    package: package.clone(),
                    version: files.manifest.version.clone(),
                    source_digest: files.digest(),
                },
            loaded: loaded.cloned(),
            program: Program::v1(package, modules),
            module: entry,
            pins,
        })
    }

    /// Resolves the approvals independently of the executable source graph.
    pub fn declared_pins(
        files: &Files,
        folder: &Path,
    ) -> Result<BTreeMap<String, PublicPin>, String> {
        let client = files
            .manifest
            .client
            .as_ref()
            .ok_or("no client declaration")?;
        let package = PackageId::new(files.manifest.name.clone());
        let lock = folder.join(PIN_FILE);
        let contract =
            files.public_contract().map_err(|error| error.to_string())?;
        let exports = contract.as_ref().map_or_else(Vec::new, |contract| {
            exported_services(&package, &contract.schema)
        });
        let locked = lock
            .try_exists()
            .map_err(|error| error.to_string())?
            .then(|| SchemaPins::load(&lock, &client.imports))
            .transpose()?;
        let mut imports =
            effective_imports(&package, &exports, client.imports.clone())
                .map_err(|error| error.to_string())?;
        let mut pins = BTreeMap::new();
        if let Some(locked) = &locked {
            imports.retain(|_, request| {
                exports.iter().any(|entry| entry.name == request.service)
            });
            pins.extend(locked.imports().iter().filter_map(|(alias, pin)| {
                match pin {
                    Pin::Available(pin) => {
                        Some((alias.clone(), pin.as_ref().clone()))
                    }
                    Pin::OptionalUnavailable(_) => None,
                }
            }));
        }
        let resolved = resolve(
            &package,
            &exports,
            &[],
            &BTreeMap::new(),
            imports,
            &Resolutions::new(),
        )
        .map_err(|error| {
            format!("{error}. Create {PIN_FILE} with heiko-plugin pin-client . --provider <provider-folder>")
        })?;
        for (alias, resolution) in resolved {
            let pin = match resolution {
                Resolution::Available(pin) => Some(pin.public),
                Resolution::OptionalUnavailable(_) => None,
            };
            if locked.is_some()
                && client.imports.contains_key(&alias)
                && pins.get(&alias) != pin.as_ref()
            {
                return Err(format!(
                    "{alias}: local service schema changed since {PIN_FILE} was generated"
                ));
            }
            if let Some(pin) = pin {
                pins.insert(alias, pin);
            }
        }
        Ok(pins)
    }

    pub fn previewed_release(&self) -> &PreviewedRelease {
        &self.previewed_release
    }

    pub fn pins(&self) -> &BTreeMap<String, PublicPin> {
        &self.pins
    }

    pub fn contributions(
        &self,
    ) -> Result<heiko_ui_client_luau::contributions::Collection, String> {
        heiko_ui_client_luau::contributions::Collection::load(
            self.program.clone(),
            self.module.clone(),
            self.pins.clone(),
            &heiko_ui_client_luau::Cancellation::default(),
        )
        .map_err(|error| error.safe_summary())
    }

    /// Checks the real selected client entry independently of host test fixtures.
    pub fn validate_descriptors(&self) -> Result<(), String> {
        let collection = self.contributions()?;
        if collection.contributions().is_empty() {
            return Err(format!(
                "src/{}.luau declares no public contributions",
                self.module
            ));
        }
        Ok(())
    }

    pub fn source(&self) -> Result<ListPage, String> {
        ListPage::load_public(
            self.program.clone(),
            self.module.clone(),
            self.pins.clone(),
        )
        .map_err(|error| error.safe_summary())
    }

    pub fn origin(&self) -> Caller {
        Caller {
            host: "test-host".to_owned(),
            principal: "test-author".to_owned(),
            package: self.program.package.clone(),
        }
    }

    /// Validates the entire fixture before constructing an isolated store.
    pub async fn seed(&self, spec: Spec) -> Result<Fixture, String> {
        if spec.project.is_empty()
            || spec.project.len() > 128
            || spec.project.chars().any(char::is_control)
        {
            return Err("fixture.project: expected a project ID".to_owned());
        }
        for alias in spec
            .records
            .keys()
            .chain(spec.reads.keys())
            .chain(spec.commands.keys())
        {
            if !self.pins.contains_key(alias) {
                return Err(format!(
                    "fixture.services.{alias}: undeclared or unavailable service"
                ));
            }
        }
        for (alias, records) in &spec.records {
            let pin = &self.pins[alias];
            let mut ids = BTreeSet::new();
            for (index, record) in records.iter().enumerate() {
                let at = format!("fixture.records.{alias}[{}]", index + 1);
                if !crate::registry::client_records::valid_record_id(&record.id)
                    || !ids.insert(record.id.clone())
                {
                    return Err(format!(
                        "{at}.id: invalid or duplicate record ID"
                    ));
                }
                Record::validate(record.clone(), &pin.row, &at)
                    .map_err(|error| format!("{error:?}"))?;
            }
        }
        for (alias, commands) in &spec.commands {
            for (command, patch) in commands {
                execution::validate_patch(
                    &self.pins[alias],
                    alias,
                    command,
                    patch,
                )?;
            }
        }
        let directory =
            tempfile::tempdir().map_err(|error| error.to_string())?;
        let stores = Arc::new(Stores::at(directory.path().join("stores")));
        let providers = self.loaded.iter().cloned().collect();
        let registry = Registry::at(
            directory.path().join("packages"),
            directory.path().join("allowed.json"),
            || {},
        )
        .with_stores(stores.clone())
        .with_built_in(providers);
        registry.load_built_in().await;
        registry.lists_projects(&[ProjectCtx {
            id: spec.project.as_str().into(),
            name: spec.project.clone(),
            repos: Vec::new(),
        }]);
        let caller = self.origin();
        registry.set_client_service_policy(Policy {
            host: caller.host.clone(),
            projects: [(
                caller.principal.clone(),
                [spec.project.clone()].into(),
            )]
            .into(),
            approved_clients: [(
                caller.principal.clone(),
                caller.package.clone(),
            )]
            .into(),
            selected_providers: self
                .pins
                .values()
                .map(|pin| (pin.name.clone(), pin.provider.clone()))
                .collect(),
            grants: self
                .pins
                .values()
                .flat_map(|pin| {
                    pin.queries
                        .keys()
                        .cloned()
                        .map(Operation::Query)
                        .chain(
                            pin.commands
                                .keys()
                                .cloned()
                                .map(Operation::Command),
                        )
                        .map(|operation| Grant {
                            principal: caller.principal.clone(),
                            caller: caller.package.clone(),
                            project: spec.project.clone(),
                            provider: pin.provider.clone(),
                            service: pin.name.clone(),
                            operation,
                        })
                        .collect::<Vec<_>>()
                })
                .collect(),
        });
        let mut scopes = BTreeMap::new();
        for (alias, pin) in &self.pins {
            let provider = self
                .loaded
                .as_ref()
                .filter(|_| pin.provider == caller.package);
            let prefix = if let Some(provider) = provider {
                let name = pin
                    .name
                    .split_once('.')
                    .ok_or("invalid provider service")?
                    .1;
                provider
                    .services
                    .get(name)
                    .ok_or("provider did not register the fixture service")?
                    .prefix
                    .clone()
            } else {
                format!("fixture/{alias}/")
            };
            let store = stores.of(pin.provider.as_str(), &spec.project).await?;
            if let Some(records) = spec.records.get(alias) {
                let mut session = store.session().await;
                for record in records {
                    session.try_put(
                        &format!("{prefix}{}", record.id.as_str()),
                        serde_json::to_value(record).expect("fixture record"),
                    )?;
                }
                session.commit().await?;
            }
            scopes.insert(
                alias.clone(),
                Service {
                    pin: pin.clone(),
                    store,
                    prefix,
                    native: provider.is_some(),
                    read: spec.reads.get(alias).copied().unwrap_or_default(),
                    commands: spec
                        .commands
                        .get(alias)
                        .cloned()
                        .unwrap_or_default(),
                },
            );
        }
        Ok(Fixture {
            _directory: directory,
            registry,
            caller,
            project: spec.project,
            scopes,
            reverse: spec.reverse,
        })
    }

    pub fn set_connection(&self, spec: &mut Spec, state: Scripted) {
        spec.reads
            .extend(self.pins.keys().map(|alias| (alias.clone(), state)));
    }
}

fn module_name(path: &str) -> Result<String, String> {
    Ok(path
        .strip_prefix("src/")
        .and_then(|path| path.strip_suffix(".luau"))
        .ok_or_else(|| format!("{path}: invalid client module"))?
        .to_owned())
}

#[derive(Clone, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Spec {
    pub project: String,
    #[serde(default)]
    pub records: BTreeMap<String, Vec<RawRecord>>,
    #[serde(default)]
    pub reads: BTreeMap<String, Scripted>,
    #[serde(default)]
    pub reverse: bool,
    #[serde(default)]
    pub commands: BTreeMap<String, BTreeMap<String, BTreeMap<String, Value>>>,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Scripted {
    #[default]
    Ready,
    Loading,
    Stale,
    Unavailable,
    Denied,
    Error,
}

pub struct Fixture {
    _directory: tempfile::TempDir,
    registry: Registry,
    caller: Caller,
    project: String,
    scopes: BTreeMap<String, Service>,
    reverse: bool,
}

struct Service {
    pin: PublicPin,
    store: Arc<Kv>,
    prefix: String,
    native: bool,
    read: Scripted,
    commands: BTreeMap<String, BTreeMap<String, Value>>,
}

impl Fixture {
    pub fn origin(&self) -> Caller {
        self.caller.clone()
    }

    pub fn project(&self) -> &str {
        &self.project
    }

    pub fn command(
        &self,
        alias: &str,
        command: &str,
    ) -> Result<&PublicPin, String> {
        let pin = &self
            .scopes
            .get(alias)
            .ok_or_else(|| format!("fixture.services.{alias}: unavailable"))?
            .pin;
        if !pin.commands.contains_key(command) {
            return Err(format!(
                "fixture.services.{alias}: operation is not imported"
            ));
        }
        Ok(pin)
    }

    pub async fn record(
        &self,
        alias: &str,
        id: &RecordId,
    ) -> Result<Option<Value>, String> {
        if !crate::registry::client_records::valid_record_id(id) {
            return Err("fixture record: invalid ID".to_owned());
        }
        let service = self
            .scopes
            .get(alias)
            .ok_or_else(|| format!("fixture.services.{alias}: unavailable"))?;
        service
            .store
            .session()
            .await
            .get(&format!("{}{}", service.prefix, id.as_str()))
            .await
    }

    pub async fn read(&self, key: &QueryKey) -> Result<ReadState, String> {
        let service = self
            .scopes
            .values()
            .find(|service| {
                let pin = &service.pin;
                pin.provider == key.scope.provider
                    && pin.name == key.scope.service
                    && pin.version == key.scope.version
                    && pin.queries.contains_key(&key.scope.query)
            })
            .ok_or("fixture read does not match a service")?;
        if key.scope.project != self.project
            || key.scope.host != self.caller.host
            || key.scope.principal != self.caller.principal
        {
            return Err("fixture read does not belong to this scope".to_owned());
        }
        let query = &service.pin.queries[&key.scope.query];
        let page = match service.read {
            Scripted::Loading => return Ok(ReadState::Loading),
            Scripted::Unavailable => return Ok(ReadState::Unavailable),
            Scripted::Denied => return Ok(ReadState::Denied),
            Scripted::Error => {
                return Ok(ReadState::Error(
                    heiko_ui_client::read::Failure::ReadFailed(
                        "Scripted read failed".to_owned(),
                    ),
                ));
            }
            _ if service.native => self
                .registry
                .query_client_records_page(
                    self.caller.clone(),
                    Call {
                        project: self.project.clone(),
                        pin: service.pin.clone(),
                        operation: Operation::Query(key.scope.query.clone()),
                        arguments: serde_json::to_value(&key.scope.arguments)
                            .expect("typed query arguments"),
                    },
                    key.cursor.clone(),
                )
                .await
                .map_err(|error| format!("{error:?}"))?,
            _ => {
                let store = service.store.session().await;
                if let QueryResult::Paged(page) = &query.returns {
                    let result = client_records::paged(
                        &store,
                        key.clone(),
                        query,
                        page,
                        &service.pin.row,
                        &service.prefix,
                        PageAuthority {
                            package: &self.caller.package,
                            pin: &service.pin.fingerprint,
                            provider: "preview",
                            presentation: None,
                        },
                    )
                    .await;
                    return match result {
                        Ok(page) if matches!(service.read, Scripted::Stale) => {
                            Ok(ReadState::Stale(page))
                        }
                        Ok(page) => Ok(ReadState::Ready(page)),
                        Err(client_records::Error::Result(failure)) => {
                            Ok(ReadState::Error(failure))
                        }
                        Err(error) => Err(format!("{error:?}")),
                    };
                }
                let rows = if matches!(
                    query.returns,
                    heiko_ui_client::contract::QueryResult::Record(_)
                ) {
                    let id = query
                        .record_target(&key.scope.arguments)
                        .ok_or("record query needs a native ID")?;
                    store
                        .get(&format!("{}{}", service.prefix, id.as_str()))
                        .await?
                        .into_iter()
                        .collect()
                } else {
                    store
                        .list(&service.prefix)
                        .await?
                        .into_iter()
                        .map(|(_, row)| row)
                        .collect::<Vec<_>>()
                };
                let rows = rows
                    .into_iter()
                    .map(serde_json::from_value::<RawRecord>)
                    .collect::<Result<Vec<_>, _>>()
                    .map_err(|error| error.to_string())?;
                let snapshot = if matches!(
                    query.returns,
                    heiko_ui_client::contract::QueryResult::Record(_)
                ) {
                    rows.first().map(|row| row.revision.clone())
                } else {
                    None
                }
                .unwrap_or_else(|| Revision::new("fixture-snapshot"));
                Page::validate(
                    key.clone(),
                    RawPage {
                        snapshot,
                        rows,
                        next: None,
                    },
                    &service.pin.queries[&key.scope.query],
                    &service.pin.row,
                )
                .map_err(|error| format!("{error:?}"))?
            }
        };
        let page = if self.reverse
            && !matches!(query.returns, QueryResult::Paged(_))
        {
            Page::validate(
                key.clone(),
                RawPage {
                    snapshot: page.snapshot().clone(),
                    rows: page
                        .rows()
                        .iter()
                        .rev()
                        .map(|row| RawRecord {
                            id: row.reference.id.clone(),
                            revision: row.reference.revision.clone(),
                            fields: row
                                .fields
                                .iter()
                                .map(|(field, value)| {
                                    (
                                        field.clone(),
                                        serde_json::to_value(value)
                                            .expect("typed field"),
                                    )
                                })
                                .collect(),
                        })
                        .collect(),
                    next: None,
                },
                &service.pin.queries[&key.scope.query],
                &service.pin.row,
            )
            .map_err(|error| format!("{error:?}"))?
        } else {
            page
        };
        Ok(if matches!(service.read, Scripted::Stale) {
            ReadState::Stale(page)
        } else {
            ReadState::Ready(page)
        })
    }
}

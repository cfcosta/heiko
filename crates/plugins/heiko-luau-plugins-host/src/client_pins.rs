//! Reads and explicitly updates public schema pins for offline authoring.

use std::{
    collections::{BTreeMap, BTreeSet},
    fs::File,
    io::{self, Write},
    path::Path,
};

use heiko_ui_client::{
    contract::{Service, ServiceContract, unique_names},
    imports::{ServiceImport, valid_alias},
    resolve::{PublicPin, Resolution, Resolutions, Unavailable},
};
use serde::{Deserialize, Serialize};

const FORMAT: u32 = 1;
const MAX_PIN_BYTES: usize = 1024 * 1024;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Pin {
    Available(Box<PublicPin>),
    OptionalUnavailable(Unavailable),
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SchemaPins {
    format: u32,
    #[serde(deserialize_with = "unique_names")]
    imports: BTreeMap<String, Pin>,
}

impl SchemaPins {
    pub fn from_resolutions(resolved: &Resolutions) -> Self {
        let imports = resolved
            .iter()
            .map(|(alias, value)| {
                let pin = match value {
                    Resolution::Available(pin) => {
                        Pin::Available(Box::new(pin.public.clone()))
                    }
                    Resolution::OptionalUnavailable(status) => {
                        Pin::OptionalUnavailable(*status)
                    }
                };
                (alias.clone(), pin)
            })
            .collect();
        Self {
            format: FORMAT,
            imports,
        }
    }

    pub fn imports(&self) -> &BTreeMap<String, Pin> {
        &self.imports
    }

    /// Verifies the file and exact operation ceiling against the manifest.
    /// No provider implementation or user grant is needed.
    pub fn check(
        &self,
        requested: &BTreeMap<String, ServiceImport>,
    ) -> Result<(), String> {
        self.verify()?;
        if !self.imports.keys().eq(requested.keys()) {
            return Err("schema pin aliases do not match the client manifest"
                .to_owned());
        }
        for (alias, pin) in &self.imports {
            let request = &requested[alias];
            match pin {
                Pin::Available(pin) if pin.matches_import(request) => {}
                Pin::OptionalUnavailable(_) if request.optional => {}
                _ => {
                    return Err(format!(
                        "{alias}: pinned operations do not match the client manifest"
                    ));
                }
            }
        }
        Ok(())
    }

    pub fn load(
        path: &Path,
        requested: &BTreeMap<String, ServiceImport>,
    ) -> Result<Self, String> {
        let pins =
            read(path).map_err(|e| format!("{}: {e}", path.display()))?;
        pins.check(requested)?;
        Ok(pins)
    }

    pub fn compare_live(&self, resolved: &Resolutions) -> Result<(), String> {
        let current = Self::from_resolutions(resolved);
        current.check_same_version(self)?;
        if self.imports != current.imports {
            return Err(format!(
                "public schema pins changed for {}",
                self.changed(&current).join(", ")
            ));
        }
        Ok(())
    }

    /// Updates a validated pin atomically and returns the aliases that changed.
    pub fn save(
        &self,
        path: &Path,
        requested: &BTreeMap<String, ServiceImport>,
    ) -> Result<Vec<String>, String> {
        self.save_reviewed(path, requested, |_, _| Ok(()))
    }

    /// Gives the caller the exact diff while holding the same directory lock
    /// that protects the atomic replacement.
    pub fn save_reviewed(
        &self,
        path: &Path,
        requested: &BTreeMap<String, ServiceImport>,
        review: impl FnOnce(Option<&Self>, &[String]) -> Result<(), String>,
    ) -> Result<Vec<String>, String> {
        self.check(requested)?;
        let parent = path
            .parent()
            .filter(|parent| !parent.as_os_str().is_empty())
            .unwrap_or_else(|| Path::new("."));
        let directory = File::open(parent)
            .map_err(|e| format!("{}: {e}", parent.display()))?;
        directory
            .lock()
            .map_err(|e| format!("{}: {e}", parent.display()))?;
        let previous = match read(path) {
            Ok(previous) => Some(previous),
            Err(error) if error.kind() == io::ErrorKind::NotFound => None,
            Err(error) => return Err(format!("{}: {error}", path.display())),
        };
        let changed = match &previous {
            Some(previous) => {
                self.check_same_version(previous)?;
                previous.changed(self)
            }
            None => self.imports.keys().cloned().collect(),
        };
        review(previous.as_ref(), &changed)?;
        if !changed.is_empty() || previous.is_none() {
            let bytes = serde_json::to_vec(self).map_err(|e| e.to_string())?;
            if bytes.len() > MAX_PIN_BYTES {
                return Err("schema pin exceeds its size limit".to_owned());
            }
            atomic_write(path, |file| file.write_all(&bytes))
                .map_err(|e| format!("{}: {e}", path.display()))?;
        }
        Ok(changed)
    }

    fn verify(&self) -> Result<(), String> {
        if self.format != FORMAT {
            return Err(format!(
                "unsupported schema pin format {}",
                self.format
            ));
        }
        for (alias, pin) in &self.imports {
            if !valid_alias(alias) {
                return Err(format!("{alias:?}: invalid service alias"));
            }
            if let Pin::Available(pin) = pin {
                let name = pin
                    .name
                    .split_once('.')
                    .map(|(_, service)| service)
                    .ok_or_else(|| {
                        format!("{alias}: missing qualified service name")
                    })?;
                if pin.provider.as_str().trim().is_empty()
                    || pin.provider.as_str().chars().any(char::is_control)
                {
                    return Err(format!("{alias}: invalid provider identity"));
                }
                let service = Service {
                    version: pin.version,
                    scope: pin.scope,
                    row: pin.row.clone(),
                    queries: pin.queries.clone(),
                    commands: pin.commands.clone(),
                };
                ServiceContract(BTreeMap::from([(name.to_owned(), service)]))
                    .validate_pin()
                    .map_err(|error| format!("{alias}: {error}"))?;
                if !pin.fingerprints_match() {
                    return Err(format!(
                        "{alias}: public schema fingerprint does not match"
                    ));
                }
            }
        }
        Ok(())
    }

    fn check_same_version(&self, previous: &Self) -> Result<(), String> {
        for (alias, value) in &previous.imports {
            let (Pin::Available(old), Some(Pin::Available(new))) =
                (value, self.imports.get(alias))
            else {
                continue;
            };
            if old.provider == new.provider
                && old.name == new.name
                && old.version == new.version
                && (old.scope != new.scope
                    || old.row != new.row
                    || old.queries.iter().any(|(name, query)| {
                        new.queries
                            .get(name)
                            .is_some_and(|value| value != query)
                    })
                    || old.commands.iter().any(|(name, command)| {
                        new.commands
                            .get(name)
                            .is_some_and(|value| value != command)
                    }))
            {
                return Err(format!(
                    "{alias}: public schema changed at the same version"
                ));
            }
        }
        Ok(())
    }

    fn changed(&self, other: &Self) -> Vec<String> {
        self.imports
            .keys()
            .chain(other.imports.keys())
            .collect::<BTreeSet<_>>()
            .into_iter()
            .filter(|key| self.imports.get(*key) != other.imports.get(*key))
            .cloned()
            .collect()
    }
}

fn read(path: &Path) -> io::Result<SchemaPins> {
    use io::Read;
    let mut bytes = Vec::new();
    File::open(path)?
        .take(MAX_PIN_BYTES as u64 + 1)
        .read_to_end(&mut bytes)?;
    if bytes.len() > MAX_PIN_BYTES {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "schema pin exceeds its size limit",
        ));
    }
    let content = std::str::from_utf8(&bytes)
        .map_err(|e| io::Error::new(io::ErrorKind::InvalidData, e))?;
    let pins: SchemaPins = heiko_ui_client::decode_json(content)
        .map_err(|e| io::Error::new(io::ErrorKind::InvalidData, e))?;
    pins.verify()
        .map_err(|e| io::Error::new(io::ErrorKind::InvalidData, e))?;
    Ok(pins)
}

fn atomic_write(
    path: &Path,
    write: impl FnOnce(&mut File) -> io::Result<()>,
) -> io::Result<()> {
    let parent = path
        .parent()
        .filter(|parent| !parent.as_os_str().is_empty())
        .unwrap_or_else(|| Path::new("."));
    let mut temp = tempfile::NamedTempFile::new_in(parent)?;
    write(temp.as_file_mut())?;
    temp.as_file().sync_all()?;
    temp.persist(path).map_err(|error| error.error)?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use std::fs;

    use heiko_ui_client::{
        PackageId,
        contract::FieldType,
        resolve::{PublishedService, resolve},
    };
    use serde_json::json;

    use super::*;

    const CONTRACT: &str = r#"return {
        tasks = {
            version = 1, scope = "project", row = { done = "boolean" },
            queries = { list = { returns = "rows", limit = 50 } },
            commands = { finish = { target = "row", returns = "row" } },
        },
    }"#;

    fn requested(commands: bool) -> BTreeMap<String, ServiceImport> {
        let read = |service: &str, optional| ServiceImport {
            service: service.to_owned(),
            version: std::num::NonZeroU32::MIN,
            queries: BTreeSet::from(["list".to_owned()]),
            commands: BTreeSet::new(),
            optional,
        };
        let mut tasks = read("checklist.tasks", false);
        if commands {
            tasks.commands.insert("finish".to_owned());
        }
        BTreeMap::from([
            ("tasks".to_owned(), tasks),
            ("maybe".to_owned(), read("other.tasks", true)),
        ])
    }

    fn from_contract() -> PublishedService {
        let mut parsed =
            crate::client_contract::parse("src/contract.luau", CONTRACT)
                .unwrap();
        PublishedService {
            provider: PackageId::new("checklist"),
            name: "checklist.tasks".to_owned(),
            schema: parsed.schema.0.remove("tasks").unwrap(),
        }
    }

    fn resolve_pins(
        requested: &BTreeMap<String, ServiceImport>,
        provider: PublishedService,
        reverse: bool,
    ) -> Resolutions {
        let mut requests: Vec<_> = requested.clone().into_iter().collect();
        if reverse {
            requests.reverse();
        }
        resolve(
            &PackageId::new("layout"),
            &[],
            &[provider],
            &BTreeMap::new(),
            requests,
            &Resolutions::new(),
        )
        .unwrap()
    }

    #[test]
    fn client_schema_pin_is_deterministic_and_recovers_offline() {
        let dir = tempfile::tempdir().unwrap();
        let source = dir.path().join("provider.luau");
        fs::write(&source, "error('authoring must not evaluate me')").unwrap();
        let path = dir.path().join("contracts.json");
        let requested = requested(false);
        let provider = from_contract();
        let resolved = resolve_pins(&requested, provider.clone(), false);
        let pins = SchemaPins::from_resolutions(&resolved);
        assert_eq!(pins.save(&path, &requested).unwrap(), ["maybe", "tasks"]);
        let bytes = fs::read(&path).unwrap();
        fs::remove_file(source).unwrap();
        let loaded = SchemaPins::load(&path, &requested).unwrap();
        assert_eq!(loaded, pins);
        assert_eq!(
            loaded.imports()["maybe"],
            Pin::OptionalUnavailable(Unavailable::Missing)
        );
        loaded.compare_live(&resolved).unwrap();
        let alternate = resolve_pins(&requested, provider, true);
        assert_eq!(
            serde_json::to_vec(&SchemaPins::from_resolutions(&alternate))
                .unwrap(),
            bytes
        );
        assert_eq!(fs::read(&path).unwrap(), bytes);
    }

    #[test]
    fn client_schema_pin_refuses_tampering_and_widening_and_keeps_old_file() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("contracts.json");
        let read_only = requested(false);
        let provider = from_contract();
        let current = resolve_pins(&read_only, provider.clone(), false);
        let pins = SchemaPins::from_resolutions(&current);
        pins.save(&path, &read_only).unwrap();
        let original = fs::read(&path).unwrap();
        let mut changed = provider.clone();
        changed
            .schema
            .row
            .insert("done".to_owned(), FieldType::String);
        let changed = resolve_pins(&read_only, changed, false);
        assert!(
            pins.compare_live(&changed)
                .unwrap_err()
                .contains("same version")
        );
        assert!(
            SchemaPins::from_resolutions(&changed)
                .save(&path, &read_only)
                .is_err()
        );
        let writes = requested(true);
        let wider = SchemaPins::from_resolutions(&resolve_pins(
            &writes, provider, false,
        ));
        assert!(
            wider
                .save(&path, &read_only)
                .unwrap_err()
                .contains("operations")
        );
        assert!(
            atomic_write(&path, |file| {
                file.write_all(b"half a file")?;
                Err(io::Error::other("injected write failure"))
            })
            .is_err()
        );
        assert_eq!(fs::read(&path).unwrap(), original);

        let mut tampered = serde_json::to_value(&pins).unwrap();
        tampered["imports"]["tasks"]["available"]["fingerprint"] =
            json!("forged");
        fs::write(&path, serde_json::to_vec(&tampered).unwrap()).unwrap();
        assert!(
            SchemaPins::load(&path, &read_only)
                .unwrap_err()
                .contains("fingerprint")
        );
    }

    #[test]
    fn client_pin_command_keeps_the_committed_lock_if_a_replacement_is_interrupted()
     {
        let root = tempfile::tempdir().unwrap();
        let path = root.path().join("heiko.client.lock.json");
        let requested = requested(false);
        let resolutions = resolve_pins(&requested, from_contract(), false);
        let pins = SchemaPins::from_resolutions(&resolutions);
        pins.save(&path, &requested).unwrap();
        let before = fs::read(&path).unwrap();
        let aborted = atomic_write(&path, |temp| {
            temp.write_all(br#"{"format":"#)?;
            Err(io::Error::new(
                io::ErrorKind::Interrupted,
                "interrupted replacement",
            ))
        })
        .unwrap_err();
        assert_eq!(aborted.kind(), io::ErrorKind::Interrupted);
        assert_eq!(fs::read(&path).unwrap(), before);
        assert_eq!(SchemaPins::load(&path, &requested).unwrap(), pins);
        assert_eq!(fs::read_dir(root.path()).unwrap().count(), 1);
    }
}

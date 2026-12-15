//! Explicit upgrades from collaborative text to a versioned typed field.

use std::{collections::BTreeMap, num::NonZeroU32};

use heiko_crdt::{
    canonical::{Hash, hash_value, hex_encode},
    dot::Hlc,
};
use heiko_ui_client::{PackageId, contract::FieldType, read::FieldValue};
use heiko_ui_plugin::client_services::Origin;
use serde::{Deserialize, Serialize};

use crate::class_a::{ClassAState, is_draft_key};

pub(crate) const NAMESPACE: &str = "heiko-client-field-upgrades";
const MAX_STRING: usize = 4096;

#[derive(Debug, Clone, Serialize, minicbor::Encode, minicbor::Decode)]
pub struct Scope {
    #[n(0)]
    pub host: String,
    #[n(1)]
    pub project: String,
    #[n(2)]
    pub owner: PackageId,
    #[n(3)]
    pub field: String,
}

pub type TypedValue = BTreeMap<String, FieldValue>;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Error {
    InvalidSchema,
    Denied,
    MissingDraft,
    IncompleteDraft,
    Conversion,
    InvalidValue,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Recovery {
    Changed(String),
    Cleared,
}

#[derive(Debug, PartialEq, Eq)]
pub struct View {
    pub legacy_text: Option<String>,
    pub value: Option<TypedValue>,
    pub recovery: Option<Recovery>,
}

#[derive(
    Debug, Clone, Serialize, Deserialize, minicbor::Encode, minicbor::Decode,
)]
struct Imported {
    #[cbor(n(0), with = "minicbor::bytes")]
    version: Hash,
    #[cbor(n(1), with = "minicbor::bytes")]
    text_hash: Hash,
    #[n(2)]
    value: TypedValue,
}

/// Trusted mapping associated with an explicitly selected schema upgrade.
pub struct Upgrade {
    scope: Scope,
    source_key: String,
    import_key: String,
    value_key: String,
    shape: BTreeMap<String, FieldType>,
}

impl Upgrade {
    pub fn new(
        scope: Scope,
        source_key: String,
        from: NonZeroU32,
        to: NonZeroU32,
        shape: BTreeMap<String, FieldType>,
    ) -> Result<Self, Error> {
        let owner = scope.owner.as_str();
        if [
            scope.host.as_str(),
            scope.project.as_str(),
            owner,
            scope.field.as_str(),
            &source_key,
        ]
        .into_iter()
        .any(|segment| {
            segment.trim().is_empty()
                || segment.len() > 256
                || segment.chars().any(char::is_control)
        }) || owner == NAMESPACE
            || !is_draft_key(owner, &source_key)
            || from >= to
            || shape.is_empty()
            || shape.len() > 32
            || shape.keys().any(|name| {
                name.is_empty()
                    || name.len() > 128
                    || name.chars().any(char::is_control)
            })
        {
            return Err(Error::InvalidSchema);
        }
        let id = hash_value(&(
            "heiko/client-field/upgrade/v1",
            &scope,
            &source_key,
            from,
            to,
            &shape,
        ))
        .map_err(|_| Error::InvalidSchema)?;
        let id = hex_encode(&id);
        Ok(Self {
            scope,
            source_key,
            import_key: format!("import/v1/{id}"),
            value_key: format!("value/v1/{id}"),
            shape,
        })
    }

    fn authorize(&self, origin: &Origin, project: &str) -> Result<(), Error> {
        if self.scope.host == origin.host
            && self.scope.owner == origin.package
            && self.scope.project == project
        {
            Ok(())
        } else {
            Err(Error::Denied)
        }
    }

    fn valid(&self, value: &TypedValue) -> bool {
        value.len() == self.shape.len()
            && self.shape.iter().all(|(name, kind)| {
                match (kind, value.get(name)) {
                    (FieldType::Boolean, Some(FieldValue::Boolean(_))) => true,
                    (FieldType::String, Some(FieldValue::String(text))) => {
                        text.len() <= MAX_STRING
                    }
                    _ => false,
                }
            })
    }

    fn imported(&self, state: &ClassAState) -> Option<Imported> {
        let entry: Imported = serde_json::from_value(
            state.ui_value(NAMESPACE, &self.import_key)??.clone(),
        )
        .ok()?;
        self.valid(&entry.value).then_some(entry)
    }

    fn legacy<'a>(
        &self,
        state: &'a ClassAState,
    ) -> Option<(&'a str, Option<Hash>)> {
        let slot = state.drafts.get(&(
            self.scope.owner.as_str().to_owned(),
            self.source_key.clone(),
        ))?;
        let text = slot.as_str()?;
        let draft = slot.active.as_ref()?;
        let ready = draft.text.ready_frontier();
        let version = (ready == draft.text.frontier()).then(|| {
            hash_value(&(draft.epoch, ready)).expect("bounded draft identity")
        });
        Some((text, version))
    }

    /// Conversion runs only for an explicitly requested initial import.
    /// Its output and provenance share one CRDT mutation.
    pub fn import(
        &self,
        state: &mut ClassAState,
        origin: &Origin,
        project: &str,
        stamp: Hlc,
        convert: impl FnOnce(&str) -> Option<TypedValue>,
    ) -> Result<Option<ClassAState>, Error> {
        self.authorize(origin, project)?;
        if self.imported(state).is_some() {
            return Ok(None);
        }
        let (text, version) = self.legacy(state).ok_or(Error::MissingDraft)?;
        let version = version.ok_or(Error::IncompleteDraft)?;
        let value = convert(text).ok_or(Error::Conversion)?;
        if !self.valid(&value) {
            return Err(Error::InvalidValue);
        }
        let entry = Imported {
            version,
            text_hash: heiko_crdt::canonical::blake3_hash(text.as_bytes()),
            value,
        };
        let payload = serde_json::to_value(entry).expect("typed field upgrade");
        Ok(Some(state.set_ui(
            NAMESPACE,
            &self.import_key,
            Some(payload),
            stamp.replica,
            stamp,
        )))
    }

    /// A direct v2 edit is authoritative over an import in any arrival order.
    pub fn write(
        &self,
        state: &mut ClassAState,
        origin: &Origin,
        project: &str,
        stamp: Hlc,
        value: TypedValue,
    ) -> Result<ClassAState, Error> {
        self.authorize(origin, project)?;
        if !self.valid(&value) {
            return Err(Error::InvalidValue);
        }
        let value = serde_json::to_value(value).expect("typed field value");
        Ok(state.set_ui(
            NAMESPACE,
            &self.value_key,
            Some(value),
            stamp.replica,
            stamp,
        ))
    }

    pub fn read(
        &self,
        state: &ClassAState,
        origin: &Origin,
        project: &str,
    ) -> Result<View, Error> {
        self.authorize(origin, project)?;
        let stored = state
            .ui_value(NAMESPACE, &self.value_key)
            .flatten()
            .and_then(|value| {
                serde_json::from_value::<TypedValue>(value.clone()).ok()
            })
            .filter(|value| self.valid(value));
        let imported = self.imported(state);
        let legacy = self.legacy(state);
        let recovery = imported.as_ref().and_then(|entry| match legacy {
            Some((text, Some(version)))
                if version != entry.version
                    && heiko_crdt::canonical::blake3_hash(text.as_bytes())
                        != entry.text_hash =>
            {
                Some(Recovery::Changed(text.to_owned()))
            }
            None if state
                .draft_value(self.scope.owner.as_str(), &self.source_key)
                == Some(None) =>
            {
                Some(Recovery::Cleared)
            }
            _ => None,
        });
        Ok(View {
            legacy_text: legacy.map(|(text, _)| text.to_owned()),
            value: stored.or_else(|| imported.map(|entry| entry.value)),
            recovery,
        })
    }
}

#[cfg(test)]
mod tests {
    use std::path::Path;

    use heiko_crdt::{
        canonical::{decode, encode},
        dot::ReplicaId,
        store::JoinSemilattice,
    };
    use heiko_ui_plugin::UiState;
    use serde_json::json;

    use super::*;
    use crate::{class_a::PersistedClassA, test_support::hlc_stamp as stamp};

    const PLUGIN: &str = "issues";
    const KEY: &str = "card-layout.draft";
    const PROJECT: &str = "work";

    fn scope(owner: &str) -> Scope {
        Scope {
            host: "desk".into(),
            project: PROJECT.into(),
            owner: PackageId::new(owner),
            field: "card-layout".into(),
        }
    }

    fn shape() -> BTreeMap<String, FieldType> {
        BTreeMap::from([
            ("mode".into(), FieldType::String),
            ("expanded".into(), FieldType::Boolean),
        ])
    }

    fn version(value: u32) -> NonZeroU32 {
        value.try_into().unwrap()
    }

    fn fixture() -> (Upgrade, Origin) {
        let scope = scope(PLUGIN);
        let origin = Origin {
            host: scope.host.clone(),
            principal: "owner".into(),
            package: scope.owner.clone(),
        };
        (
            Upgrade::new(
                scope,
                KEY.to_owned(),
                version(1),
                version(2),
                shape(),
            )
            .unwrap(),
            origin,
        )
    }

    fn layout(mode: &str, expanded: bool) -> TypedValue {
        BTreeMap::from([
            ("mode".into(), FieldValue::String(mode.into())),
            ("expanded".into(), FieldValue::Boolean(expanded)),
        ])
    }

    fn old_text(
        state: &mut ClassAState,
        mode: &str,
        stamp: Hlc,
    ) -> ClassAState {
        state.set_ui(PLUGIN, KEY, Some(json!(mode)), stamp.replica, stamp)
    }

    fn original() -> (PersistedClassA, ClassAState) {
        let mut legacy = PersistedClassA::new(ReplicaId::from_bytes([1; 16]));
        let delta = old_text(&mut legacy.state, "compact", stamp(1, 2));
        (legacy, delta)
    }

    fn persist(path: &Path, state: &PersistedClassA) {
        let temp = path.with_extension("pending");
        std::fs::write(&temp, encode(state).unwrap()).unwrap();
        std::fs::rename(&temp, path).unwrap();
    }

    fn reopen(path: &Path) -> PersistedClassA {
        decode::<PersistedClassA>(&std::fs::read(path).unwrap())
            .unwrap()
            .reopened()
    }

    #[test]
    fn client_field_upgrade_recovers_an_interrupted_write_and_a_returning_legacy_writer()
     {
        let (upgrade, origin) = fixture();
        let (mut disk, original) = original();
        disk.state.set_ui(
            PLUGIN,
            KEY,
            Some(json!({"mode": "wide", "expanded": true})),
            stamp(1, 3).replica,
            stamp(1, 3),
        );
        let mut ui = UiState::default();
        disk.state.project_ui(&mut ui);
        assert_eq!(ui.get(PLUGIN, KEY), Some(&json!("compact")));

        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("crdt.cbor");
        persist(&path, &disk);
        upgrade
            .import(&mut disk.state, &origin, PROJECT, stamp(1, 4), |text| {
                Some(layout(text, false))
            })
            .unwrap()
            .unwrap();
        let bytes = encode(&disk).unwrap();
        std::fs::write(
            path.with_extension("pending"),
            &bytes[..bytes.len() / 2],
        )
        .unwrap();
        let mut disk = reopen(&path);
        assert_eq!(
            upgrade.read(&disk.state, &origin, PROJECT).unwrap().value,
            None
        );
        upgrade
            .import(&mut disk.state, &origin, PROJECT, stamp(2, 5), |text| {
                Some(layout(text, false))
            })
            .unwrap()
            .unwrap();
        persist(&path, &disk);
        let mut disk = reopen(&path);
        assert_eq!(
            upgrade.read(&disk.state, &origin, PROJECT).unwrap(),
            View {
                legacy_text: Some("compact".into()),
                value: Some(layout("compact", false)),
                recovery: None,
            }
        );
        assert!(
            upgrade
                .import(
                    &mut disk.state,
                    &origin,
                    PROJECT,
                    stamp(2, 6),
                    |_| panic!("already imported")
                )
                .unwrap()
                .is_none()
        );

        let mut old_replica = ClassAState::new();
        old_replica.join(original.clone());
        disk.state.join(original);
        assert!(
            upgrade
                .read(&disk.state, &origin, PROJECT)
                .unwrap()
                .recovery
                .is_none()
        );
        let returning = old_text(&mut old_replica, "review", stamp(3, 7));
        disk.state.join(returning.clone());
        disk.state.join(returning);
        assert_eq!(
            upgrade.read(&disk.state, &origin, PROJECT).unwrap(),
            View {
                legacy_text: Some("review".into()),
                value: Some(layout("compact", false)),
                recovery: Some(Recovery::Changed("review".into())),
            }
        );
        assert!(
            upgrade
                .import(
                    &mut disk.state,
                    &origin,
                    PROJECT,
                    stamp(2, 8),
                    |_| panic!("late v1 draft only offers recovery")
                )
                .unwrap()
                .is_none()
        );
        disk.state.project_ui(&mut ui);
        assert_eq!(ui.get(PLUGIN, KEY), Some(&json!("review")));
        assert!(ui.of(NAMESPACE).is_empty());
        persist(&path, &disk);
        assert_eq!(
            upgrade
                .read(&reopen(&path).state, &origin, PROJECT)
                .unwrap()
                .recovery,
            Some(Recovery::Changed("review".into()))
        );
    }

    #[test]
    fn client_field_upgrade_preserves_new_typed_writes_in_every_delivery_order()
    {
        let (upgrade, origin) = fixture();
        let (old, source) = original();
        let mut importing = old.state.clone();
        let imported = upgrade
            .import(&mut importing, &origin, PROJECT, stamp(2, 99), |text| {
                Some(layout(text, false))
            })
            .unwrap()
            .unwrap();
        let mut typing = old.state;
        let direct = upgrade
            .write(
                &mut typing,
                &origin,
                PROJECT,
                stamp(3, 20),
                layout("new mode", true),
            )
            .unwrap();
        let deliveries = [source, imported, direct];
        for order in [
            [0, 1, 2],
            [0, 2, 1],
            [1, 0, 2],
            [1, 2, 0],
            [2, 0, 1],
            [2, 1, 0],
        ] {
            let mut state = ClassAState::new();
            for step in order {
                state.join(deliveries[step].clone());
                state.join(deliveries[step].clone());
            }
            assert_eq!(
                upgrade.read(&state, &origin, PROJECT).unwrap(),
                View {
                    legacy_text: Some("compact".into()),
                    value: Some(layout("new mode", true)),
                    recovery: None,
                },
                "order {order:?}"
            );
            assert!(
                upgrade
                    .import(
                        &mut state,
                        &origin,
                        PROJECT,
                        stamp(4, 100),
                        |_| panic!("duplicate import")
                    )
                    .unwrap()
                    .is_none()
            );
        }
    }

    #[test]
    fn client_field_upgrade_rejects_unauthorized_same_key_and_failed_conversions()
     {
        let (upgrade, origin) = fixture();
        let (mut disk, _) = original();
        let before = disk.state.clone();
        assert_eq!(
            upgrade.import(
                &mut disk.state,
                &origin,
                PROJECT,
                stamp(1, 5),
                |_| None
            ),
            Err(Error::Conversion)
        );
        assert_eq!(
            upgrade.import(
                &mut disk.state,
                &origin,
                PROJECT,
                stamp(1, 5),
                |_| Some(BTreeMap::new())
            ),
            Err(Error::InvalidValue)
        );
        assert_eq!(
            upgrade.import(
                &mut disk.state,
                &origin,
                "other",
                stamp(1, 5),
                |_| panic!("denied before running conversion")
            ),
            Err(Error::Denied)
        );
        assert!(
            Upgrade::new(
                scope(PLUGIN),
                KEY.into(),
                version(2),
                version(2),
                shape()
            )
            .is_err()
        );
        assert!(
            Upgrade::new(
                scope(NAMESPACE),
                upgrade.value_key.clone(),
                version(1),
                version(2),
                shape()
            )
            .is_err()
        );
        assert_eq!(disk.state, before);
        assert_eq!(disk.state.draft_value(PLUGIN, KEY), Some(Some("compact")));
        assert_eq!(
            upgrade.read(&disk.state, &origin, PROJECT).unwrap().value,
            None
        );
    }
}

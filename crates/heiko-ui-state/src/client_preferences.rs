//! Typed Class A preferences with a separate register for each field.

use std::collections::BTreeMap;

use base64::{Engine as _, engine::general_purpose::URL_SAFE_NO_PAD};
use heiko_crdt::{canonical, dot::Hlc};
use heiko_ui_client::{PackageId, read::FieldValue};
use heiko_ui_plugin::client_services::Origin;
use serde::Serialize;
use serde_json::Value;

use crate::class_a::ClassAState;

pub(crate) const NAMESPACE: &str = "heiko-client-preferences";
const LIMIT: usize = 256;
const MAX_STRING: usize = 4096;

#[derive(
    Debug, Clone, PartialEq, Eq, Serialize, minicbor::Encode, minicbor::Decode,
)]
pub struct Scope {
    #[n(0)]
    pub host: String,
    #[n(1)]
    pub project: String,
    #[n(2)]
    pub owner: PackageId,
    #[n(3)]
    pub schema: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Merge {
    LastWriterWins,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Preference {
    pub default: FieldValue,
    pub merge: Merge,
}

impl Preference {
    fn accepts(&self, value: &FieldValue) -> bool {
        match (&self.default, value) {
            (FieldValue::Boolean(_), FieldValue::Boolean(_)) => true,
            (FieldValue::String(_), FieldValue::String(value)) => {
                value.len() <= MAX_STRING
            }
            _ => false,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Error {
    InvalidSchema,
    Denied,
    UnknownField,
    WrongValue,
}

/// A trusted declaration for shared settings within one provider and project.
pub struct Schema {
    scope: Scope,
    fields: BTreeMap<String, (Preference, String)>,
}

impl Schema {
    pub fn new(
        scope: Scope,
        preferences: impl IntoIterator<Item = (String, Preference)>,
    ) -> Result<Self, Error> {
        if [
            scope.host.as_str(),
            scope.project.as_str(),
            scope.owner.as_str(),
            scope.schema.as_str(),
        ]
        .iter()
        .any(|part| part.is_empty() || part.len() > LIMIT)
        {
            return Err(Error::InvalidSchema);
        }
        let mut fields = BTreeMap::new();
        for (name, declaration) in preferences {
            if name.is_empty()
                || name.len() > LIMIT
                || !name.bytes().all(|byte| {
                    byte.is_ascii_alphanumeric() || matches!(byte, b'_' | b'-')
                })
                || !declaration.accepts(&declaration.default)
            {
                return Err(Error::InvalidSchema);
            }
            let encoded = canonical::encode(&(1u8, &scope, &name))
                .map_err(|_| Error::InvalidSchema)?;
            let key = format!("preference/{}", URL_SAFE_NO_PAD.encode(encoded));
            if fields.insert(name, (declaration, key)).is_some() {
                return Err(Error::InvalidSchema);
            }
        }
        Ok(Self { scope, fields })
    }

    fn authorize(&self, caller: &Origin, project: &str) -> Result<(), Error> {
        if self.scope.host == caller.host
            && self.scope.owner == caller.package
            && self.scope.project == project
        {
            Ok(())
        } else {
            Err(Error::Denied)
        }
    }

    /// Assigns one leaf or clears it back to the schema default.
    pub fn write(
        &self,
        state: &mut ClassAState,
        caller: &Origin,
        project: &str,
        name: &str,
        value: Option<FieldValue>,
        stamp: Hlc,
    ) -> Result<ClassAState, Error> {
        self.authorize(caller, project)?;
        let (field, key) = self.fields.get(name).ok_or(Error::UnknownField)?;
        if value.as_ref().is_some_and(|value| !field.accepts(value)) {
            return Err(Error::WrongValue);
        }
        let value = value.map(|value| match value {
            FieldValue::String(value) => Value::String(value),
            FieldValue::Boolean(value) => Value::Bool(value),
        });
        match field.merge {
            Merge::LastWriterWins => {
                Ok(state.set_ui(NAMESPACE, key, value, stamp.replica, stamp))
            }
        }
    }

    /// Resolves declared values for the live scope after type-checking the
    /// winning leaves again. This is the projection for the client.
    pub fn read(
        &self,
        state: &ClassAState,
        caller: &Origin,
        project: &str,
    ) -> Result<BTreeMap<String, FieldValue>, Error> {
        self.authorize(caller, project)?;
        Ok(self
            .fields
            .iter()
            .map(|(name, (field, key))| {
                let value = match state.ui_value(NAMESPACE, key).flatten() {
                    Some(Value::String(value)) if value.len() <= MAX_STRING => {
                        Some(FieldValue::String(value.clone()))
                    }
                    Some(Value::Bool(value)) => {
                        Some(FieldValue::Boolean(*value))
                    }
                    _ => None,
                };
                (
                    name.clone(),
                    value
                        .filter(|value| field.accepts(value))
                        .unwrap_or_else(|| field.default.clone()),
                )
            })
            .collect())
    }
}

#[cfg(test)]
mod tests {
    use hegel::{TestCase, generators as gs};
    use heiko_crdt::store::JoinSemilattice as _;
    use heiko_ui_plugin::UiState;

    use super::*;
    use crate::{
        class_a::{PersistedClassA, is_draft_key},
        test_support::hlc_stamp as stamp,
    };

    fn initial_scope() -> Scope {
        Scope {
            host: "host-a".into(),
            project: "garden".into(),
            owner: PackageId::new("issues"),
            schema: "display/v1".into(),
        }
    }

    fn text(value: &str) -> FieldValue {
        FieldValue::String(value.to_owned())
    }

    fn field(default: FieldValue) -> Preference {
        Preference {
            default,
            merge: Merge::LastWriterWins,
        }
    }

    fn schema(scope: Scope) -> Schema {
        Schema::new(
            scope,
            [
                ("sort".into(), field(text("oldest"))),
                ("density".into(), field(FieldValue::Boolean(false))),
            ],
        )
        .unwrap()
    }

    fn caller(scope: &Scope, principal: &str) -> Origin {
        Origin {
            host: scope.host.clone(),
            principal: principal.into(),
            package: scope.owner.clone(),
        }
    }

    #[hegel::test(test_cases = 64)]
    fn client_preference_keys_converge_as_independent_typed_registers(
        tc: TestCase,
    ) {
        let scope = initial_scope();
        let project = scope.project.as_str();
        let schema = schema(scope.clone());
        let callers = [caller(&scope, "phone"), caller(&scope, "desktop")];
        let mut replica = [ClassAState::new(), ClassAState::new()];
        let sort = schema
            .write(
                &mut replica[0],
                &callers[0],
                project,
                "sort",
                Some(text("newest")),
                stamp(1, 10),
            )
            .unwrap();
        let density = schema
            .write(
                &mut replica[1],
                &callers[1],
                project,
                "density",
                Some(FieldValue::Boolean(true)),
                stamp(2, 10),
            )
            .unwrap();
        let expected_initial = BTreeMap::from([
            ("sort".to_owned(), text("newest")),
            ("density".to_owned(), FieldValue::Boolean(true)),
        ]);
        for order in [[sort.clone(), density.clone()], [density, sort]] {
            let mut joined = ClassAState::new();
            for delta in order {
                joined.join(delta.clone());
                joined.join(delta);
            }
            assert_eq!(
                schema.read(&joined, &callers[0], project).unwrap(),
                expected_initial
            );
        }

        let mut expected = expected_initial;
        for tick in 11..=11 + tc.draw(gs::integers::<u64>().max_value(18)) {
            let owner = usize::from(tc.draw(gs::booleans()));
            let (name, input, default) = if tc.draw(gs::booleans()) {
                (
                    "sort",
                    text(tc.draw(gs::sampled_from(vec![
                        "newest", "priority", "漢字",
                    ]))),
                    text("oldest"),
                )
            } else {
                (
                    "density",
                    FieldValue::Boolean(tc.draw(gs::booleans())),
                    FieldValue::Boolean(false),
                )
            };
            let value = tc.draw(gs::booleans()).then_some(input);
            schema
                .write(
                    &mut replica[owner],
                    &callers[owner],
                    project,
                    name,
                    value.clone(),
                    stamp((owner + 1) as u8, tick),
                )
                .unwrap();
            expected.insert(name.to_owned(), value.unwrap_or(default));
        }
        let [left, right] = replica;
        for [first, second] in [[left.clone(), right.clone()], [right, left]] {
            let mut merged = ClassAState::new();
            merged.join(first.clone());
            merged.join(second);
            merged.join(first);
            assert_eq!(
                schema.read(&merged, &callers[1], project).unwrap(),
                expected
            );
        }
    }

    #[test]
    fn client_preference_keys_validate_both_writes_and_replica_projection() {
        let scope = initial_scope();
        let allowed = caller(&scope, "desktop");
        let schema = schema(scope.clone());
        let sort = &schema.fields["sort"].1;
        let density = &schema.fields["density"].1;
        assert_ne!(sort, density);
        assert!(!is_draft_key(NAMESPACE, sort));
        assert!(!is_draft_key(NAMESPACE, density));
        for bad in ["sort.draft", "draft.sort", "", "other/name"] {
            assert!(matches!(
                Schema::new(scope.clone(), [(bad.into(), field(text("x")))]),
                Err(Error::InvalidSchema)
            ));
        }

        let mut state = ClassAState::new();
        let before = state.root_hash();
        let foreign = Origin {
            package: PackageId::new("other"),
            ..allowed.clone()
        };
        for (caller, project, expected) in [
            (&foreign, "garden", Error::Denied),
            (&allowed, "home", Error::Denied),
        ] {
            assert_eq!(
                schema.write(
                    &mut state,
                    caller,
                    project,
                    "sort",
                    Some(text("forged")),
                    stamp(1, 11)
                ),
                Err(expected)
            );
        }
        assert_eq!(
            schema.write(
                &mut state,
                &allowed,
                "garden",
                "unknown",
                Some(text("forged")),
                stamp(1, 11)
            ),
            Err(Error::UnknownField)
        );
        assert_eq!(
            schema.write(
                &mut state,
                &allowed,
                "garden",
                "sort",
                Some(FieldValue::Boolean(true)),
                stamp(1, 11)
            ),
            Err(Error::WrongValue)
        );
        assert_eq!(state.root_hash(), before);

        state.set_ui(
            NAMESPACE,
            sort,
            Some(Value::Bool(true)),
            stamp(2, 12).replica,
            stamp(2, 12),
        );
        state.set_ui(
            NAMESPACE,
            density,
            Some(Value::String("foreign".into())),
            stamp(2, 13).replica,
            stamp(2, 13),
        );
        assert_eq!(
            schema.read(&state, &allowed, "garden").unwrap(),
            BTreeMap::from([
                ("sort".into(), text("oldest")),
                ("density".into(), FieldValue::Boolean(false)),
            ])
        );
        assert_eq!(schema.read(&state, &foreign, "garden"), Err(Error::Denied));

        let mut legacy = UiState::default();
        let slot = Value::String("legacy".into());
        state.set_ui(
            heiko_ui_plugin::slots::PICKS,
            "workspace",
            Some(slot.clone()),
            stamp(2, 14).replica,
            stamp(2, 14),
        );
        state.project_ui(&mut legacy);
        assert!(legacy.of(NAMESPACE).is_empty());
        assert_eq!(
            legacy.get(heiko_ui_plugin::slots::PICKS, "workspace"),
            Some(&slot)
        );
    }

    #[test]
    fn client_preference_keys_restore_concurrent_values_and_deletion_from_disk()
    {
        let scope = initial_scope();
        let schema = schema(scope.clone());
        let author = caller(&scope, "desktop");
        let subscriber = caller(&scope, "phone");
        let mut persisted = PersistedClassA::new(stamp(1, 1).replica);
        let mut phone = ClassAState::new();
        for (state, caller, value, stamp) in [
            (&mut persisted.state, &author, text("newest"), stamp(1, 2)),
            (&mut phone, &subscriber, text("priority"), stamp(2, 2)),
        ] {
            schema
                .write(state, caller, "garden", "sort", Some(value), stamp)
                .unwrap();
        }
        persisted.state.join(phone);
        assert_eq!(
            schema.read(&persisted.state, &author, "garden").unwrap()["sort"],
            text("priority")
        );
        schema
            .write(
                &mut persisted.state,
                &author,
                "garden",
                "sort",
                None,
                stamp(1, 3),
            )
            .unwrap();
        schema
            .write(
                &mut persisted.state,
                &author,
                "garden",
                "density",
                Some(FieldValue::Boolean(true)),
                stamp(1, 4),
            )
            .unwrap();

        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("crdt.cbor");
        std::fs::write(&path, canonical::encode(&persisted).unwrap()).unwrap();
        let restored =
            canonical::decode::<PersistedClassA>(&std::fs::read(path).unwrap())
                .unwrap()
                .reopened();
        assert_eq!(
            schema.read(&restored.state, &subscriber, "garden").unwrap(),
            BTreeMap::from([
                ("sort".into(), text("oldest")),
                ("density".into(), FieldValue::Boolean(true)),
            ])
        );
    }
}

//! Display markers for successful saves of collaborative edit sessions.

use heiko_crdt::{
    canonical::{hash_value, hex_encode},
    dot::{Hlc, ReplicaId},
};
use heiko_ui_client::{
    Revision,
    operation::{OperationId, SubmittedFields},
};
use heiko_ui_plugin::client_services::Origin;
use serde_json::Value;

use crate::{
    class_a::ClassAState,
    client_edit_sessions::{NAMESPACE, Session},
    client_operations::Operations,
};

const FIELD_TAG: &str = "edit-form/v1:";

/// The immutable field frontiers to include in the frozen command. Each
/// fingerprint covers the exact session, field, epoch, and causal frontier.
#[derive(Clone)]
pub struct FormVersion {
    fields: SubmittedFields,
}

impl FormVersion {
    pub(crate) fn capture(state: &ClassAState, session: &Session) -> Option<Self> {
        if state
            .shared_edit_session(session.scope(), session.id())
            .as_ref()
            != Some(session)
        {
            return None;
        }
        let session_key = session.index_key();
        let fields = session
            .fields()
            .map(|name| {
                let key = (NAMESPACE.to_owned(), session.field_key(name)?);
                let slot = state.drafts.get(&key)?;
                slot.as_str()?;
                let draft = slot.active.as_ref()?;
                let frontier = draft.text.frontier();
                if draft.text.ready_frontier() != frontier {
                    return None;
                }
                let hash = hash_value(&(
                    FIELD_TAG,
                    &session_key,
                    session.base(),
                    name,
                    draft.epoch,
                    frontier,
                ))
                .ok()?;
                Some((
                    name.to_owned(),
                    Revision::new(format!("{FIELD_TAG}{}", hex_encode(&hash))),
                ))
            })
            .collect::<Option<SubmittedFields>>()?;
        Some(Self { fields })
    }

    pub fn submitted(&self) -> &SubmittedFields {
        &self.fields
    }
}

fn marker_key(fields: &SubmittedFields) -> Option<String> {
    if fields.is_empty()
        || !fields.values().all(|value| {
            value.as_str().strip_prefix(FIELD_TAG).is_some_and(|hash| {
                hash.len() == 64
                    && hash
                        .bytes()
                        .all(|b| b.is_ascii_digit() || matches!(b, b'a'..=b'f'))
            })
        })
    {
        return None;
    }
    let hash = hash_value(&("heiko/edit-form/saved/v1", fields)).ok()?;
    Some(format!("saved/v1/{}", hex_encode(&hash)))
}

/// Evidence issued by the native operation reconciler. Replicated display
/// state cannot construct this token or advance the operation.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SavedForm(String);

impl Operations {
    pub(crate) fn confirmed_form_save(
        &self,
        origin: &Origin,
        id: OperationId,
    ) -> Option<SavedForm> {
        use crate::client_operations::State;

        let operation = self.get(id)?;
        if operation.submission.origin != *origin
            || !matches!(
                operation.state(),
                State::AppliedAwaitingRefresh(_) | State::Complete(_)
            )
        {
            return None;
        }
        marker_key(&operation.submission.submitted).map(SavedForm)
    }
}

impl ClassAState {
    /// Mark the captured version from an authenticated native command result.
    /// It can still be recorded after edits have advanced the local draft.
    pub(crate) fn mark_client_form_saved(
        &mut self,
        save: &SavedForm,
        replica: ReplicaId,
        stamp: Hlc,
    ) -> Option<(String, Box<Self>)> {
        let key = &save.0;
        if self.ui_value(NAMESPACE, key) == Some(Some(&Value::Bool(true))) {
            return None;
        }
        let delta = self.set_ui(
            NAMESPACE,
            key.clone(),
            Some(Value::Bool(true)),
            replica,
            stamp,
        );
        Some((key.clone(), Box::new(delta)))
    }

    /// Recomputed from all currently known field revisions after every join.
    /// Text and causality stay available through explicit recovery.
    pub(crate) fn is_client_form_saved(&self, session: &Session) -> bool {
        FormVersion::capture(self, session)
            .and_then(|version| marker_key(&version.fields))
            .is_some_and(|key| {
                self.ui_value(NAMESPACE, &key) == Some(Some(&Value::Bool(true)))
            })
    }
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeMap;

    use heiko_crdt::{
        canonical::{decode, encode_wire},
        dot::HlcClock,
        store::JoinSemilattice,
    };
    use heiko_ui_client::{
        PackageId,
        RecordId,
        RecordRef,
        activation::Proposal,
        contract::ServiceContract,
        operation::{Frozen, Outcome, Resource},
        read::QueryScope,
        resolve::{Resolution, exported_services, resolve},
    };
    use serde_json::json;

    use super::*;
    use crate::{
        class_a::PersistedClassA,
        client_edit_sessions::Open,
        client_fields::Scope,
        client_operations::State,
    };

    const ORDERS: [[usize; 3]; 6] = [
        [0, 1, 2],
        [0, 2, 1],
        [1, 0, 2],
        [1, 2, 0],
        [2, 0, 1],
        [2, 1, 0],
    ];

    fn open(
        state: &mut ClassAState,
        clock: &mut HlcClock,
    ) -> (Session, ClassAState) {
        let stamp = clock.tick(10);
        let Open::Created { session, delta } = state
            .open_shared_edit_session(
                Scope {
                    host: "desk".into(),
                    workflow: "heiko-issues.issue_edit/edit".into(),
                    project: "work".into(),
                    entity: RecordId::new("issue-A"),
                    schema: "issue-edit/v1".into(),
                    edit_session: None,
                },
                Revision::new("base"),
                &BTreeMap::from([
                    ("title".into(), "Title".into()),
                    ("description".into(), "Body".into()),
                ]),
                clock.replica(),
                stamp,
            )
            .unwrap()
        else {
            panic!("expect an independent session");
        };
        (session, *delta)
    }

    fn change(
        state: &mut ClassAState,
        session: &Session,
        name: &str,
        text: &str,
        clock: &mut HlcClock,
    ) -> ClassAState {
        let stamp = clock.tick(11);
        state
            .set_shared_edit_text(
                session,
                name,
                text.into(),
                clock.replica(),
                stamp,
            )
            .unwrap()
    }

    fn freeze(
        version: &FormVersion,
        session: &Session,
        title: &str,
        description: &str,
    ) -> (Origin, Frozen, Outcome) {
        let contract = ServiceContract::parse_json(r#"{"issue_edit":{"version":1,"scope":"project","row":{"title":"string","description":"string"},"commands":{"edit":{"target":"row","returns":"row","arguments":{"title":"string","description":"string"}}}}}"#).unwrap();
        let provider = PackageId::new("heiko-issues");
        let exports = exported_services(&provider, &contract);
        let own = resolve(
            &provider,
            &exports,
            &[],
            &BTreeMap::new(),
            [],
            &BTreeMap::new(),
        )
        .unwrap();
        let Resolution::Available(pin) = &own["issue_edit"] else {
            panic!("owner must resolve its service");
        };
        let origin = Origin {
            host: session.scope().host.clone(),
            principal: "owner".into(),
            package: provider.clone(),
        };
        let proposal = Proposal {
            scope: QueryScope {
                host: origin.host.clone(),
                principal: origin.principal.clone(),
                provider: pin.provider.clone(),
                service: pin.name.clone(),
                project: session.scope().project.clone(),
                version: pin.version,
                query: "read".into(),
                arguments: BTreeMap::new(),
            },
            pin: pin.public.clone(),
            command: "edit".into(),
            record: RecordRef {
                id: session.scope().entity.clone(),
                revision: session.base().clone(),
            },
            arguments: BTreeMap::from([
                ("title".into(), json!(title)),
                ("description".into(), json!(description)),
            ]),
        };
        let frozen =
            Frozen::submit(OperationId::new(), &proposal, version.submitted())
                .unwrap();
        let applied = Outcome::Applied {
            resource: Resource {
                provider,
                service: pin.name.clone(),
                project: proposal.scope.project,
                record: RecordRef {
                    id: proposal.record.id,
                    revision: Revision::new("applied"),
                },
            },
        };
        (origin, frozen, applied)
    }

    #[test]
    fn client_saved_frontier_preserves_both_fields_in_all_twelve_delivery_orders()
     {
        let mut cases = 0;
        for returns_to_original in [false, true] {
            let mut left = PersistedClassA::new(ReplicaId::from_bytes([1; 16]));
            let (session, create) = open(&mut left.state, &mut left.hlc);
            let version = FormVersion::capture(&left.state, &session).unwrap();
            let (origin, frozen, applied) =
                freeze(&version, &session, "Title", "Body");
            let mut ops = Operations::default();
            // Restore the exact frozen form from its outbox encoding.
            let frozen = Frozen::decode(frozen.bytes()).unwrap();
            let id = frozen.request().id;
            assert!(ops.submit(origin.clone(), &frozen, None));
            ops.answer(&origin, id, applied);
            let save = ops.confirmed_form_save(&origin, id).unwrap();
            let marker_stamp = left.hlc.tick(30);
            let (_, marker) = left
                .state
                .mark_client_form_saved(&save, left.hlc.replica(), marker_stamp)
                .unwrap();
            assert!(left.state.is_client_form_saved(&session));
            assert!(
                left.state.shared_edit_sessions(session.scope()).is_empty()
            );
            assert_eq!(
                left.state.shared_edit_text(&session, "description"),
                Some("Body")
            );

            let mut right =
                PersistedClassA::new(ReplicaId::from_bytes([2; 16]));
            right.state.join(create.clone());
            let mut peer_edit = ClassAState::new();
            let field = if returns_to_original {
                "description"
            } else {
                "title"
            };
            peer_edit.join(change(
                &mut right.state,
                &session,
                field,
                "Changed",
                &mut right.hlc,
            ));
            if returns_to_original {
                peer_edit.join(change(
                    &mut right.state,
                    &session,
                    field,
                    "Body",
                    &mut right.hlc,
                ));
                assert_eq!(
                    right.state.shared_edit_text(&session, field),
                    Some("Body")
                );
            }
            let right_version =
                FormVersion::capture(&right.state, &session).unwrap();
            for other in session.fields() {
                assert_eq!(
                    version.submitted()[other]
                        == right_version.submitted()[other],
                    other != field
                );
            }

            let deliveries = [create, peer_edit, *marker];
            for order in ORDERS {
                let mut restored =
                    PersistedClassA::new(ReplicaId::from_bytes([3; 16]));
                for step in order {
                    restored.state.join(deliveries[step].clone());
                    let bytes = encode_wire(&restored).unwrap();
                    restored =
                        decode::<PersistedClassA>(&bytes).unwrap().reopened();
                }
                let root = restored.state.root_hash();
                for step in order {
                    restored.state.join(deliveries[step].clone());
                }
                assert_eq!(root, restored.state.root_hash());
                assert!(
                    !restored.state.is_client_form_saved(&session),
                    "order {order:?}, returns to original {returns_to_original}"
                );
                assert_eq!(
                    restored.state.shared_edit_sessions(session.scope()),
                    vec![session.clone()]
                );
                assert_eq!(
                    restored.state.shared_edit_text(&session, "title"),
                    Some(if returns_to_original {
                        "Title"
                    } else {
                        "Changed"
                    }),
                );
                assert_eq!(
                    restored.state.shared_edit_text(&session, "description"),
                    Some("Body")
                );
                cases += 1;
            }
        }
        assert_eq!(cases, 12);
    }

    #[test]
    fn client_saved_frontier_is_display_only_and_cannot_acknowledge_an_operation()
     {
        let mut disk = PersistedClassA::new(ReplicaId::from_bytes([4; 16]));
        let (session, _) = open(&mut disk.state, &mut disk.hlc);
        let version = FormVersion::capture(&disk.state, &session).unwrap();
        let (origin, frozen, applied) =
            freeze(&version, &session, "Title", "Body");
        let id = frozen.request().id;
        let mut ops = Operations::default();
        assert!(ops.submit(origin.clone(), &frozen, None));
        ops.acknowledge(&origin, id);
        assert!(ops.confirmed_form_save(&origin, id).is_none());

        let stamp = disk.hlc.tick(20);
        disk.state.set_ui(
            NAMESPACE,
            marker_key(version.submitted()).unwrap(),
            Some(Value::Bool(true)),
            disk.hlc.replica(),
            stamp,
        );
        assert_eq!(ops.get(id).unwrap().state(), &State::Waiting);
        assert!(ops.confirmed_form_save(&origin, id).is_none());
        ops.answer(&origin, id, Outcome::Denied);
        assert!(ops.confirmed_form_save(&origin, id).is_none());

        let mut second = PersistedClassA::new(ReplicaId::from_bytes([5; 16]));
        let (other_session, other_delta) =
            open(&mut second.state, &mut second.hlc);
        let other_version =
            FormVersion::capture(&second.state, &other_session).unwrap();
        assert_ne!(version.submitted(), other_version.submitted());
        let (other_origin, other, _) =
            freeze(&other_version, &other_session, "Title", "Body");
        let other_id = other.request().id;
        assert!(ops.submit(other_origin.clone(), &other, None));
        let foreign_host = Origin {
            host: "foreign".into(),
            ..other_origin.clone()
        };
        ops.answer(&foreign_host, other_id, applied.clone());
        assert!(ops.confirmed_form_save(&other_origin, other_id).is_none());
        ops.answer(&other_origin, other_id, applied);
        let save = ops.confirmed_form_save(&other_origin, other_id).unwrap();
        disk.state.join(other_delta);
        let stamp = disk.hlc.tick(21);
        disk.state
            .mark_client_form_saved(&save, disk.hlc.replica(), stamp)
            .unwrap();
        assert!(disk.state.is_client_form_saved(&other_session));
        assert!(ops.confirmed_form_save(&origin, id).is_none());

        // A new field epoch with the same text is independently recoverable.
        let key = other_session.field_key("title").unwrap();
        let stamp = disk.hlc.tick(22);
        disk.state.set_ui(
            NAMESPACE,
            key.clone(),
            None,
            disk.hlc.replica(),
            stamp,
        );
        let stamp = disk.hlc.tick(23);
        disk.state.set_ui(
            NAMESPACE,
            key,
            Some(json!("Title")),
            disk.hlc.replica(),
            stamp,
        );
        assert!(!disk.state.is_client_form_saved(&other_session));
        assert_eq!(
            disk.state.shared_edit_text(&other_session, "title"),
            Some("Title")
        );
        assert_eq!(
            disk.state.shared_edit_sessions(other_session.scope()),
            vec![other_session]
        );
    }
}

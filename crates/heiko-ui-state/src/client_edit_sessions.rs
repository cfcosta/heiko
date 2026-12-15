//! Native edit sessions indexed by exact scope in the existing Class A map.

use std::collections::{BTreeMap, BTreeSet};

use base64::{Engine as _, engine::general_purpose::URL_SAFE_NO_PAD};
use heiko_crdt::{
    canonical,
    dot::{Hlc, ReplicaId},
    store::JoinSemilattice,
};
use heiko_ui_client::Revision;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use uuid::Uuid;

use crate::{class_a::ClassAState, client_fields::Scope};

pub const NAMESPACE: &str = "heiko-client-edit-sessions";
const INDEX_VERSION: u8 = 1;

/// An independent native creation has its own ID on every replica.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub struct SessionId(Uuid);

impl std::fmt::Display for SessionId {
    fn fmt(&self, output: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        self.0.fmt(output)
    }
}

impl std::str::FromStr for SessionId {
    type Err = Error;

    fn from_str(value: &str) -> Result<Self, Self::Err> {
        let id = Uuid::parse_str(value).map_err(|_| Error::Invalid)?;
        if id.is_nil() || id.to_string() != value {
            return Err(Error::Invalid);
        }
        Ok(Self(id))
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Session {
    scope: Scope,
    id: SessionId,
    entry: Entry,
}

#[derive(
    Debug,
    Clone,
    PartialEq,
    Eq,
    Serialize,
    Deserialize,
    minicbor::Encode,
    minicbor::Decode,
)]
#[serde(deny_unknown_fields)]
struct Entry {
    #[n(0)]
    base: Revision,
    #[n(1)]
    fields: BTreeSet<String>,
}

impl Entry {
    fn valid(&self) -> bool {
        !self.base.as_str().is_empty()
            && self.base.as_str().len() <= 1024
            && !self.base.as_str().chars().any(char::is_control)
            && !self.fields.is_empty()
            && self
                .fields
                .iter()
                .all(|name| Scope::allows_field_name(name))
    }
}

impl Session {
    pub fn id(&self) -> SessionId {
        self.id
    }

    /// The authorized record revision the draft was originally opened against.
    pub fn base(&self) -> &Revision {
        &self.entry.base
    }

    pub fn scope(&self) -> &Scope {
        &self.scope
    }

    pub fn fields(&self) -> impl Iterator<Item = &str> {
        self.entry.fields.iter().map(String::as_str)
    }

    pub(crate) fn index_key(&self) -> String {
        format!(
            "{}{}",
            index_prefix(&self.scope).expect("native edit session scope"),
            self.id
        )
    }

    /// Mount and edit identity include the existing native entity scope and
    /// this session. The window and layout don't travel in the index.
    pub fn field_scope(&self) -> Scope {
        let mut scope = self.scope.clone();
        scope.edit_session = Some(self.id.to_string());
        scope
    }

    /// Only fields recorded when the editor opened belong to this session.
    pub fn field_key(&self, name: &str) -> Option<String> {
        self.entry.fields.contains(name).then(|| {
            self.field_scope()
                .shared_field(name)
                .shared_storage_key()
                .expect("shared field has a storage key")
        })
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Error {
    Invalid,
}

#[derive(Debug)]
pub enum Open {
    Joined(Session),
    Created {
        session: Session,
        delta: Box<ClassAState>,
    },
    Choose(Vec<Session>),
}

impl ClassAState {
    pub(crate) fn shared_edit_sessions(&self, scope: &Scope) -> Vec<Session> {
        let Ok(prefix) = index_prefix(scope) else {
            return Vec::new();
        };
        self.ui
            .iter()
            .filter_map(|((plugin, key), value)| {
                if plugin != NAMESPACE {
                    return None;
                }
                let id = key.strip_prefix(&prefix)?.parse().ok()?;
                let entry: Entry =
                    serde_json::from_value(value.as_ref()?.clone()).ok()?;
                if !entry.valid() {
                    return None;
                }
                Some(Session {
                    scope: scope.clone(),
                    id,
                    entry,
                })
            })
            .collect()
    }

    /// Joins an explicitly selected session without rewriting its creation
    /// metadata, even if this device knows a different base revision.
    pub fn shared_edit_session(
        &self,
        scope: &Scope,
        id: SessionId,
    ) -> Option<Session> {
        let key = format!("{}{id}", index_prefix(scope).ok()?);
        let entry: Entry =
            serde_json::from_value(self.ui_value(NAMESPACE, &key)??.clone())
                .ok()?;
        entry.valid().then(|| Session {
            scope: scope.clone(),
            id,
            entry,
        })
    }

    /// Joins the sole compatible session. If offline creations meet, let
    /// the native caller offer them all for an explicit selection.
    pub(crate) fn open_shared_edit_session(
        &mut self,
        scope: Scope,
        base: Revision,
        initial: &BTreeMap<String, String>,
        replica: ReplicaId,
        stamp: Hlc,
    ) -> Result<Open, Error> {
        let prefix = index_prefix(&scope)?;
        let entry = Entry {
            base,
            fields: initial.keys().cloned().collect(),
        };
        if !entry.valid() {
            return Err(Error::Invalid);
        }
        let existing = self.shared_edit_sessions(&scope);
        match existing.as_slice() {
            [known] if known.entry == entry => {
                return Ok(Open::Joined(known.clone()));
            }
            [] => {}
            _ => return Ok(Open::Choose(existing)),
        }
        let id = SessionId(Uuid::now_v7());
        let key = format!("{prefix}{id}");
        let mut delta = self.set_ui(
            NAMESPACE,
            key,
            Some(
                serde_json::to_value(&entry)
                    .expect("bounded native session data"),
            ),
            replica,
            stamp,
        );
        let session = Session { scope, id, entry };
        for (name, text) in initial {
            delta.join(self.set_ui(
                NAMESPACE,
                session.field_key(name).expect("initial field was declared"),
                Some(Value::String(text.clone())),
                replica,
                stamp,
            ));
        }
        Ok(Open::Created {
            session,
            delta: Box::new(delta),
        })
    }

    pub fn shared_edit_text<'a>(
        &'a self,
        session: &Session,
        field: &str,
    ) -> Option<&'a str> {
        if self
            .shared_edit_session(&session.scope, session.id)
            .as_ref()
            != Some(session)
        {
            return None;
        }
        self.draft_value(NAMESPACE, &session.field_key(field)?)
            .flatten()
    }

    /// Records committed text under an existing session. An empty string is
    /// still an active draft, so concurrent edits can join its history.
    pub(crate) fn set_shared_edit_text(
        &mut self,
        session: &Session,
        field: &str,
        text: String,
        replica: ReplicaId,
        stamp: Hlc,
    ) -> Option<Self> {
        if self.shared_edit_text(session, field)? == text {
            return None;
        }
        let delta = self.set_ui(
            NAMESPACE,
            session.field_key(field)?,
            Some(Value::String(text)),
            replica,
            stamp,
        );
        (!delta.is_empty()).then_some(delta)
    }

    /// A deliberate cancellation closes this session on every replica.
    /// Removing an editor from a layout never calls this.
    pub(crate) fn cancel_shared_edit_session(
        &mut self,
        session: &Session,
        replica: ReplicaId,
        stamp: Hlc,
    ) -> Option<Self> {
        if self
            .shared_edit_session(&session.scope, session.id)
            .as_ref()
            != Some(session)
        {
            return None;
        }
        let mut delta =
            self.set_ui(NAMESPACE, session.index_key(), None, replica, stamp);
        for field in session.fields() {
            delta.join(self.set_ui(
                NAMESPACE,
                session.field_key(field)?,
                None,
                replica,
                stamp,
            ));
        }
        Some(delta)
    }
}

fn index_prefix(scope: &Scope) -> Result<String, Error> {
    if scope.edit_session.is_some() || !scope.valid() {
        return Err(Error::Invalid);
    }
    let bytes = canonical::encode(&(INDEX_VERSION, scope))
        .map_err(|_| Error::Invalid)?;
    Ok(format!("session/{}/", URL_SAFE_NO_PAD.encode(bytes)))
}

#[cfg(test)]
mod tests {
    use heiko_crdt::dot::HlcClock;
    use heiko_ui_client::RecordId;

    use super::*;
    use crate::{
        class_b::PersistedReplica,
        update::HostUpdate,
        workspace::headless::HeadlessWorkspace,
    };

    fn scope(project: &str) -> Scope {
        Scope {
            host: "paired-host".to_owned(),
            workflow: "issues/edit".to_owned(),
            project: project.to_owned(),
            entity: RecordId::new("is-42"),
            schema: "heiko-issues/v1".to_owned(),
            edit_session: None,
        }
    }

    fn create(
        state: &mut ClassAState,
        clock: &mut HlcClock,
        scope: Scope,
        base: &str,
        title: &str,
        time: u64,
    ) -> (Session, Box<ClassAState>) {
        let stamp = clock.tick(time);
        let Open::Created { session, delta } = state
            .open_shared_edit_session(
                scope,
                Revision::new(base),
                &[
                    ("title".to_owned(), title.to_owned()),
                    ("description".to_owned(), String::new()),
                ]
                .into(),
                clock.replica(),
                stamp,
            )
            .unwrap()
        else {
            panic!("expected an independent native creation");
        };
        (session, delta)
    }

    fn change(
        state: &mut ClassAState,
        clock: &mut HlcClock,
        session: &Session,
        text: &str,
        now: u64,
    ) -> Box<ClassAState> {
        let stamp = clock.tick(now);
        Box::new(
            state
                .set_shared_edit_text(
                    session,
                    "title",
                    text.to_owned(),
                    clock.replica(),
                    stamp,
                )
                .unwrap(),
        )
    }

    #[test]
    fn client_shared_session_concurrent_edits_join_the_same_native_creation() {
        let left_id = ReplicaId::from_bytes([1; 16]);
        let right_id = ReplicaId::from_bytes([2; 16]);
        let mut left_clock = HlcClock::new(left_id);
        let mut right_clock = HlcClock::new(right_id);
        let mut left = ClassAState::new();
        let mut right = HeadlessWorkspace::new(right_id);
        let work = scope("work");
        let (session, creation) = create(
            &mut left,
            &mut left_clock,
            work.clone(),
            "opaque:base:1",
            "base",
            100,
        );
        let _ = right.apply(&HostUpdate::ClassADelta(creation), 101);
        let stamp = right_clock.tick(101);
        let fields = [
            ("title".to_owned(), "changed seed".to_owned()),
            ("description".to_owned(), "another seed".to_owned()),
        ]
        .into();
        let no_write = right.synced.crdt.root_hash();
        let Open::Joined(shared) = right
            .synced
            .crdt
            .open_shared_edit_session(
                work,
                Revision::new("opaque:base:1"),
                &fields,
                right_id,
                stamp,
            )
            .unwrap()
        else {
            panic!(
                "the replicated session must be joined without rewriting it"
            );
        };
        assert_eq!(session, shared);
        assert_eq!(right.synced.crdt.root_hash(), no_write);
        assert_eq!(
            right.synced.crdt.shared_edit_text(&shared, "title"),
            Some("base")
        );
        assert_eq!(
            right.synced.crdt.shared_edit_text(&shared, "description"),
            Some("")
        );
        assert!(shared.field_key("secret").is_none());

        let before =
            change(&mut left, &mut left_clock, &session, "left base", 102);
        let after = change(
            &mut right.synced.crdt,
            &mut right_clock,
            &shared,
            "base right",
            102,
        );
        left.join((*after).clone());
        left.join(*after);
        let _ = right.apply(&HostUpdate::ClassADelta(before.clone()), 103);
        let _ = right.apply(&HostUpdate::ClassADelta(before), 104);
        assert_eq!(
            left.shared_edit_text(&session, "title"),
            Some("left base right")
        );
        assert_eq!(
            right.synced.crdt.shared_edit_text(&shared, "title"),
            Some("left base right")
        );
        assert_eq!(left.root_hash(), right.synced.crdt.root_hash());
    }

    #[test]
    fn client_shared_session_preserves_independent_offline_creations_and_bases_after_restart()
     {
        let left_id = ReplicaId::from_bytes([3; 16]);
        let right_id = ReplicaId::from_bytes([4; 16]);
        let mut left_clock = HlcClock::new(left_id);
        let mut right_clock = HlcClock::new(right_id);
        let mut left = HeadlessWorkspace::new(left_id);
        let mut right = HeadlessWorkspace::new(right_id);
        let work = scope("work");
        let home = scope("home");

        let (a, create_a) = create(
            &mut left.synced.crdt,
            &mut left_clock,
            work.clone(),
            "a-base",
            "",
            100,
        );
        let (b, create_b) = create(
            &mut right.synced.crdt,
            &mut right_clock,
            work.clone(),
            "b-base",
            "",
            500,
        );
        let (foreign, create_foreign) = create(
            &mut left.synced.crdt,
            &mut left_clock,
            home.clone(),
            "a-base",
            "Same issue ID elsewhere",
            101,
        );
        let edit_a = change(
            &mut left.synced.crdt,
            &mut left_clock,
            &a,
            "Alpha recovery",
            102,
        );
        let edit_b = change(
            &mut right.synced.crdt,
            &mut right_clock,
            &b,
            "Beta recovery",
            501,
        );

        for delta in [edit_b.clone(), create_b, edit_b] {
            let _ = left.apply(&HostUpdate::ClassADelta(delta), 502);
        }
        for delta in [create_foreign, edit_a.clone(), create_a, edit_a] {
            let _ = right.apply(&HostUpdate::ClassADelta(delta), 502);
        }
        assert_eq!(left.synced.crdt.root_hash(), right.synced.crdt.root_hash());

        for workspace in [left, right] {
            let dir = tempfile::tempdir().unwrap();
            workspace.persisted_replica().store(dir.path()).unwrap();
            let persisted = PersistedReplica::load(dir.path()).unwrap();
            let mut reopened = HeadlessWorkspace::new(ReplicaId::random());
            reopened.restore_replica(persisted, 900);
            let state = &mut reopened.synced.crdt;
            let candidates = state.shared_edit_sessions(&work);
            assert_eq!(
                candidates.len(),
                2,
                "both independent opens must be offered"
            );
            assert!(candidates.contains(&a) && candidates.contains(&b));
            assert_eq!(
                state.shared_edit_sessions(&home),
                std::slice::from_ref(&foreign)
            );
            assert!(state.shared_edit_session(&work, foreign.id()).is_none());
            assert!(state.shared_edit_session(&home, a.id()).is_none());
            for (session, base, text) in [
                (&a, "a-base", "Alpha recovery"),
                (&b, "b-base", "Beta recovery"),
            ] {
                let selected =
                    state.shared_edit_session(&work, session.id()).unwrap();
                assert_eq!(selected.base().as_str(), base);
                assert_eq!(
                    state.shared_edit_text(&selected, "title"),
                    Some(text)
                );
            }

            let unchanged = state.root_hash();
            let stale = left_clock.tick(105);
            let Open::Choose(choices) = state
                .open_shared_edit_session(
                    work.clone(),
                    Revision::new("a-base"),
                    &[("title".to_owned(), "discarded seed".to_owned())].into(),
                    left_id,
                    stale,
                )
                .unwrap()
            else {
                panic!(
                    "a returning older device must explicitly choose between sessions"
                );
            };
            assert_eq!(choices, candidates);
            assert_eq!(state.root_hash(), unchanged);
            assert_eq!(
                state.shared_edit_text(&b, "title"),
                Some("Beta recovery")
            );
            let mut plugin_ui = heiko_ui_plugin::UiState::default();
            state.project_ui(&mut plugin_ui);
            assert_eq!(plugin_ui, heiko_ui_plugin::UiState::default());
        }
    }
}

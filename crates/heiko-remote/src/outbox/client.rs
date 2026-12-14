//! Client operations and their uplink frames share one durable snapshot.

use std::collections::BTreeSet;

use heiko_crdt::dot::{Dot, ReplicaId};
use heiko_ui_client::{
    PackageId,
    RecordRef,
    operation::{Frozen, OperationId, Outcome, Status, SubmittedFields},
    remote::ClientRequest,
};
use serde::{Deserialize, Serialize};

use super::{FORMAT_VERSION, Outbox, Payload};
use crate::{Credentials, wire::ClientServices};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ClientScope {
    pub host: ReplicaId,
    pub pairing: String,
}

impl From<&Credentials> for ClientScope {
    fn from(credentials: &Credentials) -> Self {
        Self {
            host: credentials.host_id,
            pairing: credentials.device.clone(),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum QueueClientError {
    #[error("the operation belongs to another pairing")]
    WrongScope,
    #[error("this operation ID already has a different payload")]
    ChangedPayload,
    #[error("this operation was discarded")]
    Discarded,
    #[error("an operation could not be encoded")]
    Encoding,
    #[error("the outbox has no unused delivery number")]
    CounterExhausted,
}

#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PendingClientOperation {
    pub(super) dot: Dot,
    pub(super) delivery_confirmed: bool,
    pub id: OperationId,
    pub package: PackageId,
    pub project: String,
    pub target: RecordRef,
    pub submitted: SubmittedFields,
    pub outcome: Option<Status>,
    #[serde(default)]
    consumption_confirmed: bool,
    body: Payload,
}

impl std::fmt::Debug for PendingClientOperation {
    fn fmt(&self, output: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        output
            .debug_struct("PendingClientOperation")
            .field("id", &self.id)
            .field("dot", &self.dot)
            .field("delivery_confirmed", &self.delivery_confirmed)
            .finish_non_exhaustive()
    }
}

impl PendingClientOperation {
    pub fn dot(&self) -> Dot {
        self.dot
    }

    pub fn delivery_confirmed(&self) -> bool {
        self.delivery_confirmed
    }

    /// Bytes to retransmit for this exact command.
    pub fn payload(&self) -> &Payload {
        &self.body
    }

    pub fn frozen(&self) -> Option<Frozen> {
        let ClientRequest::Command { frozen, .. } = self.body.decode().ok()?
        else {
            return None;
        };
        Frozen::decode(&frozen).ok()
    }

    pub fn consumption_confirmed(&self) -> bool {
        self.consumption_confirmed
    }

    pub fn outcome_to_confirm(&self) -> Option<&Status> {
        self.outcome.as_ref().filter(|status| {
            !self.consumption_confirmed
                && matches!(status, Status::Terminal { .. })
        })
    }
}

impl Outbox {
    /// Reconnection preserves operations for the same pairing. A replacement
    /// pairing cannot send or look up work belonging to its predecessor.
    pub fn bind_client_scope(&mut self, scope: &ClientScope) -> bool {
        let changed_host = self.bind_host(scope.host);
        let replaced_pairing = self
            .target_pairing
            .as_ref()
            .is_some_and(|old| old != &scope.pairing);
        if replaced_pairing {
            self.clear_client_scope();
        }
        self.target_pairing = Some(scope.pairing.clone());
        changed_host || replaced_pairing
    }

    pub fn client_scope(&self) -> Option<ClientScope> {
        Some(ClientScope {
            host: self.target_host?,
            pairing: self.target_pairing.clone()?,
        })
    }

    pub fn clear_client_scope(&mut self) -> bool {
        self.target_pairing = None;
        let changed = self.client_services_version.take().is_some()
            || !self.client_operations.is_empty()
            || !self.discarded_client_operations.is_empty();
        self.client_operations.clear();
        self.discarded_client_operations.clear();
        changed
    }

    /// Records the last capability negotiated for this pairing for offline use.
    pub fn note_client_services(
        &mut self,
        scope: &ClientScope,
        services: Option<ClientServices>,
    ) -> bool {
        let version = services.map(|ClientServices::V1| 1);
        if !self.matches_client_scope(scope)
            || self.client_services_version == version
        {
            return false;
        }
        self.client_services_version = version;
        true
    }

    pub fn known_client_services(
        &self,
        scope: &ClientScope,
    ) -> Option<ClientServices> {
        (self.matches_client_scope(scope)
            && self.client_services_version == Some(1))
        .then_some(ClientServices::V1)
    }

    pub fn is_client_delivery(&self, id: u64) -> bool {
        self.client_operations.contains_key(&id)
    }

    pub fn discard_client_delivery(
        &mut self,
        scope: &ClientScope,
        delivery: u64,
    ) -> Option<OperationId> {
        if !self.matches_client_scope(scope) {
            return None;
        }
        let record = self.client_operations.remove(&delivery)?;
        self.discarded_client_operations.insert(record.id);
        Some(record.id)
    }

    pub fn client_operations<'a>(
        &'a self,
        scope: &ClientScope,
    ) -> impl Iterator<Item = &'a PendingClientOperation> + Clone + 'a {
        let matches = self.matches_client_scope(scope);
        self.client_operations.values().filter(move |_| matches)
    }

    fn matches_client_scope(&self, scope: &ClientScope) -> bool {
        self.target_host == Some(scope.host)
            && self.target_pairing.as_deref() == Some(scope.pairing.as_str())
    }

    /// Creates a delivery and its protected pending record together.
    /// Repeating an identical operation returns its original delivery dot.
    pub fn push_client(
        &mut self,
        scope: &ClientScope,
        package: PackageId,
        operation: &Frozen,
    ) -> Result<Dot, QueueClientError> {
        if !self.matches_client_scope(scope) || scope.pairing.is_empty() {
            return Err(QueueClientError::WrongScope);
        }
        let request = operation.request();
        if self.discarded_client_operations.contains(&request.id) {
            return Err(QueueClientError::Discarded);
        }
        let body = Payload::encode_wire(&ClientRequest::Command {
            package: package.clone(),
            frozen: operation.bytes().to_vec(),
        })
        .map_err(|_| QueueClientError::Encoding)?;
        if let Some(existing) = self
            .client_operations
            .values()
            .find(|pending| pending.id == request.id)
        {
            return if existing.body == body {
                Ok(existing.dot)
            } else {
                Err(QueueClientError::ChangedPayload)
            };
        }
        let delivery = self
            .last
            .checked_add(1)
            .ok_or(QueueClientError::CounterExhausted)?;
        let dot = Dot::new(self.replica, delivery);
        self.client_operations.insert(
            delivery,
            PendingClientOperation {
                dot,
                id: request.id,
                package,
                project: request.project.clone(),
                target: request.target.clone(),
                submitted: request.submitted.clone(),
                delivery_confirmed: false,
                outcome: None,
                consumption_confirmed: false,
                body,
            },
        );
        self.last = delivery;
        Ok(dot)
    }

    fn scoped_operation_mut(
        &mut self,
        scope: &ClientScope,
        id: OperationId,
    ) -> Option<&mut PendingClientOperation> {
        if !self.matches_client_scope(scope) {
            return None;
        }
        self.client_operations
            .values_mut()
            .find(|entry| entry.id == id)
    }

    /// Saves a scoped status independently of transport acknowledgement.
    pub fn record_client_outcome(
        &mut self,
        scope: &ClientScope,
        id: OperationId,
        outcome: Status,
    ) -> bool {
        if !is_review_or_terminal(&outcome) {
            return false;
        }
        let Some(record) = self.scoped_operation_mut(scope, id) else {
            return false;
        };
        if !record.delivery_confirmed
            || record.outcome.as_ref() == Some(&outcome)
            || matches!(record.outcome, Some(Status::Terminal { .. }))
        {
            return false;
        }
        record.outcome = Some(outcome);
        true
    }

    pub fn confirm_client_consumption(
        &mut self,
        scope: &ClientScope,
        id: OperationId,
    ) -> bool {
        let Some(record) = self.scoped_operation_mut(scope, id) else {
            return false;
        };
        if record.outcome_to_confirm().is_none() {
            return false;
        }
        record.consumption_confirmed = true;
        true
    }

    pub(super) fn validate(&self) -> Result<(), &'static str> {
        if self.version != FORMAT_VERSION {
            return Err("unsupported outbox format");
        }
        let mut previous = 0;
        for (id, _) in &self.pending {
            if *id <= previous
                || *id > self.last
                || self.client_operations.contains_key(id)
            {
                return Err("inconsistent delivery number");
            }
            previous = *id;
        }
        if self.client_operations.is_empty()
            && self.discarded_client_operations.is_empty()
        {
            return Ok(());
        }
        if !self
            .client_scope()
            .is_some_and(|scope| !scope.pairing.is_empty())
        {
            return Err("client deliveries have no pairing");
        }
        let mut operations = BTreeSet::new();
        for (delivery, record) in &self.client_operations {
            if *delivery == 0
                || *delivery > self.last
                || record.dot != Dot::new(self.replica, *delivery)
                || !operations.insert(record.id)
                || self.discarded_client_operations.contains(&record.id)
                || (record.consumption_confirmed
                    && !matches!(record.outcome, Some(Status::Terminal { .. })))
                || record.outcome.as_ref().is_some_and(|outcome| {
                    !record.delivery_confirmed
                        || !is_review_or_terminal(outcome)
                })
            {
                return Err("inconsistent protected operation");
            }
            let Ok(ClientRequest::Command { package, frozen }) =
                record.body.decode::<ClientRequest>()
            else {
                return Err("invalid protected command");
            };
            let Ok(operation) = Frozen::decode(&frozen) else {
                return Err("invalid frozen request");
            };
            let request = operation.request();
            if operation.bytes() != frozen
                || package != record.package
                || request.id != record.id
                || request.project != record.project
                || request.target != record.target
                || request.submitted != record.submitted
            {
                return Err("protected metadata does not match its request");
            }
        }
        Ok(())
    }
}

fn is_review_or_terminal(status: &Status) -> bool {
    match status {
        Status::Pending => false,
        Status::NeedsReview => true,
        Status::Terminal { version, outcome } => {
            *version == 1 && *outcome != Outcome::Accepted
        }
    }
}

#[cfg(test)]
mod tests {
    use std::{collections::BTreeMap, fs};

    use heiko_ui_client::{
        RecordId,
        Revision,
        activation::Proposal,
        contract::ServiceContract,
        imports::ServiceImport,
        read::QueryScope,
        resolve::{PublishedService, Resolution, resolve},
    };

    use super::*;
    use crate::{outbox::OUTBOX_FILE, wire::Up};

    // v1 before the client extension. Delivery 41 contains the legacy
    // string "legacy", held for host 05… and replica 09….
    const LEGACY: &str = concat!(
        "a5",
        "646c6173741829",
        "6770656e64696e678182182947666c6567616379",
        "677265706c6963615009090909090909090909090909090909",
        "6776657273696f6e01",
        "6b7461726765745f686f73745005050505050505050505050505050505",
    );

    fn standalone_operation(package: &PackageId) -> Frozen {
        let service = ServiceContract::parse_json(
            r#"{"tasks":{"version":1,"scope":"project","row":{"done":"boolean"},"queries":{"list":{"returns":"rows","limit":10}},"commands":{"finish":{"target":"row","returns":"row"}}}}"#,
        ).unwrap();
        let schema = service.0["tasks"].clone();
        let public = PublishedService {
            provider: PackageId::new("tracker"),
            name: "tracker.tasks".to_owned(),
            schema,
        };
        let import = ServiceImport {
            service: public.name.clone(),
            version: public.schema.version,
            queries: ["list".to_owned()].into(),
            commands: ["finish".to_owned()].into(),
            optional: false,
        };
        let resolved = resolve(
            package,
            &[],
            &[public],
            &BTreeMap::new(),
            [("tasks".to_owned(), import)],
            &BTreeMap::new(),
        )
        .unwrap();
        let Resolution::Available(pin) = &resolved["tasks"] else {
            panic!("expected the task import");
        };
        let proposed = Proposal {
            scope: QueryScope {
                host: "desk".to_owned(),
                principal: "paired".to_owned(),
                project: "garden".to_owned(),
                provider: pin.provider.clone(),
                service: pin.name.clone(),
                version: pin.version,
                query: "list".to_owned(),
                arguments: BTreeMap::new(),
            },
            pin: pin.public.clone(),
            command: "finish".to_owned(),
            record: RecordRef {
                id: RecordId::new("invoice"),
                revision: Revision::new("9007199254740993"),
            },
            arguments: BTreeMap::new(),
        };
        Frozen::submit(
            OperationId::new(),
            &proposed,
            &[("done".to_owned(), Revision::new("9007199254740995"))].into(),
        )
        .unwrap()
    }

    fn start(
        dir: &std::path::Path,
    ) -> (Outbox, ClientScope, PackageId, Frozen) {
        let original = hex::decode(LEGACY).unwrap();
        fs::write(dir.join(OUTBOX_FILE), &original).unwrap();
        let mut outbox = Outbox::load_existing(dir).unwrap();
        outbox.store(dir).unwrap();
        assert_eq!(fs::read(dir.join(OUTBOX_FILE)).unwrap(), original);
        assert_eq!(outbox.replica(), ReplicaId::from_bytes([9; 16]));
        assert_eq!(
            outbox.pending().collect::<Vec<_>>(),
            [Up::Up {
                id: 41,
                body: Payload::encode_wire("legacy").unwrap()
            }],
        );
        let scope = ClientScope {
            host: ReplicaId::from_bytes([5; 16]),
            pairing: "phone-pairing".to_owned(),
        };
        assert!(!outbox.bind_client_scope(&scope));
        let package = PackageId::new("checklist");
        let frozen = standalone_operation(&package);
        (outbox, scope, package, frozen)
    }

    #[test]
    fn client_phone_pending_store_keeps_the_frozen_request_after_delivery_ack()
    {
        let directory = tempfile::tempdir().unwrap();
        let root = directory.path();
        let (mut outbox, scope, package, frozen) = start(root);
        let dot = outbox
            .push_client(&scope, package.clone(), &frozen)
            .unwrap();
        assert_eq!(dot, Dot::new(ReplicaId::from_bytes([9; 16]), 42));
        assert_eq!(
            outbox.push_client(&scope, package.clone(), &frozen),
            Ok(dot)
        );
        assert_eq!(
            outbox.push_client(&scope, PackageId::new("other-layout"), &frozen),
            Err(QueueClientError::ChangedPayload),
        );
        let wire = outbox.pending().nth(1).unwrap();
        outbox.store(root).unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            assert_eq!(
                fs::metadata(root.join(OUTBOX_FILE))
                    .unwrap()
                    .permissions()
                    .mode()
                    & 0o777,
                0o600
            );
        }

        let mut loaded = Outbox::load_existing(root).unwrap();
        assert_eq!(loaded.pending().nth(1), Some(wire.clone()));
        let scoped = loaded.client_operations(&scope).next().unwrap();
        assert_eq!(scoped.id, frozen.request().id);
        assert_eq!(scoped.target.revision.as_str(), "9007199254740993");
        assert_eq!(scoped.submitted["done"].as_str(), "9007199254740995");
        assert_eq!(scoped.payload(), wire.body());
        assert_eq!(wire.id(), Some(dot.counter));
        assert_eq!(
            scoped.payload().decode::<ClientRequest>().unwrap(),
            ClientRequest::Command {
                package,
                frozen: frozen.bytes().to_vec()
            },
        );
        assert!(!loaded.record_client_outcome(
            &scope,
            scoped.id,
            Status::NeedsReview
        ));

        loaded.taken(dot.counter);
        loaded.store(root).unwrap();
        let mut after_ack = Outbox::load_existing(root).unwrap();
        assert!(after_ack.is_empty());
        assert_eq!(after_ack.len(), 0);
        let pending = after_ack.client_operations(&scope).next().unwrap();
        assert_eq!(pending.dot(), dot);
        assert!(pending.delivery_confirmed());
        assert!(pending.outcome.is_none());
        assert_eq!(pending.payload(), wire.body());
        let terminal = Status::Terminal {
            version: 1,
            outcome: Outcome::Denied,
        };
        assert!(after_ack.record_client_outcome(
            &scope,
            frozen.request().id,
            terminal.clone()
        ));
        assert!(!after_ack.record_client_outcome(
            &scope,
            frozen.request().id,
            terminal.clone()
        ));
        assert!(!after_ack.record_client_outcome(
            &scope,
            frozen.request().id,
            Status::NeedsReview
        ));
        after_ack.store(root).unwrap();
        let after = Outbox::load_existing(root).unwrap();
        assert_eq!(
            after.client_operations(&scope).next().unwrap().outcome,
            Some(terminal)
        );
    }

    #[test]
    fn client_phone_pending_store_is_atomic_across_staging_failure_and_scope_changes()
     {
        let directory = tempfile::tempdir().unwrap();
        let root = directory.path();
        let (mut outbox, scope, package, frozen) = start(root);
        let dot = outbox
            .push_client(&scope, package.clone(), &frozen)
            .unwrap();
        let later = outbox.push(Payload::encode_wire("later legacy").unwrap());
        assert_eq!(
            outbox
                .pending()
                .map(|u| u.id().unwrap())
                .collect::<Vec<_>>(),
            [41, 42, 43]
        );
        outbox.store(root).unwrap();
        let before = fs::read(root.join(OUTBOX_FILE)).unwrap();
        let mut staged = outbox.clone();
        let mut host = heiko_crdt::dot::DotContext::default();
        host.insert(dot);
        staged.acknowledge(&host);
        let after = heiko_crdt::canonical::encode(&staged).unwrap();
        let truncated = heiko_ai::files::write_private_temp(
            &root.join(OUTBOX_FILE),
            &after[..after.len() / 2],
        )
        .unwrap();
        assert!(truncated.is_file());
        assert_eq!(fs::read(root.join(OUTBOX_FILE)).unwrap(), before);
        assert_eq!(Outbox::load_existing(root), Some(outbox.clone()));
        let unavailable = root.join("a-file");
        fs::write(&unavailable, b"no directory").unwrap();
        assert!(staged.store(&unavailable).is_err());
        assert_eq!(fs::read(root.join(OUTBOX_FILE)).unwrap(), before);
        staged.store(root).unwrap();
        assert_eq!(fs::read(root.join(OUTBOX_FILE)).unwrap(), after);
        let mut stable = Outbox::load_existing(root).unwrap();
        assert_eq!(stable.pending().last(), Some(later.clone()));
        assert!(
            stable
                .client_operations(&scope)
                .next()
                .unwrap()
                .delivery_confirmed()
        );

        let changed_pair = ClientScope {
            host: scope.host,
            pairing: "new-pair".to_owned(),
        };
        assert_eq!(stable.client_operations(&changed_pair).count(), 0);
        assert_eq!(
            stable.push_client(&changed_pair, package.clone(), &frozen),
            Err(QueueClientError::WrongScope)
        );
        assert!(stable.bind_client_scope(&changed_pair));
        assert_eq!(stable.client_operations(&scope).count(), 0);
        assert_eq!(stable.pending().last(), Some(later));
        let new_dot =
            stable.push_client(&changed_pair, package, &frozen).unwrap();
        let other_host = ClientScope {
            host: ReplicaId::from_bytes([7; 16]),
            pairing: "new-pair".to_owned(),
        };
        assert!(stable.bind_client_scope(&other_host));
        stable.store(root).unwrap();
        let mut restored = Outbox::load_existing(root).unwrap();
        assert!(restored.is_empty());
        assert_eq!(restored.client_operations(&changed_pair).count(), 0);
        assert_eq!(restored.client_operations(&other_host).count(), 0);
        assert_eq!(restored.replica(), dot.replica);
        assert_eq!(
            restored.push(Payload::encode_wire("fresh").unwrap()).id(),
            Some(new_dot.counter + 1)
        );
    }
}

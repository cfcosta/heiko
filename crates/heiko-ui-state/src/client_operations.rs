//! Reconciles a private command result with the view that can display it.

use std::collections::{BTreeMap, VecDeque};

use heiko_ui_client::{
    PackageId,
    RecordId,
    Revision,
    binding::MountId,
    operation::{Frozen, OperationId, Outcome, Resource, SubmittedFields},
};
use heiko_ui_plugin::client_services::Origin;

const OBSERVATION_LIMIT: usize = 16;

/// The authoritative row, including its provider and project namespace.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Target {
    pub provider: PackageId,
    pub service: String,
    pub project: String,
    pub record: RecordId,
}

impl Target {
    fn matches(&self, resource: &Resource) -> bool {
        self.provider == resource.provider
            && self.service == resource.service
            && self.project == resource.project
            && self.record == resource.record.id
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Submission {
    pub origin: Origin,
    pub target: Target,
    pub pin: String,
    pub base: Revision,
    pub submitted: SubmittedFields,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Rejection {
    Invalid,
    Denied,
    Unsupported,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum State {
    Queued,
    Waiting,
    AppliedAwaitingRefresh(Resource),
    Complete(Resource),
    Rejected(Rejection),
    Conflict(Option<Resource>),
    NeedsReview,
}

/// Native view of a pending change. The submission and payload stay in the outbox.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Notice {
    pub id: OperationId,
    pub delivery: u64,
    pub target: Target,
    pub state: State,
}

impl State {
    fn unsettled(&self) -> bool {
        matches!(self, Self::Queued | Self::Waiting)
    }

    fn completion(&self) -> bool {
        matches!(
            self,
            Self::Complete(_)
                | Self::Rejected(_)
                | Self::Conflict(_)
                | Self::NeedsReview
        )
    }
}

/// An observation from the native read path. Revisions are opaque equality
/// tokens. A read started after confirming a commit can supply that exact
/// operation as causal evidence even if a later write has replaced its revision.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Observation {
    pub origin: Origin,
    pub target: Target,
    pub revision: Option<Revision>,
    pub verified_after: Option<OperationId>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Notification {
    pub id: OperationId,
    pub initiator: MountId,
    pub state: State,
}

#[derive(Clone)]
pub struct Pending {
    pub submission: Submission,
    state: State,
    initiator: Option<MountId>,
    recent: VecDeque<Revision>,
    verified: bool,
}

impl Pending {
    pub fn state(&self) -> &State {
        &self.state
    }

    fn reconcile(&mut self, id: OperationId) -> Option<Notification> {
        if let State::AppliedAwaitingRefresh(resource) = &self.state
            && (self.verified
                || self.recent.contains(&resource.record.revision))
        {
            self.state = State::Complete(resource.clone());
        }
        if !self.state.completion() {
            return None;
        }
        self.recent.clear();
        self.initiator.take().map(|initiator| Notification {
            id,
            initiator,
            state: self.state.clone(),
        })
    }

    fn observe(
        &mut self,
        id: OperationId,
        observation: &Observation,
    ) -> Option<Notification> {
        if self.state.completion() {
            return None;
        }
        self.verified |= observation.verified_after == Some(id);
        if let Some(revision) = &observation.revision
            && !self.recent.contains(revision)
        {
            if self.recent.len() == OBSERVATION_LIMIT {
                self.recent.pop_front();
            }
            self.recent.push_back(revision.clone());
        }
        self.reconcile(id)
    }
}

#[derive(Clone, Default)]
pub struct Operations {
    pending: BTreeMap<OperationId, Pending>,
}

impl Operations {
    pub fn discard(&mut self, id: OperationId) {
        self.pending.remove(&id);
    }

    pub fn states(&self) -> impl Iterator<Item = (OperationId, &Pending)> {
        self.pending.iter().map(|(id, state)| (*id, state))
    }

    /// Remembers the original form frontier and scope. Re-delivery must not
    /// overwrite an existing ID's submission or attach a new initiator.
    pub fn submit(
        &mut self,
        origin: Origin,
        frozen: &Frozen,
        initiator: Option<MountId>,
    ) -> bool {
        let request = frozen.request();
        let std::collections::btree_map::Entry::Vacant(entry) =
            self.pending.entry(request.id)
        else {
            return false;
        };
        entry.insert(Pending {
            submission: Submission {
                origin,
                target: Target {
                    provider: request.pin.provider.clone(),
                    service: request.pin.name.clone(),
                    project: request.project.clone(),
                    record: request.target.id.clone(),
                },
                pin: request.pin.fingerprint.clone(),
                base: request.target.revision.clone(),
                submitted: request.submitted.clone(),
            },
            state: State::Queued,
            initiator,
            recent: VecDeque::new(),
            verified: false,
        });
        true
    }

    pub fn get(&self, id: OperationId) -> Option<&Pending> {
        self.pending.get(&id)
    }

    pub fn acknowledge(&mut self, origin: &Origin, id: OperationId) {
        if let Some(entry) = self.pending.get_mut(&id)
            && entry.submission.origin == *origin
            && entry.state == State::Queued
        {
            entry.state = State::Waiting;
        }
    }

    pub fn answer(
        &mut self,
        origin: &Origin,
        id: OperationId,
        outcome: Outcome,
    ) -> Option<Notification> {
        self.apply_outcome(origin, id, outcome, false)
    }

    pub(crate) fn review(
        &mut self,
        origin: &Origin,
        id: OperationId,
        outcome: Outcome,
    ) -> Option<Notification> {
        self.apply_outcome(origin, id, outcome, true)
    }

    fn apply_outcome(
        &mut self,
        origin: &Origin,
        id: OperationId,
        outcome: Outcome,
        reviewed: bool,
    ) -> Option<Notification> {
        let entry = self.pending.get_mut(&id)?;
        if entry.submission.origin != *origin
            || !(entry.state.unsettled()
                || (reviewed && entry.state == State::NeedsReview))
        {
            return None;
        }
        entry.state = match outcome {
            Outcome::Accepted if entry.state.unsettled() => State::Waiting,
            Outcome::Applied { resource }
                if entry.submission.target.matches(&resource)
                    && resource.record.revision != entry.submission.base =>
            {
                State::AppliedAwaitingRefresh(resource)
            }
            Outcome::Invalid => State::Rejected(Rejection::Invalid),
            Outcome::Denied => State::Rejected(Rejection::Denied),
            Outcome::Unsupported => State::Rejected(Rejection::Unsupported),
            Outcome::Conflict { current }
                if current.as_ref().is_none_or(|resource| {
                    entry.submission.target.matches(resource)
                }) =>
            {
                State::Conflict(current)
            }
            Outcome::NeedsReview => State::NeedsReview,
            _ => return None,
        };
        entry.reconcile(id)
    }

    pub fn observe(&mut self, observation: &Observation) -> Vec<Notification> {
        self.pending
            .iter_mut()
            .filter_map(|(id, entry)| {
                if entry.submission.origin == observation.origin
                    && entry.submission.target == observation.target
                {
                    entry.observe(*id, observation)
                } else {
                    None
                }
            })
            .collect()
    }

    /// Cancelling the form cannot recall submitted work. Its receipt remains
    /// available, while the cancelled instance stops receiving notifications.
    pub fn detach(&mut self, id: OperationId, initiator: MountId) {
        if let Some(entry) = self.pending.get_mut(&id)
            && entry.initiator == Some(initiator)
        {
            entry.initiator = None;
        }
    }

    pub fn unmount(&mut self, initiator: MountId) {
        for entry in self.pending.values_mut() {
            if entry.initiator == Some(initiator) {
                entry.initiator = None;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use hegel::{TestCase, generators as gs};
    use heiko_ui_client::{
        ContributionId,
        RecordRef,
        activation::Proposal,
        binding::{Owner, Registry},
        contract::ServiceContract,
        imports::ServiceImport,
        read::QueryScope,
        resolve::{PublishedService, Resolution, resolve},
    };

    use super::*;

    struct Fixture {
        origin: Origin,
        operation: Frozen,
        target: Target,
        mount: MountId,
        applied: Resource,
    }

    impl Fixture {
        fn id(&self) -> OperationId {
            self.operation.request().id
        }

        fn observation(
            &self,
            revision: &str,
            verified_after: Option<OperationId>,
        ) -> Observation {
            Observation {
                origin: self.origin.clone(),
                target: self.target.clone(),
                revision: Some(Revision::new(revision)),
                verified_after,
            }
        }

        fn applied(&self) -> Outcome {
            Outcome::Applied {
                resource: self.applied.clone(),
            }
        }
    }

    fn fixture(project: &str) -> Fixture {
        let contract = ServiceContract::parse_json(
            r#"{"tasks":{"version":1,"scope":"project","row":{},"commands":{"finish":{"target":"row","returns":"row"}}}}"#,
        ).unwrap();
        let schema = contract.0["tasks"].clone();
        let name = "tracker.tasks".to_owned();
        let provider = PackageId::new("tracker");
        let origin = Origin {
            host: "desk".to_owned(),
            principal: "owner".to_owned(),
            package: PackageId::new("layout"),
        };
        let resolutions = resolve(
            &origin.package,
            &[],
            &[PublishedService {
                provider: provider.clone(),
                name: name.clone(),
                schema: schema.clone(),
            }],
            &BTreeMap::new(),
            [(
                "tasks".to_owned(),
                ServiceImport {
                    service: name.clone(),
                    version: schema.version,
                    queries: [].into(),
                    commands: ["finish".to_owned()].into(),
                    optional: false,
                },
            )],
            &BTreeMap::new(),
        )
        .unwrap();
        let Resolution::Available(service) = &resolutions["tasks"] else {
            panic!("resolved fixture")
        };
        let record = RecordId::new("shared-record-id");
        let proposal = Proposal {
            scope: QueryScope {
                host: origin.host.clone(),
                principal: origin.principal.clone(),
                provider: provider.clone(),
                service: name.clone(),
                project: project.to_owned(),
                version: schema.version,
                query: "list".to_owned(),
                arguments: BTreeMap::new(),
            },
            pin: service.public.clone(),
            command: "finish".to_owned(),
            record: RecordRef {
                id: record.clone(),
                revision: Revision::new("z-base"),
            },
            arguments: BTreeMap::new(),
        };
        let operation = Frozen::submit(
            OperationId::new(),
            &proposal,
            &SubmittedFields::from([(
                "note".to_owned(),
                Revision::new("9007199254740993"),
            )]),
        )
        .unwrap();
        let mount = Registry::<()>::default()
            .mount(Owner {
                window: 1,
                surface: "checklist".to_owned(),
                package: origin.package.clone(),
                contribution: ContributionId::new("page"),
                project: Some(project.to_owned()),
            })
            .unwrap();
        let target = Target {
            provider: provider.clone(),
            service: name.clone(),
            project: project.to_owned(),
            record: record.clone(),
        };
        let applied = Resource {
            provider,
            service: name,
            project: project.to_owned(),
            record: RecordRef {
                id: record,
                revision: Revision::new("a-applied"),
            },
        };
        Fixture {
            origin,
            operation,
            target,
            mount,
            applied,
        }
    }

    #[test]
    fn client_result_machine_acks_are_not_success_and_later_verified_reads_complete()
     {
        let f = fixture("garden");
        let mut machine = Operations::default();
        assert!(machine.submit(f.origin.clone(), &f.operation, Some(f.mount)));
        assert!(!machine.submit(f.origin.clone(), &f.operation, None));
        machine.acknowledge(&f.origin, f.id());
        assert_eq!(machine.get(f.id()).unwrap().state(), &State::Waiting);
        let submitted = &machine.get(f.id()).unwrap().submission.submitted;
        assert_eq!(submitted["note"].as_str(), "9007199254740993");
        assert!(machine.answer(&f.origin, f.id(), f.applied()).is_none());
        assert_eq!(
            machine.get(f.id()).unwrap().state(),
            &State::AppliedAwaitingRefresh(f.applied.clone())
        );
        assert!(
            machine
                .observe(&f.observation("r-different", None))
                .is_empty()
        );
        assert!(
            machine
                .observe(
                    &f.observation("r-different", Some(OperationId::new()))
                )
                .is_empty()
        );

        let proof = f.observation("r-different", Some(f.id()));
        assert_eq!(
            machine.observe(&proof),
            [Notification {
                id: f.id(),
                initiator: f.mount,
                state: State::Complete(f.applied.clone()),
            }]
        );
        assert!(machine.observe(&proof).is_empty());
        assert!(machine.answer(&f.origin, f.id(), Outcome::Denied).is_none());
        assert_eq!(
            machine.get(f.id()).unwrap().state(),
            &State::Complete(f.applied)
        );
    }

    #[test]
    fn client_result_machine_keeps_detached_status_and_uses_observed_revisions()
    {
        let f = fixture("garden");
        let other = fixture("office");
        let mut machine = Operations::default();
        for original in [&f, &other] {
            machine.submit(
                original.origin.clone(),
                &original.operation,
                Some(original.mount),
            );
        }
        machine.detach(f.id(), other.mount);
        let observed = f.observation("a-applied", None);
        assert!(machine.observe(&observed).is_empty());
        assert_eq!(
            machine.answer(&f.origin, f.id(), f.applied()),
            Some(Notification {
                id: f.id(),
                initiator: f.mount,
                state: State::Complete(f.applied.clone()),
            })
        );
        machine.unmount(other.mount);
        assert!(
            machine
                .answer(&other.origin, other.id(), other.applied())
                .is_none()
        );
        assert_eq!(
            machine.get(other.id()).unwrap().state(),
            &State::AppliedAwaitingRefresh(other.applied.clone())
        );
        assert!(
            machine
                .observe(&other.observation("a-applied", None))
                .is_empty()
        );
        assert_eq!(
            machine.get(other.id()).unwrap().state(),
            &State::Complete(other.applied)
        );
    }

    /// Computes an operation's state from its trace prefix without using the
    /// implementation's transitions or retaining any reducer state.
    fn oracle(
        actions: &[(usize, u8)],
        selected: usize,
        fixture: &Fixture,
    ) -> (State, bool) {
        let actions: Vec<_> = actions
            .iter()
            .filter_map(|&(index, event)| (index == selected).then_some(event))
            .collect();
        let terminal = actions
            .iter()
            .position(|&event| matches!(event, 1 | 2 | 3 | 4));
        let Some(terminal) = terminal else {
            let state = if actions.contains(&0) {
                State::Waiting
            } else {
                State::Queued
            };
            return (state, false);
        };
        let seen = actions.iter().position(|&event| matches!(event, 5 | 6));
        let (state, completion) = match actions[terminal] {
            1 => match seen {
                Some(snapshot) => (
                    State::Complete(fixture.applied.clone()),
                    terminal.max(snapshot),
                ),
                None => {
                    return (
                        State::AppliedAwaitingRefresh(fixture.applied.clone()),
                        false,
                    );
                }
            },
            2 => (State::Rejected(Rejection::Denied), terminal),
            3 => (State::Conflict(None), terminal),
            4 => (State::NeedsReview, terminal),
            _ => unreachable!(),
        };
        let notified = !actions[..completion]
            .iter()
            .any(|&event| matches!(event, 7 | 8));
        (state, notified)
    }

    #[hegel::test(test_cases = 160)]
    fn client_result_machine_matches_generated_interleavings(tc: TestCase) {
        let events = tc.draw(
            gs::vecs(hegel::tuples!(
                gs::integers::<usize>().max_value(1),
                gs::integers::<u8>().max_value(11)
            ))
            .min_size(1)
            .max_size(15),
        );
        let fixtures = [fixture("garden"), fixture("office")];
        let mut machine = Operations::default();
        for f in &fixtures {
            assert!(machine.submit(
                f.origin.clone(),
                &f.operation,
                Some(f.mount)
            ));
        }
        let mut sent = BTreeMap::new();
        for (step, &(index, event)) in events.iter().enumerate() {
            let f = &fixtures[index];
            let notifications = match event {
                0 => {
                    machine.acknowledge(&f.origin, f.id());
                    Vec::new()
                }
                1..=4 => machine
                    .answer(
                        &f.origin,
                        f.id(),
                        match event {
                            1 => f.applied(),
                            2 => Outcome::Denied,
                            3 => Outcome::Conflict { current: None },
                            _ => Outcome::NeedsReview,
                        },
                    )
                    .into_iter()
                    .collect(),
                5 => machine.observe(&f.observation("a-applied", None)),
                6 => {
                    machine.observe(&f.observation("new-version", Some(f.id())))
                }
                7 => {
                    machine.detach(f.id(), f.mount);
                    Vec::new()
                }
                8 => {
                    machine.unmount(f.mount);
                    Vec::new()
                }
                9 => {
                    let foreign = Origin {
                        host: "away".to_owned(),
                        ..f.origin.clone()
                    };
                    machine
                        .answer(&foreign, f.id(), Outcome::Denied)
                        .into_iter()
                        .collect()
                }
                10 => {
                    let stale = f.observation("z-base", None);
                    machine.observe(&stale)
                }
                _ => machine
                    .answer(&f.origin, f.id(), fixtures[1 - index].applied())
                    .into_iter()
                    .collect(),
            };
            for notice in notifications {
                assert!(sent.insert(notice.id, notice).is_none());
            }
            for (owner, f) in fixtures.iter().enumerate() {
                let (state, notify) = oracle(&events[..=step], owner, f);
                assert_eq!(
                    machine.get(f.id()).unwrap().state(),
                    &state,
                    "{:?}",
                    &events[..=step]
                );
                assert_eq!(
                    sent.get(&f.id()).map(|n| n.initiator),
                    notify.then_some(f.mount)
                );
            }
        }
    }
}

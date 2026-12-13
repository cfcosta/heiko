//! One native gate for pointer, keyboard and accessibility activations.

use std::{
    collections::{BTreeMap, BTreeSet},
    sync::atomic::{AtomicU64, Ordering},
};

use serde_json::Value;

use crate::{
    PackageId,
    RecordId,
    RecordRef,
    binding::{Handle, MountId, Owner, Registry},
    operation::OperationId,
    read::QueryScope,
    resolve::PublicPin,
    route::Route,
};

static NEXT_EVENT: AtomicU64 = AtomicU64::new(1);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Source {
    Pointer,
    Keyboard,
    Accessibility,
}

#[derive(Debug, Clone, Copy)]
pub struct Event {
    identity: u64,
    handle: Handle,
    pub source: Source,
}

impl Event {
    /// Captures the native event once. Re-delivery keeps the same value.
    pub fn capture(handle: Handle, source: Source) -> Result<Self, Refusal> {
        Ok(Self {
            identity: allocate(&NEXT_EVENT)?,
            handle,
            source,
        })
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Proposal {
    pub scope: QueryScope,
    pub pin: PublicPin,
    pub command: String,
    pub record: RecordRef,
    pub arguments: BTreeMap<String, Value>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Effect {
    Service(Box<Proposal>),
    Navigate(Route),
    Back,
    SelectProject(String),
    SwitchTab(crate::route::Tab),
    OpenOverlay(crate::plan::NodeKey),
    DismissOverlay(crate::plan::NodeKey),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LocalEvent {
    pub name: String,
    pub data: Value,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Target {
    Direct(Effect),
    Local(LocalEvent),
}

/// The same native ID is carried by the frozen service operation.
pub type RequestId = OperationId;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Accepted {
    pub request: RequestId,
    pub effect: Effect,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Refusal {
    Expired,
    Duplicate,
    Pending,
    Revoked,
    Invalid,
    NoEffect,
    Exhausted,
}

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
struct Pending {
    host: String,
    principal: String,
    provider: PackageId,
    service: String,
    project: String,
    record: RecordId,
    command: String,
}

impl From<&Proposal> for Pending {
    fn from(proposal: &Proposal) -> Self {
        Self {
            host: proposal.scope.host.clone(),
            principal: proposal.scope.principal.clone(),
            provider: proposal.scope.provider.clone(),
            service: proposal.scope.service.clone(),
            project: proposal.scope.project.clone(),
            record: proposal.record.id.clone(),
            command: proposal.command.clone(),
        }
    }
}

#[derive(Default)]
pub struct Dispatcher {
    seen: BTreeMap<MountId, BTreeSet<u64>>,
    pending: BTreeMap<Pending, RequestId>,
    by_request: BTreeMap<RequestId, Pending>,
}

impl Dispatcher {
    /// A custom update must return its validated effect only after the
    /// component step succeeds. The default path uses the native binding
    /// directly. Neither starts the host operation.
    pub fn activate(
        &mut self,
        registry: &Registry<Target>,
        owner: &Owner,
        event: Event,
        authorize: impl FnOnce(&Effect) -> bool,
        update: impl FnOnce(&LocalEvent) -> Result<Option<Effect>, Refusal>,
    ) -> Result<Accepted, Refusal> {
        self.seen.retain(|mount, _| registry.is_mounted(*mount));
        let binding = registry
            .resolve(owner, event.handle)
            .ok_or(Refusal::Expired)?;
        let seen = self.seen.entry(event.handle.mount()).or_default();
        if !seen.insert(event.identity) {
            return Err(Refusal::Duplicate);
        }
        let effect = match binding {
            Target::Direct(effect) => effect.clone(),
            Target::Local(event) => update(event)?.ok_or(Refusal::NoEffect)?,
        };

        if !authorize(&effect) {
            return Err(Refusal::Revoked);
        }
        let pending = if let Effect::Service(proposal) = &effect {
            if proposal.scope.provider != proposal.pin.provider
                || proposal.scope.service != proposal.pin.name
                || proposal.scope.version != proposal.pin.version
                || proposal.scope.project.is_empty()
                || proposal.record.id.as_str().is_empty()
                || proposal.record.revision.as_str().is_empty()
                || !proposal.pin.commands.get(&proposal.command).is_some_and(
                    |command| {
                        command.validate_arguments(&proposal.arguments).is_ok()
                    },
                )
            {
                return Err(Refusal::Invalid);
            }
            let key = Pending::from(proposal.as_ref());
            if self.pending.contains_key(&key) {
                return Err(Refusal::Pending);
            }
            Some(key)
        } else {
            None
        };

        let request = OperationId::new();
        if let Some(pending) = pending {
            self.pending.insert(pending.clone(), request);
            self.by_request.insert(request, pending);
        }
        Ok(Accepted { request, effect })
    }

    pub fn is_pending(&self, proposal: &Proposal) -> bool {
        self.pending.contains_key(&Pending::from(proposal))
    }

    /// A terminal reply frees only the exact request it completes.
    pub fn finish(&mut self, request: RequestId) -> bool {
        let Some(key) = self.by_request.remove(&request) else {
            return false;
        };
        self.pending.remove(&key);
        true
    }
}

fn allocate(sequence: &AtomicU64) -> Result<u64, Refusal> {
    sequence
        .try_update(Ordering::Relaxed, Ordering::Relaxed, |id| {
            id.checked_add(1)
        })
        .map_err(|_| Refusal::Exhausted)
}

#[cfg(test)]
mod tests {
    use std::num::NonZeroU32;

    use hegel::{TestCase, generators as gs};

    use super::*;
    use crate::{
        ContributionId,
        Revision,
        binding::LocalControl,
        contract::{Command, OfflinePolicy, Row, Scope},
        plan::NodeKey,
    };

    fn owner() -> Owner {
        Owner {
            window: 1,
            surface: "page".to_owned(),
            package: PackageId::new("client"),
            contribution: ContributionId::new("checklist"),
            project: Some("work".to_owned()),
        }
    }

    fn key(id: &str) -> LocalControl {
        LocalControl {
            entity: Some(RecordId::new(id)),
            key: NodeKey("finish".to_owned()),
        }
    }

    fn effect(id: &str, revision: &str) -> Effect {
        let scope = QueryScope {
            host: "desk".to_owned(),
            principal: "owner".to_owned(),
            provider: PackageId::new("checklist"),
            service: "checklist.tasks".to_owned(),
            project: "work".to_owned(),
            version: NonZeroU32::MIN,
            query: "list".to_owned(),
            arguments: BTreeMap::new(),
        };
        let pin = PublicPin {
            provider: scope.provider.clone(),
            name: scope.service.clone(),
            version: scope.version,
            scope: Scope::Project,
            row: BTreeMap::new(),
            queries: BTreeMap::new(),
            commands: BTreeMap::from([(
                "finish".to_owned(),
                Command {
                    target: Row::Row,
                    returns: Row::Row,
                    offline: OfflinePolicy::Queue,
                    arguments: BTreeMap::new(),
                    handler: Default::default(),
                    row_revision: Default::default(),
                },
            )]),
            fingerprint: String::new(),
        };
        Effect::Service(Box::new(Proposal {
            scope,
            pin,
            command: "finish".to_owned(),
            record: RecordRef {
                id: RecordId::new(id),
                revision: Revision::new(revision),
            },
            arguments: BTreeMap::new(),
        }))
    }

    #[test]
    fn client_activation_gate_freezes_once_and_keeps_both_paths_exclusive() {
        let owner = owner();
        let mut registry = Registry::default();
        let mount = registry.mount(owner.clone()).unwrap();
        let a = key("a");
        let b = key("b");
        registry
            .paint(
                mount,
                [
                    (
                        a.clone(),
                        Target::Local(LocalEvent {
                            name: "finish".to_owned(),
                            data: Value::Null,
                        }),
                    ),
                    (b.clone(), Target::Direct(effect("b", "r7"))),
                ],
            )
            .unwrap();
        let b7 = Event::capture(
            registry.handle(mount, &b).unwrap(),
            Source::Pointer,
        )
        .unwrap();
        let mut dispatch = Dispatcher::default();
        let direct = dispatch
            .activate(
                &registry,
                &owner,
                b7,
                |_| true,
                |_| panic!("ran both updates"),
            )
            .unwrap();
        assert_eq!(direct.effect, effect("b", "r7"));
        assert_eq!(
            dispatch.activate(
                &registry,
                &owner,
                b7,
                |_| true,
                |_| unreachable!()
            ),
            Err(Refusal::Duplicate)
        );

        let a_event = Event::capture(
            registry.handle(mount, &a).unwrap(),
            Source::Keyboard,
        )
        .unwrap();
        assert_eq!(
            dispatch.activate(
                &registry,
                &owner,
                a_event,
                |_| true,
                |_| Err(Refusal::Invalid)
            ),
            Err(Refusal::Invalid)
        );
        let retry = Event::capture(
            registry.handle(mount, &a).unwrap(),
            Source::Accessibility,
        )
        .unwrap();
        let separate = dispatch
            .activate(
                &registry,
                &owner,
                retry,
                |_| true,
                |event| {
                    assert_eq!(event.name, "finish");
                    Ok(Some(effect("a", "r1")))
                },
            )
            .unwrap();

        assert!(
            registry
                .paint(
                    mount,
                    [
                        (b.clone(), Target::Direct(effect("b", "r8"))),
                        (b.clone(), Target::Direct(effect("b", "r9")))
                    ]
                )
                .is_err()
        );
        assert!(registry.handle(mount, &b).is_some());
        registry
            .paint(mount, [(b.clone(), Target::Direct(effect("b", "r8")))])
            .unwrap();
        let b8 = Event::capture(
            registry.handle(mount, &b).unwrap(),
            Source::Accessibility,
        )
        .unwrap();
        assert_eq!(
            dispatch.activate(
                &registry,
                &owner,
                b8,
                |_| true,
                |_| unreachable!()
            ),
            Err(Refusal::Pending)
        );
        assert_eq!(direct.effect, effect("b", "r7"));
        assert!(dispatch.finish(separate.request));
        assert!(!dispatch.finish(separate.request));
        assert!(dispatch.finish(direct.request));
        let revoked = Event::capture(
            registry.handle(mount, &b).unwrap(),
            Source::Pointer,
        )
        .unwrap();
        assert_eq!(
            dispatch.activate(
                &registry,
                &owner,
                revoked,
                |_| false,
                |_| unreachable!()
            ),
            Err(Refusal::Revoked)
        );
        let new = Event::capture(
            registry.handle(mount, &b).unwrap(),
            Source::Pointer,
        )
        .unwrap();
        assert_eq!(
            dispatch
                .activate(&registry, &owner, new, |_| true, |_| unreachable!())
                .unwrap()
                .effect,
            effect("b", "r8")
        );
        registry.unmount(mount);
        assert_eq!(
            dispatch.activate(
                &registry,
                &owner,
                b7,
                |_| true,
                |_| unreachable!()
            ),
            Err(Refusal::Expired)
        );
    }

    #[hegel::test(test_cases = 48)]
    fn client_activation_gate_matches_pending_and_replayed_event_model(
        tc: TestCase,
    ) {
        let steps =
            tc.draw(gs::vecs(gs::integers::<u8>().max_value(7)).max_size(60));
        let owner = owner();
        let mut registry = Registry::default();
        let mount = registry.mount(owner.clone()).unwrap();
        let controls = [key("a"), key("b")];
        registry
            .paint(
                mount,
                ["a", "b"]
                    .map(|id| (key(id), Target::Direct(effect(id, "r7")))),
            )
            .unwrap();
        let mut gate = Dispatcher::default();
        let mut pending = [None; 2];
        let mut previous = [None; 2];
        for step in steps {
            let index = usize::from(step & 1);
            match step >> 1 {
                0 | 1 => {
                    let event = Event::capture(
                        registry.handle(mount, &controls[index]).unwrap(),
                        Source::Pointer,
                    )
                    .unwrap();
                    previous[index] = Some(event);
                    let result = gate.activate(
                        &registry,
                        &owner,
                        event,
                        |_| true,
                        |_| unreachable!(),
                    );
                    if pending[index].is_some() {
                        assert_eq!(result, Err(Refusal::Pending));
                    } else {
                        pending[index] = Some(result.unwrap().request);
                    }
                }
                2 => {
                    if let Some(event) = previous[index] {
                        assert_eq!(
                            gate.activate(
                                &registry,
                                &owner,
                                event,
                                |_| true,
                                |_| unreachable!()
                            ),
                            Err(Refusal::Duplicate)
                        );
                    }
                }
                _ => {
                    if let Some(request) = pending[index].take() {
                        assert!(gate.finish(request));
                    }
                }
            }
        }
    }
}

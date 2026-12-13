//! Coalesced, memory-only phone reads scoped to the negotiated connection.

use std::{
    collections::{BTreeMap, BTreeSet},
    sync::Arc,
    time::Duration,
};

use heiko_remote::{Payload, Up, outbox::ClientScope};
use heiko_ui_client::{
    PackageId,
    binding::MountId,
    read::{Failure, Page, QueryKey, QueryScope, ReadState},
    remote::{
        ClientCursor,
        ClientQuery,
        ClientReadReply,
        ClientReadStatus,
        ClientRequest,
    },
    resolve::PublicPin,
};

use super::machine::{DriverCommand, MachineStep, RemoteOut};
use crate::{
    client_operations::Target,
    client_reads::{Changes, Reply, Request, Subscriptions, Ticket},
};

const IN_FLIGHT: usize = 8;
const TIMEOUT: Duration = Duration::from_secs(10);
pub(super) const READ_CORRELATION_BIT: u64 = 1 << 63;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Selection {
    pub package: PackageId,
    pub pin: PublicPin,
    pub key: QueryKey,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Input {
    Select {
        mount: MountId,
        queries: Vec<Selection>,
    },
    Refresh {
        selection: Box<Selection>,
    },
    Revoke {
        selection: Box<Selection>,
    },
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Notice {
    pub mount: MountId,
    pub selection: Selection,
    pub state: Option<Arc<ReadState>>,
}

type Partition = (PackageId, String);

#[derive(Clone)]
struct Fetch {
    partition: Partition,
    ticket: Ticket,
}

#[derive(Clone)]
struct Group {
    pin: PublicPin,
    subscriptions: Subscriptions,
}

#[derive(Clone, Default)]
pub(super) struct Reads {
    scope: Option<ClientScope>,
    connected: Option<u64>,
    groups: BTreeMap<Partition, Group>,
    queued: Vec<Fetch>,
    pending: BTreeMap<u64, Fetch>,
    correlation: u64,
}

impl Selection {
    fn partition(&self) -> Partition {
        (self.package.clone(), self.pin.fingerprint.clone())
    }
}

impl Group {
    fn query(&self, key: &QueryKey) -> Option<ClientQuery> {
        let method = self.pin.queries.get(&key.scope.query)?;
        Some(ClientQuery {
            project: key.scope.project.clone(),
            pin: self.pin.clone(),
            method: key.scope.query.clone(),
            arguments: key.scope.arguments.clone(),
            limit: u32::from(method.limit),
            cursor: key.cursor.clone().map(|cursor| ClientCursor {
                schema: self.pin.fingerprint.clone(),
                cursor,
            }),
        })
    }
}

impl Reads {
    pub(super) fn set_scope(&mut self, scope: Option<ClientScope>) {
        if self.scope != scope {
            self.scope = scope;
            self.connected = None;
            self.groups.clear();
            self.queued.clear();
            self.pending.clear();
        }
    }

    pub(super) fn connect(
        &mut self,
        connection: Option<u64>,
        step: &mut MachineStep,
    ) {
        if self.connected == connection {
            return;
        }
        self.connected = connection;
        for partition in self.groups.keys().cloned().collect::<Vec<_>>() {
            let subscriptions =
                &mut self.groups.get_mut(&partition).unwrap().subscriptions;
            let mut changes = subscriptions.pause();
            if connection.is_some() {
                changes.merge(subscriptions.refresh_first_pages());
            }
            self.changes(&partition, changes, step);
        }
    }

    pub(super) fn input(
        &mut self,
        scope: &ClientScope,
        input: Input,
        step: &mut MachineStep,
    ) {
        if self.scope.as_ref() != Some(scope) {
            return;
        }
        match input {
            Input::Select { mount, queries } => {
                self.select(scope, mount, queries, step)
            }
            Input::Refresh { selection } => {
                self.invalidate(
                    &selection.key.scope,
                    &selection.partition(),
                    step,
                );
            }
            Input::Revoke { selection } => {
                let partition = selection.partition();
                if let Some(group) = self.groups.get_mut(&partition) {
                    let changes =
                        group.subscriptions.revoke(&selection.key.scope);
                    self.changes(&partition, changes, step);
                }
            }
        }
    }

    fn select(
        &mut self,
        scope: &ClientScope,
        mount: MountId,
        queries: Vec<Selection>,
        step: &mut MachineStep,
    ) {
        let host = scope.host.to_string();
        let mut selected: BTreeMap<Partition, BTreeSet<QueryKey>> =
            BTreeMap::new();
        for selection in queries {
            if !selection.pin.fingerprints_match() {
                continue;
            }
            let partition = selection.partition();
            let group =
                self.groups
                    .entry(partition.clone())
                    .or_insert_with(|| Group {
                        pin: selection.pin.clone(),
                        subscriptions: Subscriptions::default(),
                    });
            if group.pin != selection.pin {
                continue;
            }
            let input = group.query(&selection.key);
            if input
                .and_then(|query| query.key(&host, &scope.pairing))
                .as_ref()
                != Some(&selection.key)
            {
                continue;
            }
            selected.entry(partition).or_default().insert(selection.key);
        }
        for partition in self.groups.keys().cloned().collect::<Vec<_>>() {
            let keys = selected.remove(&partition).unwrap_or_default();
            let group = self.groups.get_mut(&partition).unwrap();
            let previous = group.subscriptions.snapshot(mount);
            let removed: Vec<_> =
                previous.keys().filter(|key| !keys.contains(*key)).collect();
            for &key in &removed {
                step.outs.push(RemoteOut::ClientRead {
                    scope: scope.clone(),
                    notice: Notice {
                        mount,
                        selection: Selection {
                            package: partition.0.clone(),
                            pin: group.pin.clone(),
                            key: key.clone(),
                        },
                        state: None,
                    },
                });
            }
            let mut changes = group.subscriptions.select(mount, keys);
            for key in removed.into_iter().filter(|key| key.cursor.is_none()) {
                changes.merge(
                    group.subscriptions.discard_obsolete_pages(&key.scope),
                );
            }
            if self.connected.is_none() {
                changes.merge(group.subscriptions.pause());
            }
            self.changes(&partition, changes, step);
        }
        self.groups
            .retain(|_, group| !group.subscriptions.is_empty());
    }

    pub(super) fn changed_target(
        &mut self,
        target: &Target,
        step: &mut MachineStep,
    ) {
        for partition in self.groups.keys().cloned().collect::<Vec<_>>() {
            let group = self.groups.get_mut(&partition).unwrap();
            let matching = group
                .subscriptions
                .keys()
                .filter(|key| {
                    key.scope.project == target.project
                        && key.scope.service == target.service
                        && key.scope.provider == target.provider
                })
                .map(|key| key.scope.clone())
                .collect::<BTreeSet<_>>();
            for scope in matching {
                self.invalidate(&scope, &partition, step);
            }
        }
    }

    fn invalidate(
        &mut self,
        scope: &QueryScope,
        partition: &Partition,
        step: &mut MachineStep,
    ) {
        if let Some(group) = self.groups.get_mut(partition) {
            let mut changes = group.subscriptions.refresh_scope(scope);
            if self.connected.is_none() {
                changes.merge(group.subscriptions.pause());
            }
            self.changes(partition, changes, step);
        }
    }

    fn changes(
        &mut self,
        partition: &Partition,
        changes: Changes,
        step: &mut MachineStep,
    ) {
        for request in changes.requests {
            match request {
                Request::Fetch(ticket) => self.queued.push(Fetch {
                    partition: partition.clone(),
                    ticket,
                }),
                Request::Cancel(ticket) => {
                    self.queued.retain(|fetch| {
                        fetch.partition != *partition || fetch.ticket != ticket
                    });
                    self.pending.retain(|_, fetch| {
                        fetch.partition != *partition || fetch.ticket != ticket
                    });
                }
            }
        }
        let group = &self.groups[partition];
        let scope = self.scope.as_ref().expect("selected paired scope");
        for notice in changes.notices {
            step.outs.push(RemoteOut::ClientRead {
                scope: scope.clone(),
                notice: Notice {
                    mount: notice.mount,
                    selection: Selection {
                        package: partition.0.clone(),
                        pin: group.pin.clone(),
                        key: notice.key,
                    },
                    state: Some(notice.state),
                },
            });
        }
    }

    pub(super) fn flush(&mut self, step: &mut MachineStep) {
        let Some(conn_id) = self.connected else {
            return;
        };
        while self.pending.len() < IN_FLIGHT {
            let Some(index) = self.queued.iter().position(|fetch| {
                fetch.ticket.key.cursor.is_none()
                    || self.groups[&fetch.partition]
                        .subscriptions
                        .can_continue(&fetch.ticket.key)
            }) else {
                break;
            };
            let fetch = self.queued.remove(index);
            let Some(query) =
                self.groups[&fetch.partition].query(&fetch.ticket.key)
            else {
                continue;
            };
            self.correlation = self
                .correlation
                .checked_add(1)
                .filter(|value| *value < READ_CORRELATION_BIT)
                .expect("client read correlation exhausted");
            let token = self.correlation | READ_CORRELATION_BIT;
            let request = ClientRequest::Read {
                correlation: token,
                package: fetch.partition.0.clone(),
                query,
            };
            match Payload::encode_wire(&request) {
                Ok(body) => {
                    self.pending.insert(token, fetch);
                    step.commands.push(DriverCommand::SendEphemeral {
                        conn_id,
                        up: Up::Client { id: None, body },
                    });
                    step.commands.push(DriverCommand::WaitClientRead {
                        conn_id,
                        token,
                        delay: TIMEOUT,
                    });
                }
                Err(_) => {
                    self.publish(fetch, Reply::Failed(read_failed()), step);
                }
            }
        }
    }

    pub(super) fn answer(
        &mut self,
        conn_id: u64,
        correlation: u64,
        answer: ClientReadReply,
        step: &mut MachineStep,
    ) -> Option<(Partition, Page)> {
        if self.connected != Some(conn_id) {
            return None;
        }
        let fetch = self.pending.remove(&correlation)?;
        let group = &self.groups[&fetch.partition];
        let reply = match answer.answer {
            ClientReadStatus::Ready { page } => {
                let query = &group.pin.queries[&fetch.ticket.key.scope.query];
                match Page::validate(
                    fetch.ticket.key.clone(),
                    page,
                    query,
                    &group.pin.row,
                ) {
                    Ok(page) => Reply::Ready(page),
                    Err(error) => Reply::Failed(error),
                }
            }
            ClientReadStatus::Denied => Reply::Denied,
            ClientReadStatus::Unavailable => Reply::Unavailable,
            ClientReadStatus::RefreshRequired => {
                Reply::Failed(Failure::RefreshRequired)
            }
            ClientReadStatus::Overflow { limit } => {
                Reply::Failed(Failure::Overflow {
                    limit: limit as usize,
                })
            }
            ClientReadStatus::Failed | ClientReadStatus::Invalid => {
                Reply::Failed(read_failed())
            }
        };
        let partition = fetch.partition.clone();
        self.publish(fetch, reply, step)
            .map(|page| (partition, page))
    }

    pub(super) fn expire(
        &mut self,
        conn_id: u64,
        token: u64,
        step: &mut MachineStep,
    ) {
        if self.connected == Some(conn_id)
            && let Some(fetch) = self.pending.remove(&token)
        {
            self.publish(fetch, Reply::Unavailable, step);
        }
    }

    fn publish(
        &mut self,
        fetch: Fetch,
        reply: Reply,
        step: &mut MachineStep,
    ) -> Option<Page> {
        let group = self
            .groups
            .get_mut(&fetch.partition)
            .expect("pending read group");
        if matches!(reply, Reply::Denied) {
            let changes = group.subscriptions.revoke(&fetch.ticket.key.scope);
            self.changes(&fetch.partition, changes, step);
            return None;
        }
        let ready = match &reply {
            Reply::Ready(page) => Some(page.clone()),
            _ => None,
        };
        let mut changes = Changes {
            notices: group.subscriptions.deliver(&fetch.ticket, reply),
            ..Changes::default()
        };
        if fetch.ticket.key.cursor.is_none() {
            changes.merge(
                group
                    .subscriptions
                    .discard_obsolete_pages(&fetch.ticket.key.scope),
            );
        }
        if let Some(page) = &ready {
            changes.merge(group.subscriptions.refresh_next(page));
        }
        self.changes(&fetch.partition, changes, step);
        ready
    }
}

fn read_failed() -> Failure {
    Failure::ReadFailed(
        "The computer could not read the project records".to_owned(),
    )
}

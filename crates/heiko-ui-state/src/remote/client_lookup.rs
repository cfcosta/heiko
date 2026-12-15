//! Coalesced private receipt lookups for one negotiated connection.

use std::{
    collections::{BTreeMap, BTreeSet},
    time::Duration,
};

use heiko_remote::outbox::PendingClientOperation;
use heiko_ui_client::{
    operation::{OperationId, Status},
    remote::ClientRequest,
};

const MAX_PER_ROUND: usize = 8;
const MAX_ATTEMPTS: u8 = 5;

use super::client_read::READ_CORRELATION_BIT;

#[derive(Clone, Default)]
pub(super) struct Lookups {
    connection: Option<u64>,
    next_token: u64,
    attempts: BTreeMap<(OperationId, Work), u8>,
    asked: BTreeMap<u64, Ticket>,
    manual: BTreeSet<OperationId>,
    timer: Option<u64>,
}

#[derive(Clone)]
struct Ticket {
    id: OperationId,
    project: String,
    answered: bool,
    work: Work,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub(super) enum Work {
    Lookup,
    Consume,
}

pub(super) struct Retry {
    pub token: u64,
    pub delay: Duration,
}

impl Lookups {
    pub fn connect(&mut self, connection: Option<u64>) {
        if self.connection != connection {
            self.connection = connection;
            self.attempts.clear();
            self.asked.clear();
            self.timer = None;
        }
    }

    pub fn ask<'a>(
        &mut self,
        operations: impl Iterator<Item = &'a PendingClientOperation> + Clone,
        can_consume: impl Fn(OperationId) -> bool,
    ) -> (Vec<ClientRequest>, Option<Retry>) {
        let mut requests = Vec::new();
        let already = self
            .asked
            .values()
            .map(|ticket| (ticket.id, ticket.work))
            .collect::<Vec<_>>();
        let remaining = MAX_PER_ROUND.saturating_sub(self.asked.len());
        let mut retry_count = 1;
        let manual = self.manual.clone();
        let operations =
            operations.filter(|record| record.delivery_confirmed());
        let priority = operations
            .clone()
            .filter(|record| manual.contains(&record.id));
        let automatic =
            operations.filter(|record| !manual.contains(&record.id));
        for operation in priority.chain(automatic) {
            if requests.len() == remaining {
                break;
            }
            let selected = match &operation.outcome {
                None => Work::Lookup,
                Some(Status::NeedsReview)
                    if self.manual.contains(&operation.id) =>
                {
                    Work::Lookup
                }
                Some(_)
                    if can_consume(operation.id)
                        && operation.outcome_to_confirm().is_some() =>
                {
                    Work::Consume
                }
                _ => continue,
            };
            let key = (operation.id, selected);
            if already.contains(&key) {
                continue;
            }
            let attempts = self.attempts.entry(key).or_default();
            if *attempts >= MAX_ATTEMPTS {
                continue;
            }
            *attempts += 1;
            self.manual.remove(&operation.id);
            retry_count = retry_count.max(*attempts);
            self.next_token = self
                .next_token
                .checked_add(1)
                .filter(|value| *value < READ_CORRELATION_BIT)
                .expect("lookup token overflow");
            self.asked.insert(
                self.next_token,
                Ticket {
                    id: operation.id,
                    project: operation.project.clone(),
                    answered: false,
                    work: selected,
                },
            );
            requests.push(match selected {
                Work::Lookup => ClientRequest::Lookup {
                    correlation: self.next_token,
                    package: operation.package.clone(),
                    project: operation.project.clone(),
                    operation: operation.id,
                },
                Work::Consume => ClientRequest::Consume {
                    correlation: self.next_token,
                    package: operation.package.clone(),
                    project: operation.project.clone(),
                    operation: operation.id,
                    status: operation
                        .outcome_to_confirm()
                        .expect("eligible terminal status")
                        .clone(),
                },
            });
        }
        let retry = if !requests.is_empty() && self.timer.is_none() {
            self.next_token = self
                .next_token
                .checked_add(1)
                .filter(|value| *value < READ_CORRELATION_BIT)
                .expect("lookup timer overflow");
            self.timer = Some(self.next_token);
            Some(Retry {
                token: self.next_token,
                delay: Duration::from_secs(1 << retry_count),
            })
        } else {
            None
        };
        (requests, retry)
    }

    pub fn answer(
        &mut self,
        conn_id: u64,
        correlation: u64,
        work: Work,
        id: OperationId,
        project: &str,
    ) -> bool {
        if self.connection != Some(conn_id) {
            return false;
        }
        let Some(ticket) = self.asked.get_mut(&correlation) else {
            return false;
        };
        if ticket.answered
            || ticket.id != id
            || ticket.project != project
            || ticket.work != work
        {
            return false;
        }
        ticket.answered = true;
        true
    }

    pub fn expire(&mut self, conn_id: u64, token: u64) -> bool {
        if self.connection != Some(conn_id) || self.timer != Some(token) {
            return false;
        }
        self.asked.clear();
        self.timer = None;
        true
    }

    pub fn terminal(&mut self, id: OperationId, work: Work) {
        self.attempts.remove(&(id, work));
    }

    pub fn request(&mut self, id: OperationId) {
        self.asked
            .retain(|_, ticket| ticket.id != id || ticket.work != Work::Lookup);
        self.attempts.remove(&(id, Work::Lookup));
        self.manual.insert(id);
    }

    pub fn reset(&mut self) {
        self.connect(None);
        self.manual.clear();
    }

    pub fn discard(&mut self, id: OperationId) {
        self.manual.remove(&id);
        self.attempts.retain(|(operation, _), _| *operation != id);
        self.asked.retain(|_, ticket| ticket.id != id);
    }
}

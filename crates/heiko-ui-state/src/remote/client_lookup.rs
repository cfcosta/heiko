//! Coalesced private receipt lookups for one negotiated connection.

use std::{collections::BTreeMap, time::Duration};

use heiko_remote::outbox::PendingClientOperation;
use heiko_ui_client::{
    operation::OperationId,
    remote::{ClientRequest, ClientStatusReply},
};

const MAX_PER_ROUND: usize = 8;
const MAX_ATTEMPTS: u8 = 5;

#[derive(Clone, Default)]
pub(super) struct Lookups {
    connection: Option<u64>,
    next_token: u64,
    attempts: BTreeMap<OperationId, u8>,
    asked: BTreeMap<u64, Ticket>,
    timer: Option<u64>,
}

#[derive(Clone)]
struct Ticket {
    id: OperationId,
    project: String,
    answered: bool,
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
        operations: impl Iterator<Item = &'a PendingClientOperation>,
    ) -> (Vec<ClientRequest>, Option<Retry>) {
        let mut requests = Vec::new();
        let already = self
            .asked
            .values()
            .map(|ticket| ticket.id)
            .collect::<Vec<_>>();
        let remaining = MAX_PER_ROUND.saturating_sub(self.asked.len());
        let mut retry_count = 1;
        for operation in operations
            .filter(|operation| {
                operation.delivery_confirmed() && operation.outcome.is_none()
            })
            .filter(|operation| !already.contains(&operation.id))
        {
            if requests.len() == remaining {
                break;
            }
            let attempts = self.attempts.entry(operation.id).or_default();
            if *attempts >= MAX_ATTEMPTS {
                continue;
            }
            *attempts += 1;
            retry_count = retry_count.max(*attempts);
            self.next_token = self
                .next_token
                .checked_add(1)
                .expect("lookup token overflow");
            self.asked.insert(
                self.next_token,
                Ticket {
                    id: operation.id,
                    project: operation.project.clone(),
                    answered: false,
                },
            );
            requests.push(ClientRequest::Lookup {
                correlation: self.next_token,
                package: operation.package.clone(),
                project: operation.project.clone(),
                operation: operation.id,
            });
        }
        let retry = if !requests.is_empty() && self.timer.is_none() {
            self.next_token = self
                .next_token
                .checked_add(1)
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
        reply: &ClientStatusReply,
    ) -> bool {
        if self.connection != Some(conn_id) {
            return false;
        }
        let Some(ticket) = self.asked.get_mut(&correlation) else {
            return false;
        };
        if ticket.answered
            || ticket.id != reply.operation
            || ticket.project != reply.project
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

    pub fn terminal(&mut self, operation: OperationId) {
        self.attempts.remove(&operation);
    }
}

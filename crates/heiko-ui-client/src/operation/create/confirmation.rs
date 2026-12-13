//! Single-use native approval for a frozen host creation request.

use std::{
    collections::BTreeMap,
    fmt,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    time::{Duration, Instant},
};

use uuid::Uuid;

use super::Frozen;
use crate::{
    binding::{MountId, Owner},
    operation::OperationId,
    resolve::PublicPin,
};

const LIFETIME: Duration = Duration::from_secs(120);
const MAX_REVIEWED_OPERATIONS: usize = 32;

/// The native window and the currently authenticated service authority.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Context {
    pub host: String,
    pub principal: String,
    pub owner: Owner,
    pub mount: MountId,
    pub grant_revision: GrantRevision,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct GrantRevision(Uuid);

impl GrantRevision {
    pub fn new() -> Self {
        Self(Uuid::new_v4())
    }
}

impl Default for GrantRevision {
    fn default() -> Self {
        Self::new()
    }
}

/// Display information prepared by trusted code for a known create method.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Summary {
    pub purpose: &'static str,
    pub target: String,
    pub options: usize,
}

/// A native review the package cannot construct or inspect.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Review {
    ticket: Ticket,
    window: u64,
    principal: String,
    pub host: String,
    pub provider: String,
    pub summary: Summary,
    pub deadline: Instant,
}

impl Review {
    pub fn id(&self) -> OperationId {
        self.ticket.id()
    }

    pub fn decision(&self) -> Ticket {
        self.ticket
    }

    pub fn belongs_to(&self, window: u64, host: &str, principal: &str) -> bool {
        self.window == window
            && self.host == host
            && self.principal == principal
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub struct Ticket {
    operation: OperationId,
    nonce: Uuid,
    hash: [u8; 32],
}

impl fmt::Debug for Ticket {
    fn fmt(&self, out: &mut fmt::Formatter<'_>) -> fmt::Result {
        out.debug_struct("Ticket")
            .field("operation", &self.operation)
            .finish_non_exhaustive()
    }
}

impl Ticket {
    pub fn id(&self) -> OperationId {
        self.operation
    }

    pub fn matches_request(&self, request: &Frozen) -> bool {
        self.operation == request.request().id && self.hash == request.hash()
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Refusal {
    Unavailable,
    ScopeChanged,
    ChangedPayload,
    Retired,
}

pub struct Approved {
    context: Context,
    request: Frozen,
    deadline: Instant,
    disconnected: Arc<AtomicBool>,
}

impl Approved {
    pub fn context(&self) -> &Context {
        &self.context
    }

    pub fn request(&self) -> &Frozen {
        &self.request
    }

    pub fn is_current(&self, now: Instant) -> bool {
        now < self.deadline && !self.disconnected.load(Ordering::Acquire)
    }
}

struct Pending {
    context: Context,
    review: Review,
    request: Frozen,
}

enum Slot {
    Waiting(Box<Pending>),
    Retired(Instant),
}

#[derive(Default)]
pub struct Gate {
    reviewed: BTreeMap<OperationId, Slot>,
    disconnected: Arc<AtomicBool>,
}

impl Gate {
    pub fn review(
        &mut self,
        context: Context,
        authorized_pin: &PublicPin,
        request: Frozen,
        summary: Summary,
        now: Instant,
    ) -> Result<Review, Refusal> {
        self.expire(now);
        if self.disconnected.load(Ordering::Acquire)
            || context.host.is_empty()
            || context.principal.is_empty()
        {
            return Err(Refusal::Unavailable);
        }
        if &request.request().pin != authorized_pin {
            return Err(Refusal::ChangedPayload);
        }
        if [summary.purpose, summary.target.as_str()]
            .iter()
            .any(|label| {
                label.trim().is_empty()
                    || label.len() > 256
                    || label.chars().any(char::is_control)
            })
            || summary.options != request.request().arguments.len()
        {
            return Err(Refusal::ChangedPayload);
        }
        let operation = request.request().id;
        if self.reviewed.contains_key(&operation) {
            return Err(Refusal::Retired);
        }
        if self.reviewed.len() == MAX_REVIEWED_OPERATIONS {
            return Err(Refusal::Unavailable);
        }
        let review = Review {
            ticket: Ticket {
                operation,
                nonce: Uuid::new_v4(),
                hash: request.hash(),
            },
            window: context.owner.window,
            principal: context.principal.clone(),
            host: context.host.clone(),
            provider: authorized_pin.provider.as_str().to_owned(),
            summary,
            deadline: now + LIFETIME,
        };
        self.reviewed.insert(
            operation,
            Slot::Waiting(Box::new(Pending {
                context,
                review: review.clone(),
                request,
            })),
        );
        Ok(review)
    }

    pub fn approve(
        &mut self,
        choice: Ticket,
        authenticated: &Context,
        authorized_pin: &PublicPin,
        submitted: &Frozen,
        now: Instant,
    ) -> Result<Approved, Refusal> {
        let pending = self.pending(choice, authenticated, now)?;
        if &pending.request.request().pin != authorized_pin
            || pending.request != *submitted
        {
            return Err(Refusal::ChangedPayload);
        }
        let pending = self.retire(choice.operation);
        Ok(Approved {
            context: pending.context,
            request: pending.request,
            deadline: pending.review.deadline,
            disconnected: Arc::clone(&self.disconnected),
        })
    }

    pub fn decline(
        &mut self,
        choice: Ticket,
        authenticated: &Context,
        now: Instant,
    ) -> Result<(), Refusal> {
        self.pending(choice, authenticated, now)?;
        self.retire(choice.operation);
        Ok(())
    }

    /// Runs on disconnect and mount retirement, including a host switch.
    pub fn is_connected(&self) -> bool {
        !self.disconnected.load(Ordering::Acquire)
    }

    pub fn disconnect(&mut self) {
        self.disconnected.store(true, Ordering::Release);
        for slot in self.reviewed.values_mut() {
            if let Slot::Waiting(pending) = slot {
                *slot = Slot::Retired(pending.review.deadline);
            }
        }
    }

    fn expire(&mut self, now: Instant) {
        self.reviewed.retain(|_, slot| match slot {
            Slot::Waiting(pending) => now < pending.review.deadline,
            Slot::Retired(until) => now < *until,
        });
    }

    fn pending(
        &mut self,
        choice: Ticket,
        authenticated: &Context,
        now: Instant,
    ) -> Result<&Pending, Refusal> {
        self.expire(now);
        let Some(Slot::Waiting(pending)) = self.reviewed.get(&choice.operation)
        else {
            return Err(Refusal::Retired);
        };
        if pending.review.ticket != choice {
            return Err(Refusal::ChangedPayload);
        }
        if pending.context != *authenticated {
            return Err(Refusal::ScopeChanged);
        }
        Ok(pending)
    }

    fn retire(&mut self, operation: OperationId) -> Pending {
        let slot = self
            .reviewed
            .get_mut(&operation)
            .expect("checked pending approval");
        let Slot::Waiting(pending) = slot else {
            unreachable!("checked pending approval");
        };
        let replacement = Slot::Retired(pending.review.deadline);
        let Slot::Waiting(pending) = std::mem::replace(slot, replacement)
        else {
            unreachable!("checked pending approval");
        };
        *pending
    }
}

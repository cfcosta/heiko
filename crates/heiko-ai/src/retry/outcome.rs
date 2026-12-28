//! Transport observations end an attempt. An error class describes a
//! recovery hint, while delivery describes the evidence for sending again.

use super::{Attempt, AttemptReason, Class, Delivery, Recovery, TransportKind};
use crate::{refusal::Refusal, ws::proto::lane};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum AttemptOutcome {
    Completed,
    /// Positive evidence that the request did not run.
    Rejected(Class),
    /// No usable answer, e.g. a truncated stream or invalid grammar.
    Interrupted,
    Cancelled,
}

impl Attempt {
    pub(crate) fn dispatch(&mut self) {
        self.delivery = Delivery::Dispatched;
    }

    /// A pooled HTTP client entered send, then proved it never connected.
    pub(crate) fn connect_failed(&mut self) {
        self.delivery = Delivery::Rejected;
    }

    pub(super) fn accept(&mut self) {
        self.delivery = Delivery::Accepted;
    }

    pub(super) fn socket_recovery(&self) -> Option<AttemptReason> {
        match self.code.as_deref()? {
            lane::PREVIOUS_RESPONSE_NOT_FOUND => {
                Some(AttemptReason::FullResend)
            }
            lane::CONNECTION_LIMIT_REACHED => Some(AttemptReason::Reconnect),
            _ => None,
        }
    }

    /// Responses can carry the same failure over either wire. Preserve
    /// the provider's hint even if acknowledgement already forbids replay.
    /// Unknown fatal errors and local decoder failures prove nothing.
    pub(crate) fn stream_error(
        &mut self,
        class: Class,
        code: Option<&str>,
        refusal: Option<&Refusal>,
    ) -> AttemptOutcome {
        if let Some(refusal) = refusal {
            self.refusal(refusal);
        }
        if let Some(code) = code {
            self.code = Some(code.to_owned());
        }
        if class != Class::Fatal
            || matches!(self.status, Some(400..=499))
            || refusal.is_some()
            || code.and_then(Recovery::of_any_code).is_some()
            || self.socket_recovery().is_some()
        {
            AttemptOutcome::Rejected(class)
        } else {
            AttemptOutcome::Interrupted
        }
    }

    pub(super) fn settle(&mut self, outcome: AttemptOutcome) {
        use AttemptOutcome::{Cancelled, Interrupted};
        use Delivery::*;

        if self.delivery == Preparing
            && self.transport == Some(TransportKind::WebSocket)
        {
            self.queued_for = self.elapsed.unwrap_or_default();
        }
        self.cancelled = outcome == Cancelled;
        self.class = match outcome {
            AttemptOutcome::Completed => None,
            AttemptOutcome::Rejected(class) => Some(class),
            Interrupted | Cancelled => Some(Class::Fatal),
        };
        self.delivery = match (self.delivery, outcome) {
            (_, AttemptOutcome::Completed) => Delivery::Completed,
            (Accepted, _) => Accepted,
            (_, AttemptOutcome::Rejected(_))
            | (Preparing | Delivery::Rejected, _) => Delivery::Rejected,
            _ => Ambiguous,
        };
    }
}

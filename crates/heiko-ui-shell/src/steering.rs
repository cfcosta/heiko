//! Live input receipts for each session, shared by desktop and phone.
use std::collections::{HashMap, HashSet};

use heiko_agent::event::{RequestId, RunEvent, StopReason};

use crate::{ComposerImage, RunId};

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SteeringDelivery {
    Sending,
    Queued,
    Cancelled,
    Failed(String),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PendingSteer {
    pub request: RequestId,
    pub text: String,
    pub images: Vec<ComposerImage>,
    pub delivery: SteeringDelivery,
}

/// An acknowledgement may arrive after the read event, even when the
/// submission came from a peer. Keep its receipt after removing the row.
#[derive(Clone, Default)]
struct Messages {
    pending: Vec<PendingSteer>,
    settled: HashSet<RequestId>,
}

#[derive(Clone, Default)]
pub struct Steering(HashMap<RunId, Messages>);

impl Steering {
    pub fn submit(
        &mut self,
        run: &str,
        text: String,
        images: Vec<ComposerImage>,
    ) -> RequestId {
        let request = RequestId::fresh();
        self.0
            .entry(run.to_owned())
            .or_default()
            .pending
            .push(PendingSteer {
                request,
                text,
                images,
                delivery: SteeringDelivery::Sending,
            });
        request
    }

    pub fn queued(&mut self, run: &str, request: RequestId, text: &str) {
        let messages = self.0.entry(run.to_owned()).or_default();
        if messages.settled.contains(&request) {
            return;
        }
        if let Some(entry) =
            messages.pending.iter_mut().find(|e| e.request == request)
        {
            if entry.delivery == SteeringDelivery::Sending {
                entry.delivery = SteeringDelivery::Queued;
            }
        } else {
            messages.pending.push(PendingSteer {
                request,
                text: text.to_owned(),
                images: Vec::new(),
                delivery: SteeringDelivery::Queued,
            });
        }
    }

    pub fn finish(
        &mut self,
        run: &str,
        request: RequestId,
        error: Option<&str>,
    ) {
        let messages = self.0.entry(run.to_owned()).or_default();
        messages.settled.insert(request);
        let Some(pos) =
            messages.pending.iter().position(|e| e.request == request)
        else {
            return;
        };
        if let Some(error) = error {
            let state = &mut messages.pending[pos].delivery;
            if matches!(
                state,
                SteeringDelivery::Sending | SteeringDelivery::Queued
            ) {
                *state = SteeringDelivery::Failed(error.to_owned());
            }
        } else {
            messages.pending.remove(pos);
        }
    }

    pub fn observe(&mut self, event: &RunEvent) {
        match event {
            RunEvent::Steered {
                run,
                request: Some(request),
                ..
            } => {
                self.finish(run.0.as_ref(), *request, None);
            }
            RunEvent::RunEnd {
                run,
                stop: StopReason::Cancelled,
                ..
            } => {
                if let Some(messages) = self.0.get_mut(run.0.as_ref()) {
                    for entry in &mut messages.pending {
                        if entry.delivery == SteeringDelivery::Queued {
                            entry.delivery = SteeringDelivery::Cancelled;
                            messages.settled.insert(entry.request);
                        }
                    }
                }
            }
            _ => {}
        }
    }

    pub fn pending(&self, run: &str) -> &[PendingSteer] {
        self.0.get(run).map_or(&[], |messages| &messages.pending)
    }

    pub fn take_undelivered(
        &mut self,
        run: &str,
        request: RequestId,
    ) -> Option<PendingSteer> {
        let messages = self.0.get_mut(run)?;
        let pos = messages.pending.iter().position(|entry| {
            entry.request == request
                && matches!(
                    entry.delivery,
                    SteeringDelivery::Cancelled | SteeringDelivery::Failed(_)
                )
        })?;
        Some(messages.pending.remove(pos))
    }
}

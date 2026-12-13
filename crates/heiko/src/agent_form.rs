//! Connects the bundled New Agent form to the trusted desktop confirmation.

use std::{
    collections::BTreeMap,
    sync::{Arc, Mutex, mpsc},
    time::Instant,
};

use heiko_ui::host::{Host, HostEventsTx, LocalEffectSession};
use heiko_ui_client::{
    binding::MountId,
    operation::{
        OperationId,
        create::{Outcome, Receipt, confirmation::Ticket},
    },
};
use heiko_ui_rune::{
    RuneShellState,
    shell::{
        AgentFormConnection,
        AgentFormSubmission,
        EffectDecision,
        EffectWindow,
    },
};
use rune::Waker;

struct Flow {
    session: Arc<LocalEffectSession>,
    submission: AgentFormSubmission,
    ticket: Ticket,
    deadline: Instant,
    confirming: bool,
}

pub struct Driver {
    pending: BTreeMap<OperationId, Flow>,
    tx: mpsc::Sender<(MountId, Receipt)>,
    rx: mpsc::Receiver<(MountId, Receipt)>,
}

impl Default for Driver {
    fn default() -> Self {
        let (tx, rx) = mpsc::channel();
        Self {
            pending: BTreeMap::new(),
            tx,
            rx,
        }
    }
}

impl Driver {
    pub fn poll(
        &mut self,
        state: &mut RuneShellState,
        host: &Arc<Host>,
        events: &HostEventsTx,
        wake: &Arc<Mutex<Option<Waker>>>,
    ) -> bool {
        let connection = state
            .uses_bundled_agent_form()
            .then(|| {
                events
                    .enable_bundled_agent_form()
                    .map(|(origin, pin)| AgentFormConnection { origin, pin })
            })
            .flatten();
        state.connect_agent_form(connection);

        let mut changed = false;
        let now = Instant::now();
        self.pending.retain(|id, flow| {
            if state.agent_form_has_connection(&flow.submission)
                && (flow.confirming || now < flow.deadline)
            {
                return true;
            }
            flow.session.disconnect();
            state.dismiss_effect_prompt(*id);
            changed |= state.report_agent_form(
                flow.submission.mount,
                &Receipt {
                    id: *id,
                    outcome: if flow.confirming {
                        Outcome::NeedsReview
                    } else {
                        Outcome::Rejected
                    },
                },
            );
            false
        });

        for submission in state.take_agent_form_submissions() {
            let id = submission.request.request().id;
            let session = Arc::new(events.effect_session(
                submission.origin.clone(),
                submission.owner.clone(),
                submission.mount,
            ));
            state.bind_effect_window(Some(EffectWindow {
                window: submission.owner.window,
                host: submission.origin.host.clone(),
                principal: submission.origin.principal.clone(),
            }));
            if let Ok(review) = session.review(submission.request.clone()) {
                let ticket = review.decision();
                let deadline = review.deadline;
                if state.present_effect_confirmation(review) {
                    self.pending.insert(
                        id,
                        Flow {
                            session,
                            submission,
                            ticket,
                            deadline,
                            confirming: false,
                        },
                    );
                    changed = true;
                    continue;
                }
            }
            changed |= state.report_agent_form(
                submission.mount,
                &Receipt {
                    id,
                    outcome: Outcome::Rejected,
                },
            );
        }

        for decision in state.take_effect_decisions() {
            let (ticket, confirm) = match decision {
                EffectDecision::Confirm(ticket) => (ticket, true),
                EffectDecision::Cancel(ticket) => (ticket, false),
            };
            let id = ticket.id();
            let Some(flow) = self.pending.get_mut(&id) else {
                continue;
            };
            if flow.confirming || flow.ticket != ticket {
                continue;
            }
            if confirm {
                flow.confirming = true;
                let session = flow.session.clone();
                let submission = flow.submission.clone();
                let tx = self.tx.clone();
                let wake = wake.clone();
                host.spawn(move |_| async move {
                    let receipt = session
                        .confirm_correlated(ticket, submission.request)
                        .await
                        .unwrap_or(Receipt {
                            id,
                            outcome: Outcome::NeedsReview,
                        });
                    if tx.send((submission.mount, receipt)).is_ok()
                        && let Ok(slot) = wake.lock()
                        && let Some(wake) = slot.as_ref()
                    {
                        wake();
                    }
                });
            } else {
                let _ = flow.session.cancel(ticket, &flow.submission.request);
                changed |= state.report_agent_form(
                    flow.submission.mount,
                    &Receipt {
                        id,
                        outcome: Outcome::Rejected,
                    },
                );
                self.pending.remove(&id);
            }
        }

        while let Ok((mount, receipt)) = self.rx.try_recv() {
            if let Some(flow) = self.pending.remove(&receipt.id)
                && mount == flow.submission.mount
            {
                changed |= state.report_agent_form(mount, &receipt);
            }
        }
        changed | state.open_created_agent_chat()
    }
}

impl Drop for Driver {
    fn drop(&mut self) {
        for flow in self.pending.values() {
            flow.session.disconnect();
        }
    }
}

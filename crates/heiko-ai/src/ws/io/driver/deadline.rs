//! One timer for the earliest live deadline. A completion may leave a
//! harmless early wakeup, never a per-request sleeper or a growing heap.

use tokio::time::{Instant, sleep_until};

use super::{Command, Connector, Driver, Input};

pub(super) const EXPIRED: &str = "inference deadline exceeded";

pub(super) async fn wait(deadline: Option<Instant>) {
    if let Some(at) = deadline {
        sleep_until(at).await;
    } else {
        std::future::pending().await
    }
}

impl<C: Connector> Driver<C> {
    /// Check active lanes and requests held behind a Lite interrupt only
    /// when the timer fires. The normal path for an untimed turn is O(1).
    pub(super) fn expire_due(&mut self) {
        let Some(at) = self.next_deadline else { return };
        let now = Instant::now();
        if now < at {
            return;
        }
        self.next_deadline = None;
        let mut expired = Vec::new();
        for (&lane, request) in &self.lanes {
            if let Some(at) = request.inner().deadline() {
                if at <= now {
                    expired.push(lane);
                } else {
                    schedule(&mut self.next_deadline, at);
                }
            }
        }
        for state in self.interrupting.values_mut() {
            if let Some(Command::Request { activity, .. }) = &state.pending
                && let Some(at) = activity.budget.deadline()
            {
                if at <= now {
                    state
                        .pending
                        .take()
                        .expect("pending request")
                        .reject(EXPIRED);
                } else {
                    schedule(&mut self.next_deadline, at);
                }
            }
        }
        for lane in expired {
            self.cut(lane, &Input::Expire);
        }
    }
}

pub(super) fn schedule(next: &mut Option<Instant>, at: Instant) {
    *next = Some(next.map_or(at, |previous| previous.min(at)));
}

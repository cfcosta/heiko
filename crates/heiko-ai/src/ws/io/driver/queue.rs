//! Bounded, nonblocking delivery. Account for all content in a batch
//! until its last event is read or discarded. Start and the terminal
//! event have reserved slots even when the consumer is asleep.

use std::{
    sync::{Arc, Mutex},
    time::Duration,
};

use serde_json::Value;
use tokio::sync::{OwnedSemaphorePermit, Semaphore, mpsc};

use super::Command;
use crate::{
    admission::Admission,
    event::AssistantEvent,
    message::Timestamp,
    retry::{AttemptBudget, Class, Quota, RetryRate, activity::Activity},
};

/// Admission and response limits for one transport. The number of open
/// lanes is independent of the number of idle sockets in the pool.
#[derive(Debug, Clone, Copy)]
pub struct QueueLimits {
    /// Extra inference attempts shared by the transport's lanes.
    pub retry_rate: Option<RetryRate>,
    pub max_lanes: usize,
    /// Callers waiting for a lane. Zero rejects excess calls immediately.
    pub max_waiting: usize,
    pub admission_timeout: Duration,
    pub events_per_response: usize,
    pub bytes_per_response: usize,
    pub total_queued_bytes: usize,
    /// Total incoming data for a turn, including unknown frames.
    pub max_turn_bytes: usize,
}

impl Default for QueueLimits {
    fn default() -> Self {
        Self {
            retry_rate: Some(RetryRate::default()),
            max_lanes: 256,
            max_waiting: 256,
            admission_timeout: Duration::from_secs(30),
            events_per_response: 1024,
            bytes_per_response: 16 * 1024 * 1024,
            total_queued_bytes: 128 * 1024 * 1024,
            max_turn_bytes: 64 * 1024 * 1024,
        }
    }
}

#[derive(Debug)]
pub(super) struct Queues {
    pub(super) limits: QueueLimits,
    pub(super) lanes: Admission,
    pub(super) quota: Quota,
    shared: Arc<Semaphore>,
}

impl Queues {
    pub(super) fn new(mut limits: QueueLimits) -> Self {
        limits.max_lanes =
            limits.max_lanes.clamp(1, (Semaphore::MAX_PERMITS - 8) / 4);
        Self {
            lanes: Admission::new(limits.max_lanes, limits.max_waiting),
            quota: Quota::new(limits.retry_rate),
            shared: Arc::new(Semaphore::new(
                limits.total_queued_bytes.min(Semaphore::MAX_PERMITS),
            )),
            limits,
        }
    }

    pub(super) fn channel(&self, cancel: &Ticket) -> (Events, Inbox) {
        let (tx, rx) = mpsc::channel(
            self.limits
                .events_per_response
                .min(Semaphore::MAX_PERMITS - 2)
                + 2,
        );
        let events = Events {
            tx,
            cancel: cancel.clone(),
            count: Arc::new(Semaphore::new(
                self.limits
                    .events_per_response
                    .min(Semaphore::MAX_PERMITS - 2),
            )),
            local: Arc::new(Semaphore::new(
                self.limits.bytes_per_response.min(Semaphore::MAX_PERMITS),
            )),
            shared: self.shared.clone(),
            max_turn_bytes: self.limits.max_turn_bytes,
        };
        (events, Inbox { rx, current: None })
    }
}

/// Reserve cancellation capacity before dispatch. The first side that
/// finishes releases it, even if the caller leaves a finished stream unread.
pub(super) type Ticket = Arc<Mutex<Option<mpsc::OwnedPermit<Command>>>>;

#[derive(Debug)]
struct Batch {
    events: std::vec::IntoIter<AssistantEvent>,
    _credits: [OwnedSemaphorePermit; 3],
}

#[derive(Debug)]
enum Queued {
    Control(AssistantEvent),
    /// Only a pre-stream refusal can offer a different transport.
    Refused {
        owner: u32,
        model: String,
        timestamp: Timestamp,
        class: Class,
        message: String,
    },
    Content(Batch),
}

#[derive(Debug)]
pub(super) struct Inbox {
    rx: mpsc::Receiver<Queued>,
    current: Option<Queued>,
}

impl Inbox {
    /// Decide before exposing any public event. An abandoned response
    /// never reserves another attempt or pays for an HTTP request.
    pub(super) async fn route(
        &mut self,
        budget: &AttemptBudget,
    ) -> Option<(Activity, u64)> {
        self.current = self.rx.recv().await;
        if let Some(Queued::Refused { owner, .. }) = &self.current {
            return budget.http_fallback(*owner);
        }
        None
    }

    pub(super) async fn recv(&mut self) -> Option<AssistantEvent> {
        if self.current.is_none() {
            self.current = self.rx.recv().await;
        }
        if let Some(Queued::Content(batch)) = &mut self.current {
            let event = batch.events.next();
            if batch.events.len() == 0 {
                self.current = None;
            }
            return event;
        }
        match self.current.take()? {
            Queued::Control(event) => Some(event),
            Queued::Refused {
                model,
                timestamp,
                class,
                message,
                ..
            } => {
                let [start, error] = AssistantEvent::failure(
                    model,
                    timestamp,
                    class,
                    message,
                    Default::default(),
                );
                self.current = Some(Queued::Control(error));
                Some(start)
            }
            Queued::Content(_) => unreachable!("handled above"),
        }
    }

    pub(super) fn close(&mut self) {
        self.rx.close();
    }
}

#[derive(Debug)]
pub(super) struct Events {
    tx: mpsc::Sender<Queued>,
    cancel: Ticket,
    count: Arc<Semaphore>,
    local: Arc<Semaphore>,
    shared: Arc<Semaphore>,
    pub(super) max_turn_bytes: usize,
}

impl Drop for Events {
    fn drop(&mut self) {
        self.cancel.lock().expect("not poisoned").take();
    }
}

impl Events {
    pub(super) fn is_closed(&self) -> bool {
        self.tx.is_closed()
    }

    pub(super) fn send(&self, event: AssistantEvent) {
        debug_assert!(payload(&event).is_none());
        self.control(Queued::Control(event));
    }

    pub(super) fn refused(
        &self,
        owner: u32,
        model: String,
        timestamp: Timestamp,
        class: Class,
        message: String,
    ) {
        self.control(Queued::Refused {
            owner,
            model,
            timestamp,
            class,
            message,
        });
    }

    fn control(&self, item: Queued) {
        let sent = self.tx.try_send(item);
        debug_assert!(!matches!(sent, Err(mpsc::error::TrySendError::Full(_))));
    }

    /// Combine only the events already in hand, with one reservation for
    /// the exact count and payload. No waiting for the next frame.
    pub(super) fn flush(
        &self,
        pending: &mut Vec<AssistantEvent>,
    ) -> Result<(), &'static str> {
        if pending.is_empty() || self.is_closed() {
            return Ok(());
        }
        let count = pending.len();
        let bytes = pending.iter().filter_map(payload).sum::<usize>();
        let take = |limit: &Arc<Semaphore>, amount: usize| {
            u32::try_from(amount)
                .ok()
                .and_then(|n| limit.clone().try_acquire_many_owned(n).ok())
                .ok_or("WebSocket consumer exceeded the response queue limit")
        };
        let credits = [
            take(&self.count, count)?,
            take(&self.local, bytes)?,
            take(&self.shared, bytes)?,
        ];
        let batch = Batch {
            events: std::mem::take(pending).into_iter(),
            _credits: credits,
        };
        if matches!(
            self.tx.try_send(Queued::Content(batch)),
            Err(mpsc::error::TrySendError::Full(_))
        ) {
            return Err("WebSocket consumer exceeded the response queue limit");
        }
        Ok(())
    }
}

/// Heap payload of a content event. Count strings retained by final
/// blocks as well as their deltas. Include JSON values and keys without
/// reserializing an entire tool call.
fn payload(event: &AssistantEvent) -> Option<usize> {
    let size = match event {
        AssistantEvent::Start { .. }
        | AssistantEvent::Done { .. }
        | AssistantEvent::Error { .. } => return None,
        AssistantEvent::TextStart { .. }
        | AssistantEvent::ThinkingStart { .. } => 0,
        AssistantEvent::TextDelta { delta, .. }
        | AssistantEvent::ThinkingDelta { delta, .. }
        | AssistantEvent::ToolCallDelta { delta, .. } => delta.capacity(),
        AssistantEvent::TextEnd { content, .. } => {
            content.text.capacity()
                + content.text_signature.as_ref().map_or(0, String::capacity)
        }
        AssistantEvent::ThinkingEnd { content, .. } => {
            content.thinking.capacity()
                + content
                    .thinking_signature
                    .as_ref()
                    .map_or(0, String::capacity)
        }
        AssistantEvent::ToolCallStart { id, name, .. } => {
            id.capacity() + name.capacity()
        }
        AssistantEvent::ToolCallEnd { tool_call, .. } => {
            tool_call.id.capacity()
                + tool_call.name.capacity()
                + tool_call
                    .arguments_error
                    .as_ref()
                    .map_or(0, String::capacity)
                + map_size(&tool_call.arguments)
        }
    };
    Some(size)
}

fn map_size(map: &serde_json::Map<String, Value>) -> usize {
    map.iter()
        .map(|(key, value)| {
            size_of::<String>() + key.capacity() + json_size(value)
        })
        .sum()
}

fn json_size(value: &Value) -> usize {
    size_of::<Value>()
        + match value {
            Value::String(s) => s.capacity(),
            Value::Array(list) => list.iter().map(json_size).sum(),
            Value::Object(map) => map_size(map),
            _ => 0,
        }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn data() -> Vec<AssistantEvent> {
        vec![
            AssistantEvent::TextDelta {
                index: 0,
                delta: "abc".into(),
            },
            AssistantEvent::TextDelta {
                index: 0,
                delta: "def".into(),
            },
        ]
    }

    #[test]
    fn charges_are_exact_even_on_a_partial_read_drop_and_refusal() {
        heiko_testing::block_on(async {
            let queues = Queues::new(QueueLimits {
                events_per_response: 2,
                total_queued_bytes: 6,
                bytes_per_response: 6,
                ..QueueLimits::default()
            });
            let (first, mut rx) = queues.channel(&Ticket::default());
            let (second, mut other) = queues.channel(&Ticket::default());
            first.flush(&mut data()).unwrap();
            assert_eq!(queues.shared.available_permits(), 0);
            assert!(second.flush(&mut data()).is_err());
            assert_eq!(second.local.available_permits(), 6);
            assert_eq!(second.count.available_permits(), 2);
            assert_eq!(rx.recv().await, Some(data().remove(0)));
            assert_eq!(queues.shared.available_permits(), 0);
            drop(rx);
            assert_eq!(queues.shared.available_permits(), 6);
            second.flush(&mut data()).unwrap();
            for event in data() {
                assert_eq!(other.recv().await, Some(event));
            }
            assert_eq!(queues.shared.available_permits(), 6);
            assert_eq!(second.count.available_permits(), 2);
        });
    }
}

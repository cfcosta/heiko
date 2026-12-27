//! Asking the model for a response, with retries: the loop's turns and
//! a plugin's own requests (`PluginCtx::ask`) read a response the same
//! way.

use std::time::Duration;

use heiko_ai::{history::Transcript, llm::EventStream};

use super::*;

/// How reading a response stream ended.
pub(crate) enum Streamed {
    /// With a terminal event: the message, and the class of its error
    /// (`Fatal` when it has none).
    Finished(AssistantMessage, Class),
    /// Cancelled first, with what had come.
    Cancelled(Accumulator),
    /// An event out of the stream's grammar, with what had come.
    BrokeGrammar(Accumulator),
    /// Without a terminal event, with what had come.
    NoTerminal(Accumulator),
}

/// A response stream being read: each event is accumulated as it comes.
pub(crate) struct Reading {
    stream: EventStream,
    accumulator: Accumulator,
    class: Class,
    stopped: Option<Stop>,
}

/// Why reading stopped before the stream's end.
#[derive(Clone, Copy)]
enum Stop {
    Cancelled,
    BrokeGrammar,
}

impl Reading {
    pub(crate) fn new(stream: EventStream) -> Self {
        Self {
            stream,
            accumulator: Accumulator::new(),
            class: Class::Fatal,
            stopped: None,
        }
    }

    /// The next event, accumulated. `None` once the stream ends or gave
    /// its terminal event, an event breaks its grammar, or `cancel`
    /// fires: [`Self::end`] says which. A stream left open after its
    /// terminal event is not read on, so nothing after it (a cancel, a
    /// steer) undoes a finished response.
    pub(crate) async fn next(
        &mut self,
        cancel: &CancellationToken,
    ) -> Option<AssistantEvent> {
        if self.stopped.is_some() || self.accumulator.is_finished() {
            return None;
        }
        let event = tokio::select! {
            biased;
            _ = cancel.cancelled() => {
                self.stopped = Some(Stop::Cancelled);
                return None;
            }
            event = self.stream.next() => event,
        }?;
        if let AssistantEvent::Error { class, .. } = &event {
            // Even an adapter that misclassifies a late failure cannot
            // replay visible text or a tool call to the subscriber.
            self.class = if self
                .accumulator
                .partial()
                .is_some_and(|m| !m.content.is_empty())
            {
                Class::Fatal
            } else {
                *class
            };
        }
        if self.accumulator.push(event.clone()).is_err() {
            self.stopped = Some(Stop::BrokeGrammar);
            return None;
        }
        Some(event)
    }

    /// How reading ended, once [`Self::next`] gave `None`.
    pub(crate) fn end(self) -> Streamed {
        match self.stopped {
            Some(Stop::Cancelled) => Streamed::Cancelled(self.accumulator),
            Some(Stop::BrokeGrammar) => {
                Streamed::BrokeGrammar(self.accumulator)
            }
            None if self.accumulator.is_finished() => Streamed::Finished(
                self.accumulator.finish().expect("finished"),
                self.class,
            ),
            None => Streamed::NoTerminal(self.accumulator),
        }
    }

    /// Reads to the end, unless `cancel` fires first.
    pub(crate) async fn read_all(
        mut self,
        cancel: &CancellationToken,
    ) -> Streamed {
        while self.next(cancel).await.is_some() {}
        self.end()
    }
}

pub(super) const TIMED_OUT: &str = "the run reached its time limit";

/// One absolute cutoff across warming up, retries and streaming.
pub(super) async fn expire(deadline: Option<Instant>) {
    match deadline {
        Some(at) => tokio::time::sleep_until(at).await,
        None => std::future::pending().await,
    }
}

/// Waits `delay` before a retry. False when `cancel` fires first.
pub(crate) async fn wait(cancel: &CancellationToken, delay: Duration) -> bool {
    backoff(cancel, delay, None).await.is_none()
}

async fn backoff(
    cancel: &CancellationToken,
    delay: Duration,
    deadline: Option<Instant>,
) -> Option<(&'static str, Ended)> {
    tokio::select! {
        biased;
        _ = cancel.cancelled() => Some((CANCELLED, Ended::Done(Class::Fatal))),
        _ = expire(deadline) => Some((TIMED_OUT, Ended::Timeout)),
        _ = tokio::time::sleep(delay) => None,
    }
}

/// What a response cut short by a steering message leaves: what had
/// finished in it, or an empty message that stops. Dropping the stream
/// stops it; the next request goes in full.
fn cut(
    reading: Reading,
    model: &str,
    timestamp: Timestamp,
) -> AssistantMessage {
    reading
        .accumulator
        .cut()
        .unwrap_or_else(|| AssistantMessage {
            content: Vec::new(),
            model: model.to_owned(),
            response_id: None,
            usage: Usage::default(),
            stop_reason: MessageStop::Stop,
            error_message: None,
            timestamp,
        })
}

/// Ends a partial message with an error of `reason`.
pub(super) fn finish(
    mut accumulator: Accumulator,
    model: &str,
    timestamp: Timestamp,
    reason: ErrorReason,
    message: &str,
) -> AssistantMessage {
    if accumulator.partial().is_none() {
        let _ = accumulator.push(AssistantEvent::Start {
            model: model.to_owned(),
            response_id: None,
            timestamp,
        });
    }
    let _ = accumulator.push(AssistantEvent::Error {
        reason,
        message: message.to_owned(),
        usage: Usage::default(),
        class: Class::Fatal,
    });
    accumulator
        .finish()
        .expect("an error event always finishes the stream")
}

/// What ended a response.
#[derive(Debug)]
pub(super) enum Ended {
    /// It ran its course, as `Class` says.
    Done(Class),
    /// A steering message cut it short: the next one the run reads.
    Cut(crate::agent::Prompt),
    /// The run's time budget ran out during inference.
    Timeout,
}

impl Ended {
    /// What a retry makes of it: a cut response is never asked again.
    pub(super) fn class(&self) -> Class {
        match self {
            Self::Done(class) => *class,
            Self::Cut(_) | Self::Timeout => Class::Fatal,
        }
    }
}

impl Runner {
    /// Give each new input independent attempts on the run's original
    /// clock. The runner also keeps an outer timer for custom adapters.
    pub(super) fn inference_budget(&self, started: Instant) -> AttemptBudget {
        let budget = AttemptBudget::new(self.retry);
        match self.limits.deadline(started) {
            Some(deadline) => budget.with_deadline(deadline),
            None => budget,
        }
    }

    /// Asks for a response, retrying failures classified as retryable
    /// with the run's policy. Returns the last response, what ended it,
    /// and what the attempts before it used: they are paid for too.
    pub(super) async fn respond(
        &mut self,
        transcript: &Transcript,
        turn: u32,
        started: Instant,
    ) -> (AssistantMessage, Ended, Usage) {
        let budget = self.inference_budget(started);
        let mut spent = Usage::default();
        loop {
            let (message, mut ended) =
                self.respond_once(transcript, &budget).await;
            let Some(delay) =
                budget.retry(ended.class(), heiko_ai::retry::jitter())
            else {
                if let Ended::Done(class) = &mut ended {
                    if !budget.can_repair() {
                        *class = Class::Fatal;
                    } else if message.content.is_empty()
                        && is_context_overflow(&message)
                    {
                        *class = Class::ContextOverflow;
                    }
                }
                return (message, ended, spent);
            };
            spent += &message.usage;
            self.emit(RunEvent::Retry {
                run: self.run.clone(),
                turn,
                attempt: budget.number(),
                delay,
                error: message.error_message.clone().unwrap_or_default(),
            })
            .await;
            let retry = backoff(&self.cancel, delay, budget.deadline()).await;
            if let Some((reason, ended)) = retry {
                let model = self.session.settings().model.clone();
                let aborted = finish(
                    Accumulator::new(),
                    &model,
                    (self.clock)(),
                    ErrorReason::Aborted,
                    reason,
                );
                return (aborted, ended, spent);
            }
        }
    }

    /// Streams one response, emitting its deltas. A cancel drops the
    /// stream and ends the message as aborted.
    async fn respond_once(
        &mut self,
        transcript: &Transcript,
        budget: &AttemptBudget,
    ) -> (AssistantMessage, Ended) {
        let timestamp = (self.clock)();
        if budget.expired() {
            return (
                finish(
                    Accumulator::new(),
                    &self.session.settings().model,
                    timestamp,
                    ErrorReason::Aborted,
                    TIMED_OUT,
                ),
                Ended::Timeout,
            );
        }
        let expired = expire(budget.deadline());
        tokio::pin!(expired);
        let stream =
            self.session.respond_history(transcript, timestamp, budget);
        let model = self.session.settings().model.clone();
        let mut reading = Reading::new(stream);
        let mut call_id = String::new();
        while !reading.accumulator.is_finished() {
            // A steering message cuts the response short: the person
            // should not wait for the rest of an answer they moved on
            // from (Codex's instant interrupt).
            let event = tokio::select! {
                biased;
                _ = &mut expired, if !self.cancel.is_cancelled() => {
                    let message = finish(reading.accumulator, &model, timestamp, ErrorReason::Aborted, TIMED_OUT);
                    return (message, Ended::Timeout);
                }
                event = reading.next(&self.cancel) => event,
                Some(text) = self.steering.recv() => {
                    return (cut(reading, &model, timestamp), Ended::Cut(text));
                }
            };
            let Some(event) = event else {
                break;
            };
            match event {
                AssistantEvent::TextDelta { delta, .. } => {
                    self.emit(RunEvent::TextDelta {
                        run: self.run.clone(),
                        delta,
                    })
                    .await
                }
                AssistantEvent::ThinkingDelta { delta, .. } => {
                    self.emit(RunEvent::ThinkingDelta {
                        run: self.run.clone(),
                        delta,
                    })
                    .await
                }
                AssistantEvent::ToolCallStart { id, .. } => call_id = id,
                AssistantEvent::ToolCallDelta { delta, .. } => {
                    self.emit(RunEvent::ToolCallDelta {
                        run: self.run.clone(),
                        call_id: call_id.clone(),
                        json_fragment: delta,
                    })
                    .await
                }
                _ => {}
            }
        }
        let streamed = reading.end();
        let (accumulator, reason, text) = match streamed {
            Streamed::Finished(message, class) => {
                return (message, Ended::Done(class));
            }
            Streamed::Cancelled(accumulator) => {
                (accumulator, ErrorReason::Aborted, CANCELLED)
            }
            Streamed::BrokeGrammar(accumulator) => (
                accumulator,
                ErrorReason::Error,
                "the model's response broke the event grammar",
            ),
            Streamed::NoTerminal(accumulator) => (
                accumulator,
                ErrorReason::Error,
                "the model's response ended without a terminal event",
            ),
        };
        (
            finish(accumulator, &model, timestamp, reason, text),
            Ended::Done(Class::Fatal),
        )
    }

    /// Fails every call of a response cut off by the output limit.
    pub(super) async fn fail_truncated(
        &mut self,
        calls: &[MessageToolCall],
    ) -> Vec<ToolResultMessage> {
        let mut results = Vec::new();
        for call in calls {
            let args = Value::Object(call.arguments.clone());
            self.emit_start(&call.id, &call.name, args, None).await;
            let output = ToolOutput::text(format!(
                "Tool call \"{}\" {TRUNCATED}",
                call.name
            ));
            self.emit_end(&call.id, &output, true, None).await;
            results.push(self.result_message(call, output, true));
        }
        results
    }
}

#[cfg(test)]
mod tests {
    use futures_util::{StreamExt, stream};
    use heiko_ai::event::DoneReason;

    use super::*;

    #[test]
    fn backoff_stops_at_the_original_deadline_even_when_a_retry_is_due() {
        heiko_testing::block_on(async {
            let start = Instant::now();
            let deadline = start + Duration::from_secs(5);
            let cancel = CancellationToken::new();
            assert!(
                backoff(&cancel, Duration::from_secs(2), Some(deadline))
                    .await
                    .is_none()
            );
            let left = deadline - Instant::now();
            assert!(matches!(
                backoff(&cancel, left, Some(deadline)).await,
                Some((TIMED_OUT, Ended::Timeout))
            ));
            assert!(start.elapsed() <= Duration::from_millis(5001));
        });
    }

    /// A stream that stays open after its terminal event is read up to
    /// that event: a cancel or a steer that comes later finds a finished
    /// response, not one to abort or cut short.
    #[test]
    fn reading_ends_at_the_terminal_event() {
        let events = vec![
            AssistantEvent::Start {
                model: "m".into(),
                response_id: None,
                timestamp: 0,
            },
            AssistantEvent::Done {
                reason: DoneReason::Length,
                usage: Usage::default(),
                response_id: Some("r".into()),
            },
        ];
        let stream = stream::iter(events).chain(stream::pending()).boxed();
        heiko_testing::block_on(async {
            let cancel = CancellationToken::new();
            let mut reading = Reading::new(stream);
            assert!(reading.next(&cancel).await.is_some());
            assert!(reading.next(&cancel).await.is_some());
            cancel.cancel();
            assert!(reading.next(&cancel).await.is_none());
            let Streamed::Finished(message, _) = reading.end() else {
                panic!("the response finished before the cancel");
            };
            assert_eq!(message.stop_reason, MessageStop::Length);
        });
    }
}

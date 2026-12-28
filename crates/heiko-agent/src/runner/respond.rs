//! Drive one logical inference call for both agent turns and plugin requests.

use std::{
    convert::Infallible,
    future::poll_fn,
    task::{Context, Poll},
    time::Duration,
};

use heiko_ai::{
    call::{Effect, End, InferenceCall, Input},
    event::{Accumulator, Delta},
    history::Transcript,
    llm::EventStream,
};

use super::*;
use crate::agent::Prompt;

pub(super) const TIMED_OUT: &str = "the run reached its time limit";

pub(super) async fn expire(deadline: Option<Instant>) {
    match deadline {
        Some(at) => tokio::time::sleep_until(at).await,
        None => std::future::pending().await,
    }
}

/// The effects that differ between a live turn and a collecting caller.
pub(crate) trait Caller {
    type Error;
    async fn send(
        &mut self,
        budget: &AttemptBudget,
    ) -> Result<EventStream, Self::Error>;
    async fn retry(
        &mut self,
        attempt: u32,
        delay: Duration,
        previous: &AssistantMessage,
    );
    async fn emit(&mut self, _delta: Delta<'_>) {}
    fn poll_steer(&mut self, _: &mut Context<'_>) -> Poll<Option<Prompt>> {
        Poll::Pending
    }
}

pub(crate) struct Reply<T = Accumulator> {
    pub answer: T,
    pub end: End,
    pub(super) spent: Usage,
    pub(super) steer: Option<Prompt>,
}

pub(crate) async fn drive<C: Caller>(
    caller: &mut C,
    budget: AttemptBudget,
    cancel: &CancellationToken,
) -> Result<Reply, C::Error> {
    let expired = expire(budget.deadline());
    let cancelled = cancel.cancelled();
    tokio::pin!(expired, cancelled);
    let mut call = InferenceCall::new(budget);
    let mut stream = None;
    const MAX_READY_EVENTS: usize = 128;
    let mut ready = 0;
    let mut steer = None;
    let mut input = if cancel.is_cancelled() {
        Input::Cancel
    } else {
        Input::Ready
    };
    loop {
        match call.advance(input) {
            Effect::Send => {
                ready = 0;
                stream = Some(caller.send(call.budget()).await?);
            }
            Effect::Emit(delta) => caller.emit(delta).await,
            Effect::Read => {}
            Effect::Retry {
                attempt,
                delay,
                at,
                previous,
            } => {
                drop(stream.take());
                caller.retry(attempt, delay, previous).await;
                input = backoff(cancel, at, call.budget().deadline()).await;
                continue;
            }
            Effect::Finish(end) => {
                let (answer, spent) = call.into_parts();
                return Ok(Reply {
                    answer,
                    spent,
                    end,
                    steer,
                });
            }
            Effect::Ignore => {
                unreachable!("driver only advances the current stream")
            }
        }
        // A ready stream wins over steering for at most one burst. Yield
        // even with a custom stream that does no IO or scheduling of its own.
        if ready == MAX_READY_EVENTS {
            tokio::task::yield_now().await;
        }
        let source = stream.as_mut().expect("sent");
        input = poll_fn(|cx| {
            if cancel.is_cancelled() {
                return Poll::Ready(Input::Cancel);
            }
            if expired.as_mut().poll(cx).is_ready() {
                return Poll::Ready(Input::Deadline);
            }
            if ready == MAX_READY_EVENTS {
                ready = 0;
                if let Poll::Ready(Some(prompt)) = caller.poll_steer(cx) {
                    steer = Some(prompt);
                    return Poll::Ready(Input::Cut);
                }
            }
            if let Poll::Ready(event) = source.as_mut().poll_next(cx) {
                ready += 1;
                return Poll::Ready(event.map_or(Input::Closed, Input::Event));
            }
            ready = 0;
            // Register a wakeup only when the stream actually blocks.
            if cancelled.as_mut().poll(cx).is_ready() {
                return Poll::Ready(Input::Cancel);
            }
            if let Poll::Ready(Some(prompt)) = caller.poll_steer(cx) {
                steer = Some(prompt);
                return Poll::Ready(Input::Cut);
            }
            Poll::Pending
        })
        .await;
    }
}

async fn backoff(
    cancel: &CancellationToken,
    at: Instant,
    deadline: Option<Instant>,
) -> Input {
    tokio::select! {
        biased;
        _ = cancel.cancelled() => Input::Cancel,
        _ = expire(deadline) => Input::Deadline,
        _ = async {
            if at <= Instant::now() {
                // Give cancellation and other tasks a turn without adding a timer tick.
                tokio::task::yield_now().await;
            } else {
                tokio::time::sleep_until(at).await;
            }
        } => Input::Ready,
    }
}

struct Turn<'a> {
    runner: &'a mut Runner,
    transcript: &'a Transcript,
    turn: u32,
    timestamp: Option<Timestamp>,
}

impl Caller for Turn<'_> {
    type Error = Infallible;

    async fn send(
        &mut self,
        budget: &AttemptBudget,
    ) -> Result<EventStream, Self::Error> {
        let timestamp = (self.runner.sink.clock)();
        self.timestamp = Some(timestamp);
        Ok(self.runner.session.respond_history(
            self.transcript,
            timestamp,
            budget,
        ))
    }

    fn poll_steer(&mut self, cx: &mut Context<'_>) -> Poll<Option<Prompt>> {
        self.runner.sink.steering.poll_recv(cx)
    }

    async fn retry(
        &mut self,
        attempt: u32,
        delay: Duration,
        previous: &AssistantMessage,
    ) {
        self.timestamp = None;
        self.runner
            .sink
            .emit(RunEvent::Retry {
                run: self.runner.sink.run.clone(),
                turn: self.turn,
                attempt,
                delay,
                error: previous.error_message.clone().unwrap_or_default(),
            })
            .await;
    }

    async fn emit(&mut self, delta: Delta<'_>) {
        let run = self.runner.sink.run.clone();
        let event = match delta {
            Delta::Text { delta, .. } => RunEvent::TextDelta { run, delta },
            Delta::Thinking { delta, .. } => {
                RunEvent::ThinkingDelta { run, delta }
            }
            Delta::ToolCall { id, delta, .. } => RunEvent::ToolCallDelta {
                run,
                call_id: id.to_owned(),
                json_fragment: delta,
            },
        };
        self.runner.sink.emit(event).await;
    }
}

impl Runner {
    pub(super) fn inference_budget(&self, started: Instant) -> AttemptBudget {
        let budget = AttemptBudget::new(self.retry);
        match self.limits.deadline(started) {
            Some(deadline) => budget.with_deadline(deadline),
            None => budget,
        }
    }

    pub(super) async fn respond(
        &mut self,
        transcript: &Transcript,
        turn: u32,
        started: Instant,
    ) -> Reply<AssistantMessage> {
        let cancel = self.sink.cancel.clone();
        let budget = self.inference_budget(started);
        let mut request = Turn {
            runner: self,
            transcript,
            turn,
            timestamp: None,
        };
        let Ok(Reply {
            answer,
            spent,
            end,
            steer,
        }) = drive(&mut request, budget, &cancel).await;
        // A steer keeps completed calls. Other interruptions keep the
        // partial response for diagnostics and forbid tool execution.
        let mut answer = match end {
            End::Cut => answer.cut(),
            End::Response | End::ContextOverflow => {
                Some(answer.finish().expect("validated terminal"))
            }
            _ => answer.into_partial(),
        }
        .unwrap_or_else(|| AssistantMessage {
            content: Vec::new(),
            model: request.runner.session.settings().model.clone(),
            response_id: None,
            usage: Usage::default(),
            stop_reason: MessageStop::Stop,
            error_message: None,
            timestamp: request
                .timestamp
                .unwrap_or_else(|| (request.runner.sink.clock)()),
        });
        let failure = match end {
            End::Response | End::ContextOverflow | End::Cut => None,
            End::Cancelled => Some((MessageStop::Aborted, CANCELLED)),
            End::Deadline => Some((MessageStop::Aborted, TIMED_OUT)),
            End::Invalid { .. } => Some((
                MessageStop::Error,
                "the model's response broke the event grammar",
            )),
            End::MissingTerminal => Some((
                MessageStop::Error,
                "the model's response ended without a terminal event",
            )),
        };
        if let Some((reason, text)) = failure {
            answer.stop_reason = reason;
            answer.error_message = Some(text.to_owned());
        }
        Reply {
            answer,
            end,
            spent,
            steer,
        }
    }

    /// Fails every call of a response cut off by the output limit.
    pub(super) async fn fail_truncated(
        &mut self,
        tools: &PendingTools,
    ) -> Vec<ToolOutcome> {
        let mut results = Vec::with_capacity(tools.count());
        for call in tools.answer().tool_calls() {
            let args = Value::Object(call.arguments.clone());
            self.emit_start(&call.id, &call.name, args, None).await;
            let output = ToolOutput::text(format!(
                "Tool call \"{}\" {TRUNCATED}",
                call.name
            ));
            self.emit_end(&call.id, &output, true, None).await;
            results.push(self.outcome(output, true));
        }
        results
    }
}

#[cfg(test)]
mod tests {
    use futures_util::{StreamExt, stream};
    use heiko_ai::event::{AssistantEvent, DoneReason};

    use super::*;

    #[test]
    fn a_due_retry_yields_without_adding_a_timer_tick() {
        heiko_testing::block_on(async {
            let start = Instant::now();
            let cancel = CancellationToken::new();
            assert!(matches!(
                backoff(&cancel, start, None).await,
                Input::Ready
            ));
            assert_eq!(Instant::now(), start);
            let mut due = std::pin::pin!(backoff(&cancel, start, None));
            assert!(
                futures_util::FutureExt::now_or_never(due.as_mut()).is_none()
            );
            cancel.cancel();
            assert!(matches!(due.await, Input::Cancel));
            assert_eq!(Instant::now(), start);
        });
    }

    #[test]
    fn backoff_stops_at_the_original_deadline_even_when_a_retry_is_due() {
        heiko_testing::block_on(async {
            let start = Instant::now();
            let deadline = start + Duration::from_secs(5);
            let cancel = CancellationToken::new();
            assert!(matches!(
                backoff(
                    &cancel,
                    start + Duration::from_secs(2),
                    Some(deadline)
                )
                .await,
                Input::Ready
            ));
            assert!(matches!(
                backoff(&cancel, deadline, Some(deadline)).await,
                Input::Deadline
            ));
            assert!(start.elapsed() <= Duration::from_millis(5001));
        });
    }

    struct Once(Option<EventStream>, Option<Prompt>);
    impl Caller for Once {
        type Error = Infallible;
        async fn send(
            &mut self,
            _: &AttemptBudget,
        ) -> Result<EventStream, Self::Error> {
            Ok(self.0.take().expect("one request"))
        }
        fn poll_steer(&mut self, _: &mut Context<'_>) -> Poll<Option<Prompt>> {
            Poll::Ready(self.1.take())
        }

        async fn retry(&mut self, _: u32, _: Duration, _: &AssistantMessage) {
            panic!("unexpected retry")
        }
    }

    fn ready_stream(
        mut on_delta: impl FnMut() + Send + 'static,
    ) -> EventStream {
        stream::iter([
            AssistantEvent::Start {
                model: "m".into(),
                timestamp: 0,
                response_id: None,
            },
            AssistantEvent::TextStart { index: 0 },
        ])
        .chain(stream::iter((0..4096).map(move |_| {
            on_delta();
            AssistantEvent::TextDelta {
                index: 0,
                delta: "a".into(),
            }
        })))
        .boxed()
    }

    #[test]
    fn a_queued_steer_can_interrupt_a_ready_stream() {
        heiko_testing::block_on(async {
            let cancel = CancellationToken::new();
            let mut once = Once(Some(ready_stream(|| {})), Some("stop".into()));
            let Ok(reply) =
                drive(&mut once, AttemptBudget::default(), &cancel).await;
            assert_eq!(reply.end, End::Cut);
            assert_eq!(reply.steer.unwrap().text, "stop");
            let n = reply.answer.cut().unwrap().text().len();
            assert!((1..4096).contains(&n), "{n}");
        });
    }

    /// Even a third-party stream implemented as a ready iterator must
    /// give the task that requested cancellation a chance to run.
    #[test]
    fn a_ready_stream_yields_to_cancellation() {
        heiko_testing::block_on(async {
            let cancel = CancellationToken::new();
            let token = cancel.clone();
            let (started, first) = tokio::sync::oneshot::channel();
            let stopped = tokio::spawn(async move {
                first.await.unwrap();
                token.cancel();
            });
            let mut started = Some(started);
            let stream = ready_stream(move || {
                if let Some(tx) = started.take() {
                    tx.send(()).unwrap();
                }
            });
            let mut once = Once(Some(stream), None);
            let Ok(reply) =
                drive(&mut once, AttemptBudget::default(), &cancel).await;
            stopped.await.unwrap();
            assert_eq!(reply.end, End::Cancelled);
            let n = reply.answer.partial().unwrap().text().len();
            assert!((1..4096).contains(&n), "{n}");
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
        heiko_testing::block_on(async {
            let cancel = CancellationToken::new();
            let token = cancel.clone();
            let stream = stream::iter(events)
                .inspect(move |e| {
                    if matches!(e, AssistantEvent::Done { .. }) {
                        token.cancel();
                    }
                })
                .chain(stream::pending())
                .boxed();
            let mut once = Once(Some(stream), None);
            let Ok(reply) =
                drive(&mut once, AttemptBudget::default(), &cancel).await;
            assert!(cancel.is_cancelled());
            assert_eq!(reply.end, End::Response);
            let message = reply.answer.finish().unwrap();
            assert_eq!(message.stop_reason, MessageStop::Length);
        });
    }
}

//! One request in flight on a lane, as the driver sees it: waiting for
//! the lane to send it, sent on a connection, holding a server error
//! while the lane decides whether to resend, and over. The driver drops
//! a request once it is over, which is exactly when the lane is free
//! again: a request whose caller saw `Done` has told the lane it
//! completed, and one whose caller saw `Error` has failed there.

#[cfg(test)]
mod tests;

use serde_json::Value;
use statig::prelude::*;
use tokio::time::Instant;

use super::{deadline::EXPIRED, queue::Events};
use crate::{
    event::{AssistantEvent, ErrorReason, Grammar, GrammarError},
    message::{AssistantBlock, Timestamp, Usage},
    refusal::Refusal,
    responses::{input::completed_items, stream::StreamProcessor},
    retry::{AttemptOutcome, Class, activity::Activity},
    ws::{
        io::connection::SocketError,
        proto::{lane, pool::ConnectionId},
    },
};

/// What a request keeps across its attempts.
pub(super) struct Request {
    activity: Activity,
    remaining: usize,
    events: Events,
    model: String,
    timestamp: Timestamp,
    /// Whether the caller has seen `Start`.
    start_sent: bool,
    /// Whether the request went as Responses Lite, whose response the
    /// server can stop.
    lite: bool,
}

/// One attempt's stream, from the connection it was sent on.
pub(super) struct Attempt {
    processor: StreamProcessor,
    grammar: Grammar,
    blocks: Vec<AssistantBlock>,
}

impl Attempt {
    /// Validate borrowed fragments. Only authoritative blocks belong to
    /// the next request, including any corrected arguments or signatures.
    fn record(&mut self, event: &AssistantEvent) -> Result<(), GrammarError> {
        self.grammar.check(event)?;
        self.blocks.push(match event {
            AssistantEvent::TextEnd { content, .. } => {
                AssistantBlock::Text(content.clone())
            }
            AssistantEvent::ThinkingEnd { content, .. } => {
                AssistantBlock::Thinking(content.clone())
            }
            AssistantEvent::ToolCallEnd { tool_call, .. } => {
                AssistantBlock::ToolCall(tool_call.clone())
            }
            _ => return Ok(()),
        });
        Ok(())
    }
}

/// What happens to a request.
pub(super) enum Input<'a> {
    /// The lane sent it, or sent it again, on this connection.
    Sent(ConnectionId),
    /// A frame of its response arrived.
    Frames(&'a [(Value, usize)]),
    /// The lane gave up after dispatch or rejected a recovery.
    Failed(Option<SocketError>),
    /// The connection was refused before the request could be sent.
    Refused(&'a Refusal, Option<std::time::Duration>, Option<u64>),
    /// Its absolute deadline elapsed while the caller could still be reading.
    Expire,
    /// The caller cancelled it.
    Cancel,
}

/// What the driver must do after an [`Input`].
#[derive(Default)]
pub(super) struct Effects {
    /// Events for the lane, in order.
    pub(super) lane: Vec<lane::Event>,
    /// A cancelled attempt whose response is still streaming.
    pub(super) cut: Option<Cut>,
    pub(super) abort: bool,
    pub(super) progress: bool,
    pub(super) refusal: Option<Refusal>,
    pending: Vec<AssistantEvent>,
}

/// A cancelled response still streaming on `on`: the driver stops it on
/// the server with `interrupt`, its id, or closes the connection.
pub(super) struct Cut {
    pub(super) on: ConnectionId,
    pub(super) interrupt: Option<String>,
    pub(super) work: crate::retry::InFlight,
}

impl Request {
    pub(super) fn new(
        events: Events,
        model: String,
        timestamp: Timestamp,
        lite: bool,
        activity: Activity,
    ) -> Self {
        Self {
            activity,
            remaining: events.max_turn_bytes,
            events,
            model,
            timestamp,
            start_sent: false,
            lite,
        }
    }

    pub(super) fn deadline(&self) -> Option<Instant> {
        self.activity.budget.deadline()
    }

    /// Whether its caller dropped the response.
    pub(super) fn abandoned(&self) -> bool {
        self.events.is_closed()
    }

    fn attempt(&mut self) -> Attempt {
        self.activity.dispatch();
        Attempt {
            processor: StreamProcessor::new(self.model.clone(), self.timestamp),
            grammar: Grammar::default(),
            blocks: Vec::new(),
        }
    }

    /// Sends `event` to the caller, dropping repeated `Start`s: the
    /// processor emits `Start` before anything else, even when the first
    /// frame is an error, so every stream the caller sees begins with
    /// one, and a resent attempt's is not news.
    fn send(&mut self, event: AssistantEvent) {
        if matches!(event, AssistantEvent::Start { .. }) {
            if self.start_sent {
                return;
            }
            self.start_sent = true;
        }
        self.events.send(event);
    }

    fn abort(
        &mut self,
        context: &mut Effects,
        reason: &'static str,
        usage: Usage,
    ) -> Outcome<State> {
        self.activity.finish(AttemptOutcome::Interrupted);
        for event in AssistantEvent::failure(
            self.model.clone(),
            self.timestamp,
            Class::Fatal,
            reason.to_owned(),
            usage,
        ) {
            self.send(event);
        }
        context.abort = true;
        Transition(State::over())
    }

    /// Ends the request with `refusal`'s error.
    fn refuse(
        &mut self,
        refusal: &Refusal,
        retry_after: Option<std::time::Duration>,
        generation: Option<u64>,
    ) {
        self.activity.finish_with(|attempt| {
            attempt.refusal(refusal);
            attempt.hint(retry_after);
            // Never suppress an earlier stream's start to switch transports.
            if !self.start_sent {
                attempt.upgrade_generation = generation;
            }
            AttemptOutcome::Rejected(refusal.class())
        });
        if self.start_sent {
            self.send(AssistantEvent::Error {
                reason: ErrorReason::Error,
                message: refusal.message.clone(),
                usage: Usage::default(),
                class: refusal.class(),
            });
        } else {
            self.events.refused(
                self.activity.number,
                self.model.clone(),
                self.timestamp,
                refusal.class(),
                refusal.message.clone(),
            );
        }
    }

    /// Ends the request as `attempt`'s stream stands.
    fn close(&mut self, attempt: &mut Attempt, error: Option<SocketError>) {
        self.activity.finish(match error {
            // Only these local checks prove there was no write.
            Some(SocketError::RequestTooLarge | SocketError::QueueFull) => {
                AttemptOutcome::Rejected(Class::Fatal)
            }
            _ => AttemptOutcome::Interrupted,
        });
        let events = match error {
            Some(error) => attempt.processor.fail(error.to_string()),
            None => attempt.processor.close(),
        };
        for event in events {
            self.send(event);
        }
    }
}

#[state_machine(initial = "State::waiting()")]
impl Request {
    /// Submitted, not sent yet.
    #[state]
    fn waiting(
        &mut self,
        event: &Input<'_>,
        context: &mut Effects,
    ) -> Outcome<State> {
        match event {
            Input::Expire => self.abort(context, EXPIRED, Usage::default()),
            Input::Sent(on) => Transition(State::sent(*on, self.attempt())),
            Input::Frames(_) => Handled,
            Input::Refused(refusal, retry_after, generation) => {
                self.refuse(refusal, *retry_after, *generation);
                Transition(State::over())
            }
            Input::Failed(error) => {
                let mut attempt = self.attempt();
                self.close(&mut attempt, *error);
                Transition(State::over())
            }
            Input::Cancel => Transition(State::over()),
        }
    }

    /// Sent on `on`, its response streaming or yet to start.
    #[state]
    fn sent(
        &mut self,
        on: &mut ConnectionId,
        attempt: &mut Attempt,
        context: &mut Effects,
        event: &Input<'_>,
    ) -> Outcome<State> {
        match event {
            Input::Sent(again) => {
                Transition(State::sent(*again, self.attempt()))
            }
            Input::Frames(frames) => {
                for (frame, bytes) in *frames {
                    self.activity.received(*bytes);
                    let Some(remaining) = self.remaining.checked_sub(*bytes)
                    else {
                        return self.abort(
                            context,
                            "WebSocket response exceeded its total byte limit",
                            attempt.processor.usage(),
                        );
                    };
                    self.remaining = remaining;
                    match frame["type"].as_str() {
                        Some(
                            "response.interrupt.accepted"
                            | "response.interrupt.failed",
                        ) => continue,
                        Some(
                            "error" | "response.failed" | "response.incomplete",
                        ) => {
                            context.refusal = Refusal::from_frame(frame);
                        }
                        _ => {}
                    }
                    let outcome = self.frame(attempt, context, frame);
                    // The entire batch predates any follow-up or recovery.
                    if !matches!(outcome, Handled) {
                        return outcome;
                    }
                }
                match self.events.flush(&mut context.pending) {
                    Ok(()) => Handled,
                    Err(reason) => {
                        self.abort(context, reason, attempt.processor.usage())
                    }
                }
            }
            Input::Refused(refusal, retry_after, generation) => {
                self.refuse(refusal, *retry_after, *generation);
                Transition(State::over())
            }
            Input::Failed(error) => {
                self.close(attempt, *error);
                Transition(State::over())
            }
            // Its terminal frame has not come, or it would not be here.
            Input::Cancel | Input::Expire => {
                context.cut = Some(Cut {
                    on: *on,
                    work: self.activity.handoff(),
                    interrupt: attempt
                        .processor
                        .response_id()
                        .filter(|_| self.lite)
                        .map(str::to_owned),
                });
                if matches!(event, Input::Expire) {
                    self.abort(context, EXPIRED, attempt.processor.usage())
                } else {
                    Transition(State::over())
                }
            }
        }
    }

    /// Answered on `on` with `error`, held back while the lane decides
    /// whether to send it again.
    #[state]
    fn held(
        &mut self,
        error: &mut AssistantEvent,
        event: &Input<'_>,
    ) -> Outcome<State> {
        match event {
            Input::Sent(on) => {
                if self.activity.recover() {
                    Transition(State::sent(*on, self.attempt()))
                } else {
                    self.send(error.clone());
                    Transition(State::over())
                }
            }
            Input::Frames(_) => Handled,
            Input::Failed(_) | Input::Expire => {
                self.send(error.clone());
                Transition(State::over())
            }
            Input::Refused(refusal, retry_after, generation) => {
                self.refuse(refusal, *retry_after, *generation);
                Transition(State::over())
            }
            Input::Cancel => Transition(State::over()),
        }
    }

    /// Done: the caller has its terminal event, and the lane is free.
    #[state]
    fn over() -> Outcome<State> {
        Handled
    }
}

impl Request {
    /// Takes one frame of `attempt`'s response.
    fn frame(
        &mut self,
        attempt: &mut Attempt,
        context: &mut Effects,
        frame: &Value,
    ) -> Outcome<State> {
        let events = attempt.processor.push(frame);
        if attempt.processor.accepted() && self.activity.acknowledge() {
            // An acknowledgement disallows replay, even without content.
            context.lane.push(lane::Event::Output);
            context.progress = true;
        }
        for event in events {
            if attempt.record(&event).is_err() {
                return self.abort(
                    context,
                    "invalid WebSocket event sequence",
                    attempt.processor.usage(),
                );
            }
            if let AssistantEvent::Error { usage, .. }
            | AssistantEvent::Done { usage, .. } = &event
                && let Err(reason) = self.events.flush(&mut context.pending)
            {
                // Retain a terminal usage report even if its preceding
                // content exceeded the queue bound.
                return self.abort(context, reason, usage.clone());
            }
            match event {
                AssistantEvent::Error { class, .. } => {
                    let code = attempt.processor.error_code();
                    self.activity.finish_with(|record| {
                        record.status = attempt.processor.error_status;
                        record.request_id =
                            frame["request_id"].as_str().map(str::to_owned);
                        record.stream_error(
                            class,
                            code,
                            context.refusal.as_ref(),
                        )
                    });
                    context.lane.push(lane::Event::ServerError {
                        code: code
                            .filter(|_| self.activity.budget.can_recover())
                            .map(str::to_owned),
                    });
                    return Transition(State::held(event));
                }
                AssistantEvent::Done {
                    ref response_id, ..
                } => {
                    context.lane.push(lane::Event::Completed {
                        response_id: response_id.clone().unwrap_or_default(),
                        output_items: completed_items(
                            response_id.as_deref(),
                            &attempt.blocks,
                        ),
                    });
                    self.activity.finish(AttemptOutcome::Completed);
                    self.send(event);
                    return Transition(State::over());
                }
                _ => {
                    let start = matches!(event, AssistantEvent::Start { .. });
                    if !start && self.activity.acknowledge() {
                        context.lane.push(lane::Event::Output);
                        context.progress = true;
                    }
                    context.progress |= self.activity.observe(&event);
                    if start {
                        self.send(event);
                    } else {
                        context.pending.push(event);
                    }
                }
            }
        }
        Handled
    }
}

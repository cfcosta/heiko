//! Drive a pure inference turn over demand-driven HTTP frames.

use std::{
    sync::{Arc, Mutex},
    time::Duration,
};

use futures_util::{FutureExt, StreamExt, stream};

use super::{
    Prepared,
    SseParser,
    SseTurn,
    rejection::{Failure, post_delivery},
};
use crate::{
    event::AssistantEvent,
    http::{self, Dialer},
    llm::EventStream,
    refusal::Refusal,
    retry::{
        AttemptOutcome,
        Class,
        Delivery,
        TransportKind,
        activity::Activity,
        parse_retry_after,
    },
};

/// A fallback already owns its attempt. A regular HTTP request takes
/// ownership on first poll, before admission or credential lookup.
pub(crate) enum Reservation {
    Pending(crate::retry::AttemptBudget),
    Fallback(Activity),
}

struct Reader<S, P, F> {
    streaming: Option<http::Streaming<S>>,
    turn: SseTurn<P, F>,
    remaining: Duration,
    first: bool,
    activity: Activity,
    refusal: Arc<Mutex<Option<Refusal>>>,
}

impl<S, P, F> Reader<S, P, F>
where
    P: SseParser,
    F: Fn(u16, &str) -> (Class, String, Option<Refusal>),
{
    /// Start only on demand. Admission precedes credentials and the body
    /// limit applies before dispatch. Every failure settles the same attempt.
    async fn open<D: Dialer<Stream = S>, Fut: Future<Output = Prepared>>(
        &mut self,
        client: http::Client<D>,
        name: &'static str,
        prepare: impl FnOnce() -> Fut,
    ) -> Result<(), Box<Failure>> {
        let budget = &self.activity.budget;
        let local = |error: std::io::Error| {
            Failure::fatal(error.to_string(), Delivery::Rejected)
        };
        let lease = client.admit(budget).await.map_err(local)?;
        let request = budget
            .until_deadline(async { prepare().await })
            .await
            .map_err(local)?
            .map_err(Failure::from)?;
        let mut stream = match client.submit(request, lease, budget).await {
            Ok(stream) => stream,
            Err(error) => {
                let message = format!("{name} request failed: {error}");
                if budget
                    .current(|attempt| attempt.delivery == Delivery::Dispatched)
                {
                    return Err(
                        Failure::fatal(message, Delivery::Ambiguous).into()
                    );
                }
                let class = if budget.expired() {
                    Class::Fatal
                } else {
                    crate::retry::connect_recovery(error.kind()).class()
                };
                return Err(Failure::from((message, class, None)).into());
            }
        };
        let status = stream.status;
        budget.current(|attempt| {
            attempt.request_id = stream.request_id().map(str::to_owned);
            attempt.status = Some(status);
            attempt.http_version = Some(stream.version);
            attempt.hint(
                stream
                    .headers
                    .iter()
                    .filter_map(|(key, value)| parse_retry_after(key, value))
                    .max(),
            );
        });
        let mime = stream
            .header("content-type")
            .unwrap_or("")
            .split(';')
            .next()
            .unwrap_or("")
            .trim();
        if !stream.is_success() {
            let json = mime.eq_ignore_ascii_case("application/json")
                || mime.to_ascii_lowercase().ends_with("+json");
            let unavailable = |error: &str| {
                Failure::fatal(
                    format!(
                        "{name} HTTP {status} error body unavailable: {error}"
                    ),
                    post_delivery(status),
                )
            };
            let body = budget
                .until_deadline(
                    stream.read_limited(64 * 1024, Duration::from_secs(15)),
                )
                .await
                .flatten()
                .map_err(|e| unavailable(&e.to_string()))?;
            self.activity.received(body.len());
            let text = std::str::from_utf8(&body)
                .map_err(|_| unavailable("invalid UTF-8"))?;
            return Err(self
                .turn
                .post_error(status, stream.request_id(), text, json)
                .into());
        }
        if !mime.eq_ignore_ascii_case("text/event-stream") {
            return Err(Failure::fatal(
                format!("{name} did not return text/event-stream"),
                Delivery::Ambiguous,
            )
            .into());
        }
        self.streaming = Some(stream);
        Ok(())
    }

    fn fail(&mut self, failure: Failure) -> Vec<AssistantEvent> {
        if failure.delivery == Delivery::Accepted {
            self.activity.acknowledge();
        }
        self.activity.finish_with(|attempt| {
            if let Some(refusal) = &failure.refusal {
                attempt.refusal(refusal);
            }
            match failure.delivery {
                Delivery::Rejected => AttemptOutcome::Rejected(failure.class),
                _ => AttemptOutcome::Interrupted,
            }
        });
        let (events, refusal) = self.turn.failed(failure);
        if refusal.is_some() {
            *self.refusal.lock().expect("not poisoned") = refusal;
        }
        events
    }

    /// Capture the outcome at decode time. An unread terminal in a
    /// complete body still belongs to the attempt that received it.
    fn decoded(&mut self, event: &AssistantEvent) -> bool {
        match event {
            AssistantEvent::Done { .. } => {
                self.activity.finish(AttemptOutcome::Completed);
            }
            AssistantEvent::Error { class, .. } => {
                let mut refusal = self.turn.parser.take_refusal();
                self.activity.finish_with(|attempt| {
                    if let Some(refusal) = &mut refusal {
                        refusal.request_id.clone_from(&attempt.request_id);
                    }
                    attempt.status =
                        self.turn.parser.error_status().or(attempt.status);
                    attempt.stream_error(
                        *class,
                        self.turn.parser.error_code(),
                        refusal.as_ref(),
                    )
                });
                if let Some(refusal) = refusal {
                    *self.refusal.lock().expect("not poisoned") = Some(refusal);
                }
            }
            AssistantEvent::Start {
                response_id: None, ..
            } => {}
            _ => {
                let first = self.activity.acknowledge();
                return self.activity.observe(event) || first;
            }
        }
        false
    }

    // Return a whole decoded read. While the caller drains this batch,
    // a deadline can release the transport without touching those events.
    async fn next(mut self) -> Option<(Vec<AssistantEvent>, Self)> {
        loop {
            if self.turn.is_finished() {
                return None;
            }
            let start = tokio::time::Instant::now();
            // Only one timer per read. Progress time excludes pauses by
            // the reader, while the absolute deadline includes them.
            let wait = self
                .activity
                .budget
                .deadline()
                .map_or(self.remaining, |at| {
                    at.saturating_duration_since(start).min(self.remaining)
                });
            let events = if wait.is_zero() {
                self.timed_out()
            } else {
                match tokio::time::timeout(
                    wait,
                    self.streaming.as_mut()?.bytes(),
                )
                .await
                {
                    _ if start.elapsed() >= wait => self.timed_out(),
                    Err(_) => self.timed_out(),
                    Ok(Ok(Some(chunk))) => {
                        self.activity.received(chunk.len());
                        self.turn.chunk(&chunk)
                    }
                    Ok(Ok(None)) => self.turn.eof(),
                    Ok(Err(err)) => self.turn.transport_error(&err.to_string()),
                }
            };
            let mut progress =
                self.turn.parser.accepted() && self.activity.acknowledge();
            for event in &events {
                progress |= self.decoded(event);
            }
            if progress {
                self.remaining = self.turn.limits.progress_timeout;
                self.first = false;
            } else {
                self.remaining = self.remaining.saturating_sub(start.elapsed());
            }
            if self.turn.is_finished() {
                let stream = self.streaming.take()?;
                let work = self.activity.handoff();
                if matches!(events.last(), Some(AssistantEvent::Done { .. })) {
                    stream.finish(work);
                } else {
                    drop(stream);
                    drop(work);
                }
            }
            if !events.is_empty() {
                return Some((events, self));
            }
        }
    }

    fn timed_out(&mut self) -> Vec<AssistantEvent> {
        self.turn
            .transport_error(if self.activity.budget.expired() {
                "inference deadline exceeded"
            } else if self.first {
                "SSE first event timed out"
            } else {
                "SSE progress timed out"
            })
    }
}

/// Drive [`SseTurn`] over a single unpooled HTTP connection.
///
/// Clears `last_refusal` at the start of every turn, records any refusal from
/// `prepare` or a non-2xx HTTP response, and polls for data on demand.
pub fn drive_sse_turn<D, P, F, Prep, PrepFut>(
    dialer: D,
    last_refusal: Arc<Mutex<Option<Refusal>>>,
    turn: SseTurn<P, F>,
    provider_name: &'static str,
    prepare: Prep,
) -> EventStream
where
    D: Dialer + 'static,
    P: SseParser,
    F: Fn(u16, &str) -> (Class, String, Option<Refusal>) + Send + 'static,
    Prep: FnOnce() -> PrepFut + Send + 'static,
    PrepFut: Future<Output = Prepared> + Send + 'static,
{
    let client = http::Client::new(
        dialer,
        http::Limits {
            max_idle_per_host: 0,
            ..http::Limits::default()
        },
    );
    drive_sse_with_client(client, last_refusal, turn, provider_name, prepare)
}

/// Drives a turn on a provider's shared client. Admission precedes
/// credential lookup and construction of the HTTP request. A turn that
/// already consumed body bytes can only finish its existing response.
pub fn drive_sse_with_client<D, P, F, Prep, PrepFut>(
    client: http::Client<D>,
    last_refusal: Arc<Mutex<Option<Refusal>>>,
    mut turn: SseTurn<P, F>,
    provider_name: &'static str,
    prepare: Prep,
) -> EventStream
where
    D: Dialer,
    P: SseParser,
    F: Fn(u16, &str) -> (Class, String, Option<Refusal>) + Send + 'static,
    Prep: FnOnce() -> PrepFut + Send + 'static,
    PrepFut: Future<Output = Prepared> + Send + 'static,
{
    if !turn.fresh() {
        return stream::once(async move {
            turn.transport_error("SSE turn has already started")
        })
        .flat_map(stream::iter)
        .boxed();
    }
    let (budget, reserved) = match turn.reservation.take() {
        Some(Reservation::Fallback(activity)) => {
            (activity.budget.clone(), Some(activity))
        }
        Some(Reservation::Pending(budget)) => (budget, None),
        None => Default::default(),
    };
    let deadline = budget.deadline();
    let fut = async move {
        let activity = match reserved {
            Some(activity) => activity,
            None => match Activity::claim(
                budget,
                TransportKind::Http,
                client.retry_quota(),
            ) {
                Ok(activity) => activity,
                Err(reason) => {
                    let (events, _) = turn.fail_before_open(
                        reason.to_owned(),
                        Class::Fatal,
                        None,
                    );
                    return stream::iter([events]).boxed();
                }
            },
        };
        *last_refusal.lock().expect("not poisoned") = None;
        let mut reader = Reader {
            streaming: None,
            remaining: turn.limits.first_event_timeout,
            turn,
            first: true,
            activity,
            refusal: last_refusal,
        };
        if let Err(failure) = reader.open(client, provider_name, prepare).await
        {
            return stream::iter([reader.fail(*failure)]).boxed();
        }
        stream::unfold(reader, Reader::next).boxed()
    };

    let batches = fut.flatten_stream();
    match deadline {
        Some(at) => super::deadline::watch(batches.boxed(), at)
            .flat_map(stream::iter)
            .boxed(),
        None => batches.flat_map(stream::iter).boxed(),
    }
}

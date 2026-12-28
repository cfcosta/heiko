//! Drive a pure inference turn over demand-driven HTTP frames.

use std::{
    sync::{Arc, Mutex},
    time::Duration,
};

use futures_util::{
    FutureExt,
    StreamExt,
    stream::{self, BoxStream},
};

use super::{SseParser, SseTurn};
use crate::{
    event::AssistantEvent,
    http::{self, Dialer, Request},
    llm::EventStream,
    refusal::Refusal,
    retry::{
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
    /// Capture the outcome at decode time. An unread terminal in a
    /// complete body still belongs to the attempt that received it.
    fn decoded(&mut self, event: &AssistantEvent) -> bool {
        match event {
            AssistantEvent::Done { .. } => {
                self.activity
                    .finish(|attempt| attempt.delivery = Delivery::Completed);
            }
            AssistantEvent::Error { class, .. } => {
                let mut refusal = self.turn.parser.take_refusal();
                self.activity.finish(|attempt| {
                    if let Some(refusal) = &mut refusal {
                        refusal.request_id.clone_from(&attempt.request_id);
                        attempt.refusal(refusal);
                    }
                    if let Some(code) = self.turn.parser.error_code() {
                        attempt.code = Some(code.to_owned());
                    }
                    attempt.class = Some(*class);
                    if attempt.delivery != Delivery::Accepted {
                        attempt.delivery = if *class == Class::Fatal {
                            Delivery::Ambiguous
                        } else {
                            Delivery::Rejected
                        };
                    }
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

/// Async transport adapter that drives [`SseTurn`] over `http::open`.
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
    PrepFut: std::future::Future<
            Output = Result<Request, (String, Class, Option<Refusal>)>,
        > + Send
        + 'static,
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
/// credential lookup and construction of the HTTP request.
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
    PrepFut: std::future::Future<
            Output = Result<Request, (String, Class, Option<Refusal>)>,
        > + Send
        + 'static,
{
    let deadline =
        turn.reservation
            .as_ref()
            .and_then(|reservation| match reservation {
                Reservation::Fallback(activity) => activity.budget.deadline(),
                Reservation::Pending(budget) => budget.deadline(),
            });
    let fut = async move {
        let claimed = match turn.reservation.take() {
            Some(Reservation::Fallback(activity)) => Ok(activity),
            Some(Reservation::Pending(budget)) => Activity::claim(
                budget,
                TransportKind::Http,
                client.retry_quota(),
            ),
            None => Activity::claim(
                Default::default(),
                TransportKind::Http,
                client.retry_quota(),
            ),
        };
        let mut activity = match claimed {
            Ok(activity) => activity,
            Err(reason) => {
                let (events, _) = turn.fail_before_open(
                    reason.to_owned(),
                    Class::Fatal,
                    None,
                );
                return stream::iter([events]).boxed();
            }
        };
        let budget = activity.budget.clone();
        *last_refusal.lock().expect("not poisoned") = None;

        let prepared = match client.admit(&budget).await {
            Ok(lease) => {
                match budget.until_deadline(async { prepare().await }).await {
                    Ok(result) => result.map(|req| (req, lease)),
                    Err(err) => Err((err.to_string(), Class::Fatal, None)),
                }
            }
            Err(err) => Err((err.to_string(), Class::Fatal, None)),
        };
        let (req, lease) = match prepared {
            Ok(admitted) => admitted,
            Err((message, class, refusal)) => {
                activity.finish(|attempt| {
                    attempt.delivery = Delivery::Rejected;
                    if let Some(refusal) = &refusal {
                        attempt.refusal(refusal);
                    }
                    attempt.class = Some(class);
                });
                let (events, refusal) =
                    turn.fail_before_open(message, class, refusal);
                if let Some(r) = refusal {
                    *last_refusal.lock().expect("not poisoned") = Some(r);
                }
                return stream::iter([events]).boxed();
            }
        };

        let mut streaming = match client.submit(req, lease, &budget).await {
            Ok(streaming) => streaming,
            Err(error) => {
                let class = activity.finish(|attempt| {
                    let class = if attempt.delivery == Delivery::Dispatched {
                        attempt.delivery = Delivery::Ambiguous;
                        Class::Fatal
                    } else {
                        attempt.delivery = Delivery::Rejected;
                        if budget.expired() {
                            Class::Fatal
                        } else {
                            crate::retry::connect_recovery(error.kind()).class()
                        }
                    };
                    attempt.class = Some(class);
                    class
                });
                let (events, _) = turn.fail_before_open(
                    format!("{provider_name} request failed: {error}"),
                    class,
                    None,
                );
                return stream::iter([events]).boxed();
            }
        };

        budget.current(|attempt| {
            attempt.request_id = streaming.request_id().map(str::to_owned);
            attempt.status = Some(streaming.status);
            attempt.http_version = Some(streaming.version);
            attempt.hint(
                streaming
                    .headers
                    .iter()
                    .filter_map(|(name, value)| parse_retry_after(name, value))
                    .max(),
            );
        });

        if !streaming.is_success() {
            let status = streaming.status;
            let request_id = streaming.request_id().map(str::to_owned);
            let body = budget
                .until_deadline(
                    streaming.read_limited(64 * 1024, Duration::from_secs(15)),
                )
                .await
                .flatten()
                .and_then(|bytes| {
                    activity.received(bytes.len());
                    String::from_utf8(bytes).map_err(|_| {
                        std::io::Error::new(
                            std::io::ErrorKind::InvalidData,
                            "invalid UTF-8",
                        )
                    })
                });
            let (events, refusal, delivery) = match body {
                Ok(body) => {
                    let json =
                        streaming.header("content-type").is_some_and(|mime| {
                            let kind = mime
                                .split(';')
                                .next()
                                .unwrap_or("")
                                .trim()
                                .to_ascii_lowercase();
                            kind == "application/json"
                                || kind.ends_with("+json")
                        });
                    turn.post_error(status, request_id, &body, json)
                }
                Err(err) => {
                    let (events,refusal) = turn.fail_before_open(
                        format!("{provider_name} HTTP {status} error body unavailable: {err}"),
                        Class::Fatal,
                        None,
                    );
                    (events, refusal, super::rejection::post_delivery(status))
                }
            };
            if delivery == Delivery::Accepted {
                activity.acknowledge();
            }
            activity.finish(|attempt| {
                attempt.delivery = delivery;
                if let Some(refusal) = &refusal {
                    attempt.refusal(refusal);
                }
                if let Some(AssistantEvent::Error { class, .. }) = events.last()
                {
                    attempt.class = Some(*class);
                }
            });
            if let Some(r) = refusal {
                *last_refusal.lock().expect("not poisoned") = Some(r);
            }
            return stream::iter([events]).boxed();
        }

        if !streaming.header("content-type").is_some_and(|value| {
            value.split(';').next().is_some_and(|mime| {
                mime.trim().eq_ignore_ascii_case("text/event-stream")
            })
        }) {
            activity.finish(|attempt| {
                attempt.delivery = Delivery::Ambiguous;
                attempt.class = Some(Class::Fatal);
            });
            let (events, _) = turn.fail_before_open(
                format!("{provider_name} did not return text/event-stream"),
                Class::Fatal,
                None,
            );
            return stream::iter([events]).boxed();
        }

        let reader = Reader {
            streaming: Some(streaming),
            remaining: turn.limits.first_event_timeout,
            turn,
            first: true,
            activity,
            refusal: last_refusal,
        };
        let s = stream::unfold(reader, Reader::next);
        Box::pin(s) as BoxStream<'static, Vec<AssistantEvent>>
    };

    let batches = fut.flatten_stream();
    match deadline {
        Some(at) => super::deadline::watch(batches.boxed(), at)
            .flat_map(stream::iter)
            .boxed(),
        None => batches.flat_map(stream::iter).boxed(),
    }
}

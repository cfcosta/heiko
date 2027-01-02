//! Shared streaming session API and stateless HTTP request shape.

use std::sync::{Arc, Mutex};

use futures_util::{FutureExt, future::BoxFuture};
use serde::ser::SerializeMap as _;
use serde_json::{Map, Value};
use url::Url;

use super::{Prepared, SseLimits, SseParser, SseTurn, drive_sse_with_client};
use crate::{
    files::AccountId,
    history::Transcript,
    http::{self, Dialer, Request},
    llm::{EventStream, LlmError, LlmSession},
    message::{Message, Timestamp},
    refusal::Refusal,
    responses::{
        input::InputItems,
        request::{ReasoningEffort, Settings},
    },
    retry::{AttemptBudget, Class},
};

#[derive(Clone, Copy)]
pub(crate) enum Source<'a> {
    Slice(&'a [Message]),
    History(&'a Transcript),
}

impl<'a> Source<'a> {
    pub fn messages(self) -> &'a [Message] {
        match self {
            Self::Slice(messages) => messages,
            Self::History(history) => history,
        }
    }
}

/// Serialize the selected items by reference once admission succeeds.
pub(crate) struct Payload<I = InputItems> {
    pub fields: Map<String, Value>,
    /// The field the conversation goes in.
    pub at: &'static str,
    pub input: I,
}

impl<I: serde::Serialize> serde::Serialize for Payload<I> {
    fn serialize<S: serde::Serializer>(
        &self,
        serializer: S,
    ) -> Result<S::Ok, S::Error> {
        let mut map = serializer.serialize_map(Some(self.fields.len() + 1))?;
        for (name, value) in &self.fields {
            map.serialize_entry(name, value)?;
        }
        map.serialize_entry(self.at, &self.input)?;
        map.end()
    }
}

impl<I: serde::Serialize> Payload<I> {
    pub fn request(
        &self,
        url: Url,
        limit: usize,
    ) -> Result<Request, BuildError> {
        Request::post_json_limited(url, self, limit).map_err(BuildError)
    }
}

pub(crate) struct BuildError(serde_json::Error);

impl From<BuildError> for (String, Class, Option<Refusal>) {
    fn from(error: BuildError) -> Self {
        let message = match error.0.io_error_kind() {
            Some(std::io::ErrorKind::FileTooLarge) => {
                "HTTP request exceeded the byte limit"
            }
            _ => "HTTP request serialization failed",
        };
        (message.to_owned(), Class::Fatal, None)
    }
}

/// One account and connection pool. Each open session owns its input
/// cache. Each attempt gets a fresh parser and looks up credentials only
/// after transport admission.
#[derive(Debug, Clone)]
pub(crate) struct Endpoint<D, A> {
    account: Arc<Account<A>>,
    http: http::Client<D>,
    refusal: Arc<Mutex<Option<Refusal>>>,
    limits: SseLimits,
}

#[derive(Debug)]
pub(crate) struct Account<A> {
    pub auth: A,
    pub id: AccountId,
}

impl<D: Dialer, A: Send + Sync + 'static> Endpoint<D, A> {
    pub fn new(dialer: Arc<D>, auth: A, id: AccountId) -> Self {
        Self {
            account: Arc::new(Account { auth, id }),
            http: http::Client::shared(dialer, http::Limits::default()),
            refusal: Arc::default(),
            limits: SseLimits::default(),
        }
    }

    pub fn with_limits(mut self, http: http::Limits, sse: SseLimits) -> Self {
        self.http = self.http.reconfigured(http);
        self.limits = sse;
        self
    }

    pub fn last_refusal(&self) -> Option<Refusal> {
        self.refusal.lock().expect("not poisoned").clone()
    }

    pub fn open<P, F, Fut>(
        &self,
        settings: Settings,
        name: &'static str,
        mut encode: impl FnMut(&Settings, Source<'_>) -> Payload + Send + 'static,
        turn: impl Fn(String, Timestamp) -> SseTurn<P, F> + Send + 'static,
        prepare: fn(Arc<Account<A>>, Payload, usize) -> Fut,
    ) -> BoxFuture<'static, Result<Box<dyn LlmSession>, LlmError>>
    where
        P: SseParser,
        F: Fn(u16, &str) -> (Class, String, Option<Refusal>) + Send + 'static,
        Fut: Future<Output = Prepared> + Send + 'static,
    {
        let account = self.account.clone();
        let (http, refusal, limits) =
            (self.http.clone(), self.refusal.clone(), self.limits);
        let max = http.max_request_bytes();
        let respond = move |settings: &Settings,
                            source: Source<'_>,
                            timestamp,
                            budget: &AttemptBudget| {
            let account = account.clone();
            let body = encode(settings, source);
            let turn = turn(settings.model.clone(), timestamp)
                .with_limits(limits)
                .with_budget(budget);
            drive_sse_with_client(
                http.clone(),
                refusal.clone(),
                turn,
                name,
                move || prepare(account, body, max),
            )
        };
        SseLlmSession {
            settings,
            respond,
            invoke: |f, settings, source, now, budget| {
                f(settings, source, now, budget)
            },
        }
        .open()
    }
}

/// Shared [`LlmSession`] adapter for stateless HTTP SSE providers.
///
/// Holds [`Settings`] (handling [`LlmSession::settings`] and
/// [`LlmSession::set_reasoning`]) and delegates each turn to a caller-supplied
/// closure.
pub struct SseLlmSession<F> {
    settings: Settings,
    respond: F,
    invoke: fn(
        &mut F,
        &Settings,
        Source<'_>,
        Timestamp,
        &AttemptBudget,
    ) -> EventStream,
}

impl<F> SseLlmSession<F>
where
    F: FnMut(&Settings, &[Message], Timestamp) -> EventStream + Send + 'static,
{
    pub fn new(settings: Settings, respond: F) -> Self {
        Self {
            settings,
            respond,
            invoke: |f, settings, input, now, _| {
                f(settings, input.messages(), now)
            },
        }
    }

    pub fn open_future(
        settings: Settings,
        respond: F,
    ) -> BoxFuture<'static, Result<Box<dyn LlmSession>, LlmError>> {
        Self::new(settings, respond).open()
    }
}

impl<F: Send + 'static> SseLlmSession<F> {
    fn open(self) -> BoxFuture<'static, Result<Box<dyn LlmSession>, LlmError>> {
        async move { Ok(Box::new(self) as Box<dyn LlmSession>) }.boxed()
    }
}

impl<F: Send + 'static> LlmSession for SseLlmSession<F> {
    fn settings(&self) -> &Settings {
        &self.settings
    }

    fn set_reasoning(&mut self, effort: Option<ReasoningEffort>) {
        self.settings.reasoning = effort;
    }

    fn respond(
        &mut self,
        transcript: &[Message],
        timestamp: Timestamp,
    ) -> EventStream {
        self.respond_with(transcript, timestamp, &AttemptBudget::default())
    }

    fn respond_with(
        &mut self,
        transcript: &[Message],
        timestamp: Timestamp,
        budget: &AttemptBudget,
    ) -> EventStream {
        (self.invoke)(
            &mut self.respond,
            &self.settings,
            Source::Slice(transcript),
            timestamp,
            budget,
        )
    }

    fn respond_history(
        &mut self,
        transcript: &Transcript,
        timestamp: Timestamp,
        budget: &AttemptBudget,
    ) -> EventStream {
        (self.invoke)(
            &mut self.respond,
            &self.settings,
            Source::History(transcript),
            timestamp,
            budget,
        )
    }
}

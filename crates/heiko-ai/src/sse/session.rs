//! Shared streaming session API and stateless HTTP request shape.

use futures_util::{FutureExt, future::BoxFuture};
use serde_json::{Map, Value};
use url::Url;

use crate::{
    history::Transcript,
    http::Request,
    llm::{EventStream, LlmError, LlmSession},
    message::{Message, Timestamp},
    responses::{
        input::InputItems,
        request::{ReasoningEffort, Settings},
    },
    retry::AttemptBudget,
};

#[derive(Clone, Copy)]
pub(crate) enum Source<'a> {
    Slice(&'a [Message]),
    History(&'a Transcript),
}

impl<'a> Source<'a> {
    fn messages(self) -> &'a [Message] {
        match self {
            Self::Slice(messages) => messages,
            Self::History(history) => history,
        }
    }
}

/// Serialize the selected items by reference once admission succeeds.
#[derive(serde::Serialize)]
pub(crate) struct Payload<I = InputItems> {
    #[serde(flatten)]
    pub fields: Map<String, Value>,
    pub input: I,
}

impl<I: serde::Serialize> Payload<I> {
    pub fn request(&self, url: Url) -> Request {
        Request::post_serialized(url, self)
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
        let session = Self::new(settings, respond);
        async move { Ok(Box::new(session) as Box<dyn LlmSession>) }.boxed()
    }
}

impl<F> SseLlmSession<F> {
    pub(crate) fn open_tracked(
        settings: Settings,
        respond: F,
    ) -> BoxFuture<'static, Result<Box<dyn LlmSession>, LlmError>>
    where
        F: FnMut(
                &Settings,
                Source<'_>,
                Timestamp,
                &AttemptBudget,
            ) -> EventStream
            + Send
            + 'static,
    {
        let session = Self {
            settings,
            respond,
            invoke: |f, settings, input, now, budget| {
                f(settings, input, now, budget)
            },
        };
        async move { Ok(Box::new(session) as Box<dyn LlmSession>) }.boxed()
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

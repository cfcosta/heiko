//! The model interface the agent loop runs against.
//!
//! [`Llm`] opens one [`LlmSession`] per run, fixed to that run's
//! [`Settings`]. [`LlmSession::set_reasoning`] can change the reasoning
//! effort between turns. A response follows the [event grammar](crate::event).
//! Dropping the stream cancels local work. A remote service can continue
//! generating after a disconnect.
//!
//! [`OpenAi`] uses WebSockets by default.
//! [`Google`](crate::google::Google) and [`OpenRouter`](crate::openrouter::OpenRouter)
//! stream SSE over HTTP. `heiko_testing::ScriptedModel` uses a script.

use futures_util::{
    FutureExt,
    StreamExt,
    future::BoxFuture,
    stream::{self, BoxStream},
};

use crate::{
    client::{OpenAi, Session},
    event::AssistantEvent,
    history::Transcript,
    message::{Message, Timestamp, Usage},
    retry::AttemptBudget,
};
pub use crate::{
    responses::request::{ReasoningEffort, Settings},
    ws::io::driver::CacheLapse,
};

/// The events of one response.
pub type EventStream = BoxStream<'static, AssistantEvent>;

/// A session could not be opened.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[error("{message}")]
pub struct LlmError {
    pub message: String,
}

/// A model provider.
pub trait Llm: Send + Sync + 'static {
    /// Whether side requests can send `Settings::max_output_tokens` to
    /// this provider. Providers opt in only when their route accepts it.
    fn supports_output_token_limit(&self) -> bool {
        false
    }

    /// Opens a session for one run.
    fn open(
        &self,
        settings: Settings,
    ) -> BoxFuture<'static, Result<Box<dyn LlmSession>, LlmError>>;
}

impl<T: Llm + ?Sized> Llm for std::sync::Arc<T> {
    fn supports_output_token_limit(&self) -> bool {
        (**self).supports_output_token_limit()
    }

    fn open(
        &self,
        settings: Settings,
    ) -> BoxFuture<'static, Result<Box<dyn LlmSession>, LlmError>> {
        (**self).open(settings)
    }
}

/// One run's conversation with the model.
pub trait LlmSession: Send + 'static {
    /// The run's settings, as the provider will send them.
    fn settings(&self) -> &Settings;

    /// Sets the reasoning effort of the requests that follow; `None`
    /// leaves it to the model. The other settings stay as they are.
    fn set_reasoning(&mut self, effort: Option<ReasoningEffort>);

    /// Asks for the next response to `transcript`. `timestamp` becomes
    /// the response's timestamp.
    fn respond(
        &mut self,
        transcript: &[Message],
        timestamp: Timestamp,
    ) -> EventStream;

    /// Like [`Self::respond`] with a shared retry budget and diagnostics.
    /// The default delegates to [`Self::respond`]. It supplies no transport
    /// diagnostics and does not enforce the budget. Override this method
    /// to participate in per-attempt tracking and deadline enforcement.
    fn respond_with(
        &mut self,
        transcript: &[Message],
        timestamp: Timestamp,
        _budget: &AttemptBudget,
    ) -> EventStream {
        self.respond(transcript, timestamp)
    }

    /// The owned history preserves prefix identity between turns.
    /// Existing adapters continue to receive an ordinary slice.
    fn respond_history(
        &mut self,
        transcript: &Transcript,
        timestamp: Timestamp,
        budget: &AttemptBudget,
    ) -> EventStream {
        self.respond_with(transcript, timestamp, budget)
    }

    /// Prepares the session before its first turn, if the provider can:
    /// OpenAI's `generate: false`. Returns what it cost. A provider that
    /// cannot warm up does nothing.
    fn warm_up(
        &mut self,
        timestamp: Timestamp,
    ) -> BoxFuture<'static, Result<Usage, LlmError>> {
        let _ = timestamp;
        async { Ok(Usage::default()) }.boxed()
    }

    /// Prepare this session using a separate attempt budget with the
    /// same run deadline. Existing adapters may rely on caller cancellation.
    fn warm_up_with(
        &mut self,
        timestamp: Timestamp,
        _budget: &AttemptBudget,
    ) -> BoxFuture<'static, Result<Usage, LlmError>> {
        self.warm_up(timestamp)
    }
}

impl Llm for OpenAi {
    fn open(
        &self,
        settings: Settings,
    ) -> BoxFuture<'static, Result<Box<dyn LlmSession>, LlmError>> {
        let client = self.clone();
        async move {
            client
                .session(settings)
                .await
                .map(|session| Box::new(session) as Box<dyn LlmSession>)
                .map_err(|stopped| LlmError {
                    message: stopped.to_string(),
                })
        }
        .boxed()
    }
}

impl LlmSession for Session {
    fn settings(&self) -> &Settings {
        Session::settings(self)
    }

    fn set_reasoning(&mut self, effort: Option<ReasoningEffort>) {
        Session::set_reasoning(self, effort);
    }

    fn respond(
        &mut self,
        transcript: &[Message],
        timestamp: Timestamp,
    ) -> EventStream {
        LlmSession::respond_with(
            self,
            transcript,
            timestamp,
            &AttemptBudget::default(),
        )
    }

    fn respond_with(
        &mut self,
        transcript: &[Message],
        timestamp: Timestamp,
        budget: &AttemptBudget,
    ) -> EventStream {
        let response =
            Session::respond_with(self, transcript, timestamp, budget);
        stream::unfold(response, |mut response| async move {
            response.next().await.map(|event| (event, response))
        })
        .boxed()
    }

    fn respond_history(
        &mut self,
        transcript: &Transcript,
        timestamp: Timestamp,
        budget: &AttemptBudget,
    ) -> EventStream {
        let response =
            Session::respond_history(self, transcript, timestamp, budget);
        stream::unfold(response, |mut response| async move {
            response.next().await.map(|event| (event, response))
        })
        .boxed()
    }

    fn warm_up(
        &mut self,
        timestamp: Timestamp,
    ) -> BoxFuture<'static, Result<Usage, LlmError>> {
        LlmSession::warm_up_with(self, timestamp, &AttemptBudget::default())
    }

    fn warm_up_with(
        &mut self,
        timestamp: Timestamp,
        budget: &AttemptBudget,
    ) -> BoxFuture<'static, Result<Usage, LlmError>> {
        let mut response = Session::warm_up_with(self, timestamp, budget);
        async move {
            let mut failure = None;
            while let Some(event) = response.next().await {
                match event {
                    AssistantEvent::Done { usage, .. } => return Ok(usage),
                    AssistantEvent::Error { message, .. } => {
                        failure = Some(message)
                    }
                    _ => {}
                }
            }
            Err(LlmError {
                message: failure
                    .unwrap_or_else(|| "the warm-up did not finish".into()),
            })
        }
        .boxed()
    }
}

//! The OpenAI client: one WebSocket transport per process, and one
//! session per run.
//!
//! Every client spends a ChatGPT plan ([`OpenAi::chatgpt`]): heiko reaches
//! OpenAI only through Sign in with ChatGPT
//! (`docs/decisions/0012-chatgpt-sign-in-only.md`). A [`Session`] holds a
//! run's fixed [`Settings`] and its lane. Each call to
//! [`Session::respond`] builds the full request from the transcript; the
//! lane decides whether it goes out as a delta. When a response
//! completes, its usage gets its cost from the model table: the plan's
//! equivalent at API prices.

mod fallback;

use std::{fmt, sync::Arc};

use fallback::Fallback;
pub use fallback::HttpFallback;
use futures_util::StreamExt as _;

use crate::{
    chatgpt::{AccountId, ChatGpt, ChatGptConnector, UNSUPPORTED_FIELDS},
    cost::apply,
    event::AssistantEvent,
    history::Transcript,
    http::Dialer,
    llm::EventStream,
    message::{Message, Timestamp},
    model::{Model, ServiceTier, find},
    refusal::Refusal,
    responses::{
        input::InputCache,
        request::{ReasoningEffort, Settings, Wire, fields_on},
    },
    retry::AttemptBudget,
    ws::{
        io::{
            connection::{Connector, SocketLimits},
            driver::{
                CacheLapse,
                LaneHandle,
                QueueLimits,
                Response,
                Stopped,
                Transport,
            },
        },
        proto::{
            continuation::{Body, Fields},
            pool::{Affinity, Limits, PoolStats},
        },
    },
};

/// A client for OpenAI's Responses WebSocket mode on a ChatGPT plan.
/// Clones share one connection pool. Must be created inside a tokio
/// runtime.
#[derive(Debug, Clone)]
pub struct OpenAi {
    transport: Transport,
    fallback: Option<Arc<Fallback>>,
}

impl OpenAi {
    /// A client that uses `account`'s ChatGPT plan (see
    /// [`crate::chatgpt`]). Its token is refreshed before each connection
    /// when it nears expiry; a sign-in without plan usage connects
    /// nothing.
    pub fn chatgpt<D: Dialer>(chatgpt: ChatGpt<D>, account: AccountId) -> Self {
        Self::with_connector(
            ChatGptConnector::new(chatgpt, account),
            Limits::default(),
        )
    }

    /// A client over any connector, such as a simulated network in tests.
    /// Its requests follow the plan route's rules all the same.
    pub fn with_connector<C: Connector>(connector: C, limits: Limits) -> Self {
        Self {
            transport: Transport::start(connector, limits),
            fallback: None,
        }
    }

    /// Choose explicit lane, queue and I/O limits for this client.
    pub fn with_limits<C: Connector>(
        connector: C,
        pool: Limits,
        sockets: SocketLimits,
        queues: QueueLimits,
    ) -> Self {
        Self {
            fallback: None,
            transport: Transport::start_with_limits(
                connector, pool, sockets, queues,
            ),
        }
    }

    /// Opens a session for one run. If the model is in the model table,
    /// whether it reasons comes from there. The session's lane goes by
    /// the settings' [`Lineage`](crate::responses::request::Lineage):
    /// onto a connection that already serves the run's conversation, or
    /// for a fork, its parent's (see [`crate::ws::proto::pool`]).
    pub async fn session(
        &self,
        settings: Settings,
    ) -> Result<Session, Stopped> {
        self.session_on(settings, Wire::of_settings).await
    }

    /// [`Self::session`], with what the route needs beyond the settings
    /// as `wire` makes it from them: for a service tier of its own.
    pub async fn session_on(
        &self,
        settings: Settings,
        wire: impl FnOnce(&Settings) -> Wire,
    ) -> Result<Session, Stopped> {
        if self.fallback.is_some() && settings.max_output_tokens.is_some() {
            return Err(Stopped::UnsupportedOutputLimit);
        }
        let model = find(&settings.model);
        let wire = wire(&settings);
        let affinity = match &settings.lineage {
            Some(lineage) => Affinity::new(
                lineage.path.as_str(),
                lineage.parent.as_deref().map(Into::into),
            ),
            None => Affinity::default(),
        };
        let fallback = self
            .fallback
            .as_ref()
            .filter(|route| route.eligible(wire.lite))
            .cloned();
        let lane = if self.fallback.is_some() {
            self.transport.reserve_lane(affinity).await?
        } else {
            self.transport.open_lane(affinity).await?
        };
        Ok(Session {
            lane,
            fallback,
            fields: Arc::new(session_fields(&settings, &wire)),
            settings,
            wire,
            model,
            input: InputCache::new(),
        })
    }

    /// The pool's counters, including every session's requests.
    pub async fn stats(&self) -> Result<PoolStats, Stopped> {
        self.transport.stats().await
    }

    /// When the prompt cache of the conversation whose lineage path is
    /// `path` lapses, while none of its sessions is open: `None` when no
    /// connection holds it (see [`Transport::cache_lapse`]).
    pub async fn cache_lapse(
        &self,
        path: &str,
    ) -> Result<Option<CacheLapse>, Stopped> {
        self.transport.cache_lapse(path).await
    }

    /// Why the latest request or connection was refused, if no response
    /// has completed since (see [`crate::refusal`]). A run that stopped on
    /// a usage limit or a dead sign-in leaves it here for the interface.
    pub fn refusal(&self) -> Option<Refusal> {
        self.transport.refusal()
    }
}

/// The request fields of a session: without the fields the plan route
/// does not take, whatever the settings asked for.
fn session_fields(settings: &Settings, wire: &Wire) -> Fields {
    let mut fields = fields_on(settings, wire);
    for name in UNSUPPORTED_FIELDS {
        fields.remove(name);
    }
    fields
}

/// One run's conversation with the model.
#[derive(Debug)]
pub struct Session {
    lane: LaneHandle,
    fallback: Option<Arc<Fallback>>,
    settings: Settings,
    /// What the route needs beyond them, from the model.
    wire: Wire,
    /// The request fields, built once: every request of the session
    /// shares them.
    fields: Arc<Fields>,
    model: Option<&'static Model>,
    input: InputCache,
}

impl Session {
    fn send_body(
        &self,
        request: Body,
        timestamp: Timestamp,
        budget: &AttemptBudget,
    ) -> SessionResponse {
        let model = self.settings.model.clone();
        let response = match &self.fallback {
            Some(route) if !request.fields.contains_key("generate") => {
                Reply::Routed(
                    route
                        .respond(&self.lane, model, timestamp, request, budget),
                )
            }
            _ => Reply::Socket(
                self.lane.request_with(request, model, timestamp, budget),
            ),
        };
        SessionResponse {
            response,
            model: self.model,
            tier: service_tier(self.wire.service_tier.as_deref()),
        }
    }

    /// Asks for the next response to `transcript`. `timestamp` becomes
    /// the response's timestamp.
    pub fn respond(
        &mut self,
        transcript: &[Message],
        timestamp: Timestamp,
    ) -> SessionResponse {
        self.respond_with(transcript, timestamp, &AttemptBudget::default())
    }

    /// Asks for a response under this input's shared attempt budget.
    pub fn respond_with(
        &mut self,
        transcript: &[Message],
        timestamp: Timestamp,
        budget: &AttemptBudget,
    ) -> SessionResponse {
        let request =
            Body::with_items(self.fields.clone(), self.input.items(transcript));
        self.send_body(request, timestamp, budget)
    }

    /// Send only the changed part of an owned transcript through the
    /// conversion cache. Continuation eligibility remains a lane decision.
    pub fn respond_history(
        &mut self,
        transcript: &Transcript,
        timestamp: Timestamp,
        budget: &AttemptBudget,
    ) -> SessionResponse {
        let request = Body::with_items(
            self.fields.clone(),
            self.input.input_history(transcript),
        );
        self.send_body(request, timestamp, budget)
    }

    /// A warm-up (`docs/reference/openai-websocket.md`, "Warm-up"): the
    /// session's instructions and tools with no input and `generate:
    /// false`. It produces no output; the lane's next request continues
    /// from it.
    pub fn warm_up(&self, timestamp: Timestamp) -> SessionResponse {
        self.warm_up_with(timestamp, &AttemptBudget::default())
    }

    /// Warm up with its own retry budget and the run's deadline.
    pub fn warm_up_with(
        &self,
        timestamp: Timestamp,
        budget: &AttemptBudget,
    ) -> SessionResponse {
        let mut fields = (*self.fields).clone();
        fields.insert("generate".into(), false.into());
        self.send_body(
            Body::new(Arc::new(fields), Vec::new()),
            timestamp,
            budget,
        )
    }

    pub fn settings(&self) -> &Settings {
        &self.settings
    }

    /// What the route needs beyond the settings, as the session made it.
    pub fn wire(&self) -> &Wire {
        &self.wire
    }

    /// Sets the reasoning effort of the requests that follow. The fields
    /// are built again only when it changes, so requests at one effort
    /// still share them.
    pub fn set_reasoning(&mut self, effort: Option<ReasoningEffort>) {
        if self.settings.reasoning == effort {
            return;
        }
        self.settings.reasoning = effort;
        self.fields = Arc::new(session_fields(&self.settings, &self.wire));
    }
}

/// The events of one response, with cost filled in on the terminal
/// event.
#[derive(Debug)]
pub struct SessionResponse {
    response: Reply,
    model: Option<&'static Model>,
    tier: ServiceTier,
}

enum Reply {
    Socket(Response),
    Routed(EventStream),
}

impl fmt::Debug for Reply {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::Socket(_) => "Socket",
            Self::Routed(_) => "Routed",
        })
    }
}

impl SessionResponse {
    /// The next event; `None` after the terminal event. A terminal
    /// event's usage carries its cost when the model is in the model
    /// table: an `Error` after the model ran was billed as a `Done` is.
    pub async fn next(&mut self) -> Option<AssistantEvent> {
        let mut event = match &mut self.response {
            Reply::Socket(socket) => socket.next().await?,
            Reply::Routed(stream) => stream.next().await?,
        };
        if let (
            AssistantEvent::Done { usage, .. }
            | AssistantEvent::Error { usage, .. },
            Some(model),
        ) = (&mut event, self.model)
        {
            apply(model, usage, self.tier);
        }
        Some(event)
    }
}

fn service_tier(tier: Option<&str>) -> ServiceTier {
    match tier {
        Some("flex") => ServiceTier::Flex,
        Some("priority" | "fast") => ServiceTier::PriorityOrFast,
        _ => ServiceTier::Default,
    }
}

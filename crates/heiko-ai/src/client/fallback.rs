//! Opt-in HTTP recovery for a refused ChatGPT WebSocket handshake.

mod policy;
mod post;

use std::{fmt, io, sync::Arc};

use futures_util::{FutureExt, StreamExt, stream};
use http::{Request, header::AUTHORIZATION};

use self::{
    policy::{Policy, Route},
    post::{Endpoint, Plan},
};
use super::OpenAi;
use crate::{
    chatgpt::{API_BASE, AccountId, ChatGpt, ChatGptConnector, WEBSOCKET_URL},
    event::AssistantEvent,
    http::{self as transport, Dialer},
    llm::{EventStream, LlmError},
    message::Timestamp,
    retry::{AttemptBudget, AttemptReason},
    sse::Reservation,
    ws::{
        io::{
            connection::Connector,
            driver::{LaneHandle, Transport},
        },
        proto::{continuation::Body, pool::Limits},
    },
};

/// Which sessions may use a stateless HTTP response if the server
/// explicitly refuses to establish a WebSocket.
#[derive(Debug, Clone, Copy, Eq, PartialEq)]
pub enum HttpFallback {
    /// Keep Lite requests on WebSockets to preserve server interruption.
    StandardOnly,
    /// Also allow full-input HTTP for Lite models. Dropping the HTTP
    /// stream cancels the read locally. The server may keep generating,
    /// and HTTP has no Lite reasoning context or instant interrupt.
    AllowLocalCancellation,
}

struct Bound<D: Dialer> {
    connector: ChatGptConnector<D>,
    policy: Policy,
}

impl<D: Dialer> Connector for Bound<D> {
    type Stream = D::Stream;

    async fn connect(&self) -> io::Result<(Self::Stream, Request<()>)> {
        let (stream, mut request) = self.connector.connect().await?;
        let generation = self
            .policy
            .bind(request.headers()[AUTHORIZATION].as_bytes());
        request.extensions_mut().insert(generation);
        Ok((stream, request))
    }
}

impl OpenAi {
    /// Try the same public Responses endpoint over HTTPS only after
    /// an explicit, pre-dispatch upgrade refusal. Requires the standard
    /// ChatGPT endpoints. No automatic change of model or credential.
    ///
    /// The first fallback costs another attempt. A successful fallback
    /// selects HTTP for 30 seconds, then one turn probes WebSockets again.
    /// Warm-ups always use WebSockets. An explicit output token ceiling
    /// is rejected on session creation because the plan cannot honor it.
    pub fn chatgpt_with_http_fallback<D: Dialer>(
        chatgpt: ChatGpt<D>,
        account: AccountId,
        mode: HttpFallback,
    ) -> Result<Self, LlmError> {
        if chatgpt.config().websocket_url != WEBSOCKET_URL
            || chatgpt.config().api_base.as_str() != API_BASE
        {
            return Err(LlmError {
                message: "HTTP fallback requires the public ChatGPT Responses endpoints".into(),
            });
        }
        let policy = Policy::default();
        let connector = Bound {
            connector: ChatGptConnector::new(chatgpt.clone(), account.clone()),
            policy: policy.clone(),
        };
        let transport = Transport::start(connector, Limits::default());
        let endpoint = Plan {
            // A cooldown may start directly over HTTP. It must not
            // replenish retries by switching the transport.
            client: transport::Client::with_quota(
                chatgpt.shared_dialer(),
                transport::Limits::default(),
                transport.retry_quota(),
            ),
            auth: chatgpt,
            account,
            refusal: transport.refusal_slot(),
            policy: policy.clone(),
        };
        let fallback = Fallback {
            policy,
            mode,
            endpoint: Arc::new(endpoint),
        };
        Ok(Self {
            transport,
            fallback: Some(Arc::new(fallback)),
        })
    }
}

pub(super) struct Fallback {
    policy: Policy,
    mode: HttpFallback,
    endpoint: Arc<dyn Endpoint>,
}

impl fmt::Debug for Fallback {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        self.mode.fmt(f)
    }
}

impl Fallback {
    pub(super) fn eligible(&self, lite: bool) -> bool {
        !lite || self.mode == HttpFallback::AllowLocalCancellation
    }

    pub(super) fn respond(
        &self,
        lane: &LaneHandle,
        model: String,
        timestamp: Timestamp,
        full: Body,
        budget: &AttemptBudget,
    ) -> EventStream {
        let probe = match self.policy.choose() {
            Route::WebSocket(probe) => probe,
            Route::Http(generation) => {
                budget.current(|record| {
                    if record.reason == AttemptReason::Initial
                        && record.transport.is_none()
                    {
                        record.reason = AttemptReason::HttpCooldown;
                    }
                });
                return self.endpoint.stream(
                    generation,
                    model,
                    timestamp,
                    full,
                    Reservation::Pending(budget.clone()),
                );
            }
        };
        let mut socket =
            lane.request_with(full.clone(), model.clone(), timestamp, budget);
        let budget = budget.clone();
        let policy = self.policy.clone();
        let endpoint = self.endpoint.clone();
        async move {
            let first = socket.next().await;
            if let Some(probe) = probe {
                probe.finish();
            }
            // A pre-upgrade refusal emits a synthetic Start and Error.
            // Suppress both only with the proof for this exact attempt.
            if matches!(
                first,
                Some(AssistantEvent::Start {
                    response_id: None,
                    ..
                })
            ) && let Some(number) = socket.attempt
                && let Some((activity, generation)) =
                    budget.http_fallback(number)
            {
                drop(socket);
                return endpoint
                    .stream(
                        generation,
                        model,
                        timestamp,
                        full,
                        Reservation::Fallback(activity),
                    )
                    .inspect(move |event| {
                        if matches!(event, AssistantEvent::Done { .. }) {
                            policy.succeeded(generation);
                        }
                    })
                    .boxed();
            }
            stream::iter(first)
                .chain(stream::unfold(socket, |mut response| async move {
                    response.next().await.map(|event| (event, response))
                }))
                .boxed()
        }
        .flatten_stream()
        .boxed()
    }
}

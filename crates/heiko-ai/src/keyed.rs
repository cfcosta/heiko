//! Any provider reached with an API key, or a server on this computer
//! (ADR 0098).
//!
//! Three wire formats cover them: [`chat`] completions, Anthropic's
//! [`messages`] and OpenAI's Responses. A [`Connection`] says which one, at
//! what address and with what key. A model keeps its name inside heiko,
//! `provider:model`, in every event; only the request holds the provider's
//! own.

mod blocks;
mod chat;
mod check;
mod dial;
mod messages;
pub mod server;
#[cfg(test)]
mod tests;
mod turns;

use std::{fmt, sync::Arc};

pub use dial::Local;
use futures_util::future::BoxFuture;
use heiko_ai_types::providers::{self, SoldModel, WireFormat};
use serde_json::{Map, Value, json};
use sha2::{Digest as _, Sha256};
use url::Url;

use crate::{
    event::AssistantEvent,
    files::AccountId,
    http::{self, Dialer, Request},
    llm::{Llm, LlmError, LlmSession},
    message::{Message, Timestamp, Usage},
    refusal::Refusal,
    responses::{
        input::{InputCache, InputItems},
        request::{Settings, Wire, fields_on},
        sse::SseResponsesParser,
    },
    retry::{Class, Recovery},
    sse::{
        Endpoint,
        Payload,
        Source,
        SseLimits,
        SseParser,
        SseTurn,
        classify_common_http_error,
    },
};

/// What a model that cannot see is told of an image.
const UNSEEN_IMAGE: &str = "(There was an image here. You cannot see images.)";

/// One way to reach models: who, where, in what format and with what key.
#[derive(Clone)]
pub struct Connection {
    /// The prefix of its models.
    pub provider: String,
    /// What people call it.
    pub name: String,
    pub wire: WireFormat,
    /// Everything before `/chat/completions`, `/responses` or `/messages`.
    pub url: Url,
    /// A server on this computer takes none.
    pub key: Option<String>,
    pub models: Vec<SoldModel>,
}

impl fmt::Debug for Connection {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Connection")
            .field("provider", &self.provider)
            .field("wire", &self.wire)
            .field("url", &self.url.as_str())
            .field("models", &self.models.len())
            .finish_non_exhaustive()
    }
}

impl Connection {
    /// `model` without this provider's prefix.
    fn own_id<'a>(&self, model: &'a str) -> &'a str {
        providers::split(model)
            .filter(|(provider, _)| *provider == self.provider)
            .map_or(model, |(_, id)| id)
    }

    /// What is known of `model`, named with or without the prefix.
    pub fn model(&self, model: &str) -> SoldModel {
        let id = self.own_id(model);
        self.models
            .iter()
            .find(|sold| sold.id == id)
            .cloned()
            .unwrap_or_else(|| SoldModel::unknown(id))
    }

    fn endpoint(&self) -> Url {
        let path = match self.wire {
            WireFormat::Chat => "chat/completions",
            WireFormat::Responses => "responses",
            WireFormat::Messages => "messages",
        };
        self.at(path)
    }

    /// `path` under the address, keeping a query the address came with.
    fn at(&self, path: &str) -> Url {
        let mut url = self.url.clone();
        let base = url.path().trim_end_matches('/').to_owned();
        url.set_path(&format!("{base}/{path}"));
        url
    }

    fn signed(&self, request: Request) -> Request {
        let native = messages::native(self);
        let mut request = match &self.key {
            Some(key) if native => request.header("x-api-key", key),
            Some(key) => request.bearer(key),
            None => request,
        };
        if self.wire == WireFormat::Messages {
            request = request.header("anthropic-version", messages::VERSION);
        }
        if native {
            request = request.header("anthropic-beta", messages::BETA);
        }
        request
    }

    fn payload(
        &self,
        settings: &Settings,
        source: Source<'_>,
        cache: &mut InputCache,
    ) -> Payload {
        let model = self.model(&settings.model);
        let (at, fields, rows) = match self.wire {
            WireFormat::Chat => (
                "messages",
                chat::fields(self, settings, &model),
                chat::messages(self, settings, &model, source.messages()),
            ),
            WireFormat::Messages => (
                "messages",
                messages::fields(self, settings, &model),
                messages::messages(settings, &model, source.messages()),
            ),
            WireFormat::Responses => {
                return Payload {
                    fields: responses_fields(settings, &model),
                    at: "input",
                    input: match source {
                        Source::History(history) => {
                            cache.input_history(history)
                        }
                        Source::Slice(messages) => cache.items(messages),
                    },
                };
            }
        };
        let mut input = InputItems::default();
        input.append(rows.into_iter().map(Arc::new));
        Payload { fields, at, input }
    }

    /// The whole request body, for a test or a look at what is sent.
    pub fn body(&self, settings: &Settings, transcript: &[Message]) -> Value {
        let mut cache = InputCache::for_model(settings.model.as_str());
        let payload =
            self.payload(settings, Source::Slice(transcript), &mut cache);
        serde_json::to_value(payload).expect("a request is plain JSON")
    }

    fn parser(&self, model: &str, now: Timestamp) -> Parser {
        let rates = self.model(model).cost;
        match self.wire {
            WireFormat::Chat => {
                Parser::Chat(chat::ChatParser::new(model, now, rates))
            }
            WireFormat::Messages => Parser::Messages(
                messages::MessagesParser::new(model, now, rates),
            ),
            WireFormat::Responses => Parser::Responses(
                SseResponsesParser::openai(model.to_owned(), now),
                rates,
            ),
        }
    }

    /// What a refused request means for the person who pays for it.
    pub fn classify(
        &self,
        status: u16,
        body: &str,
    ) -> (Class, String, Option<Refusal>) {
        let parsed = crate::wire_json::parse(body).ok();
        let said = parsed.as_ref().and_then(said);
        // Google and xAI answer 400 to a wrong key.
        let refused_key = status == 401
            || (status == 400
                && said.is_some_and(|text| {
                    text.to_ascii_lowercase().contains("api key")
                }));
        if refused_key {
            let message = format!(
                "{} did not accept your API key. Connect it again on the \
                 Models page.",
                self.name
            );
            return (
                Class::Fatal,
                message.clone(),
                Some(Refusal::new(
                    Recovery::SignInAgain,
                    Some(status),
                    Some("invalid_api_key".into()),
                    None,
                    body.to_owned(),
                    message,
                )),
            );
        }
        let message = match said {
            Some(said) => format!("{}: {said}", self.name),
            None => format!("{} answered with HTTP {status}.", self.name),
        };
        let (class, refusal) =
            classify_common_http_error(status, body, &message, None);
        (class, message, refusal)
    }
}

/// The reason in an error body, in any of the shapes providers use.
fn said(body: &Value) -> Option<&str> {
    let body = body.get(0).unwrap_or(body);
    [
        &body["error"]["message"],
        &body["error"],
        &body["message"],
        &body["detail"],
        &body["errors"][0]["message"],
    ]
    .into_iter()
    .find_map(Value::as_str)
    .map(str::trim)
    .filter(|text| !text.is_empty())
}

fn responses_fields(
    settings: &Settings,
    model: &SoldModel,
) -> Map<String, Value> {
    let mut settings = settings.clone();
    settings.model.clone_from(&model.id);
    settings.reasoning = settings.reasoning.and_then(|e| model.effort(e));
    let wire = Wire {
        reasoning_model: model.reasoning,
        lite: false,
        service_tier: None,
    };
    let mut fields = fields_on(&settings, &wire);
    fields.remove("type");
    fields.insert("stream".into(), json!(true));
    fields
}

/// The run's instructions, with the schema of its answer for a model that
/// cannot be held to one.
fn instructions(settings: &Settings, model: &SoldModel) -> Option<String> {
    let text = settings.instructions.clone().unwrap_or_default();
    let schema =
        settings
            .text_format
            .as_ref()
            .filter(|_| !model.schema)
            .map(|format| {
                format!(
                    "Answer only with JSON that matches this schema, without \
                 any text around it:\n{}",
                    format["schema"]
                )
            });
    let text = match schema {
        Some(schema) if text.is_empty() => schema,
        Some(schema) => format!("{text}\n\n{schema}"),
        None => text,
    };
    (!text.trim().is_empty()).then_some(text)
}

fn plain_id(id: &str, max: usize) -> bool {
    (1..=max).contains(&id.len())
        && id
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-')
}

/// The same id always becomes the same one, so a call and its result still
/// meet.
fn hashed_id(id: &str, max: usize) -> String {
    let mut hash = hex::encode(Sha256::digest(id));
    hash.truncate(max);
    hash
}

enum Parser {
    Chat(chat::ChatParser),
    Messages(messages::MessagesParser),
    Responses(SseResponsesParser, providers::Rates),
}

impl Parser {
    fn inner(&self) -> &dyn SseParser {
        match self {
            Self::Chat(parser) => parser,
            Self::Messages(parser) => parser,
            Self::Responses(parser, _) => parser,
        }
    }

    fn with(
        &mut self,
        read: impl FnOnce(&mut dyn SseParser) -> Vec<AssistantEvent>,
    ) -> Vec<AssistantEvent> {
        match self {
            Self::Chat(parser) => read(parser),
            Self::Messages(parser) => read(parser),
            Self::Responses(parser, rates) => {
                let mut events = read(parser);
                if let Some(
                    AssistantEvent::Done { usage, .. }
                    | AssistantEvent::Error { usage, .. },
                ) = events.last_mut()
                {
                    *usage = blocks::priced(*rates, std::mem::take(usage));
                }
                events
            }
        }
    }
}

impl SseParser for Parser {
    fn accepted(&self) -> bool {
        self.inner().accepted()
    }

    fn error_code(&self) -> Option<&str> {
        self.inner().error_code()
    }

    fn error_status(&self) -> Option<u16> {
        self.inner().error_status()
    }

    fn http_error_usage(&self, usage: &Value) -> Usage {
        self.inner().http_error_usage(usage)
    }

    fn take_refusal(&mut self) -> Option<Refusal> {
        match self {
            Self::Responses(parser, _) => parser.take_refusal(),
            _ => None,
        }
    }

    fn push(&mut self, bytes: &[u8]) -> Vec<AssistantEvent> {
        self.with(|parser| parser.push(bytes))
    }

    fn finish(&mut self) -> Vec<AssistantEvent> {
        self.with(|parser| parser.finish())
    }

    fn finish_with_error(&mut self, error: &str) -> Vec<AssistantEvent> {
        self.with(|parser| parser.finish_with_error(error))
    }
}

/// Models over one [`Connection`].
#[derive(Debug, Clone)]
pub struct Keyed<D: Dialer = Local> {
    endpoint: Endpoint<D, Arc<Connection>>,
    connection: Arc<Connection>,
}

impl<D: Dialer> Keyed<D> {
    pub fn new(dialer: Arc<D>, connection: Connection) -> Self {
        let connection = Arc::new(connection);
        Self {
            endpoint: Endpoint::new(
                dialer,
                connection.clone(),
                AccountId::from_seed(&connection.provider),
            ),
            connection,
        }
    }

    pub fn with_limits(
        mut self,
        limits: http::Limits,
        sse_limits: SseLimits,
    ) -> Self {
        self.endpoint = self.endpoint.with_limits(limits, sse_limits);
        self
    }

    pub fn connection(&self) -> &Connection {
        &self.connection
    }

    pub fn last_refusal(&self) -> Option<Refusal> {
        self.endpoint.last_refusal()
    }
}

impl<D: Dialer> Llm for Keyed<D> {
    fn supports_output_token_limit(&self) -> bool {
        true
    }

    fn open(
        &self,
        settings: Settings,
    ) -> BoxFuture<'static, Result<Box<dyn LlmSession>, LlmError>> {
        let mut cache = InputCache::for_model(settings.model.as_str());
        let (encoder, reader) =
            (self.connection.clone(), self.connection.clone());
        self.endpoint.open(
            settings,
            "provider",
            move |settings, source| {
                encoder.payload(settings, source, &mut cache)
            },
            move |model, now| {
                let parser = reader.parser(&model, now);
                let connection = reader.clone();
                SseTurn::new(model, now, parser, move |status, body| {
                    connection.classify(status, body)
                })
            },
            |account, body, max| async move {
                let connection = &account.auth;
                let request = body.request(connection.endpoint(), max)?;
                Ok(connection.signed(request))
            },
        )
    }
}

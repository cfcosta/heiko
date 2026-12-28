//! HTTP error responses can describe accepted, even billed work.
//! Keep delivery and usage separate from the provider's retry hint.

use serde_json::Value;

use super::{SseParser, SseTurn};
use crate::{
    event::{AssistantEvent, response::reported_usage},
    message::Usage,
    refusal::{Refusal, is_context_overflow},
    retry::{Class, Delivery, Recovery},
};

/// An empty or plain text error can be classified by status. Never
/// interpret a truncated or ambiguous object as a clean refusal.
fn object(body: &str, json: bool) -> Result<Option<Value>, ()> {
    let body = body.trim_start_matches('\u{feff}').trim_start();
    if body.is_empty() || (!json && !body.starts_with(['{', '['])) {
        return Ok(None);
    }
    let value = crate::wire_json::parse(body).map_err(|_| ())?;
    value.is_object().then_some(Some(value)).ok_or(())
}

/// Preserve delivery evidence alongside the caller's message. No transport
/// decision needs to pattern match the public event stream.
pub(super) struct Failure {
    pub delivery: Delivery,
    pub class: Class,
    pub message: String,
    pub usage: Usage,
    pub refusal: Option<Refusal>,
}

impl Failure {
    pub fn fatal(message: String, delivery: Delivery) -> Self {
        Self {
            message,
            delivery,
            class: Class::Fatal,
            usage: Usage::default(),
            refusal: None,
        }
    }
}

impl From<(String, Class, Option<Refusal>)> for Failure {
    fn from(
        (message, class, refusal): (String, Class, Option<Refusal>),
    ) -> Self {
        Self {
            message,
            class,
            refusal,
            delivery: Delivery::Rejected,
            usage: Usage::default(),
        }
    }
}

impl<P, F> SseTurn<P, F>
where
    P: SseParser,
    F: Fn(u16, &str) -> (Class, String, Option<Refusal>),
{
    /// Classifies a non-2xx response, attaching the request id to a
    /// refusal and preserving usage if a generation was acknowledged.
    pub fn http_error(
        &mut self,
        status: u16,
        request_id: Option<String>,
        body: &str,
    ) -> (Vec<AssistantEvent>, Option<Refusal>) {
        if !self.reject() {
            return (Vec::new(), None);
        }
        let failure =
            self.post_error(status, request_id.as_deref(), body, false);
        self.failed(failure)
    }

    pub(super) fn failed(
        &self,
        failure: Failure,
    ) -> (Vec<AssistantEvent>, Option<Refusal>) {
        let events = self.single_error_events(
            failure.message,
            failure.class,
            failure.usage,
        );
        (events, failure.refusal)
    }

    pub(super) fn post_error(
        &self,
        status: u16,
        request_id: Option<&str>,
        body: &str,
        json: bool,
    ) -> Failure {
        let Ok(parsed) = object(body, json) else {
            return Failure::fatal(
                format!("HTTP {status} returned a malformed error object"),
                Delivery::Ambiguous,
            );
        };
        let mut delivery = post_delivery(status);
        let mut usage = Usage::default();
        if let Some(value) = parsed {
            let response =
                value.get("response").or_else(|| value.get("interaction"));
            let counts = reported_usage(&value, response);
            let response = response.unwrap_or(&value);
            if let Some(counts) = counts.filter(|c| c.is_object()) {
                delivery = Delivery::Accepted;
                usage = self.parser.http_error_usage(counts);
            } else if response["id"].is_string()
                || response["output"].is_array()
            {
                delivery = Delivery::Accepted;
            } else if counts.is_some_and(|c| !c.is_null()) {
                delivery = Delivery::Ambiguous;
            }
        }
        let (mut class, message, mut refusal) = (self.classify)(status, body);
        // A provider error code describes the cause. The status still
        // constrains what can safely be sent again, even with Retry-After.
        let permitted = match class {
            Class::Retryable => matches!(status, 408 | 429 | 503),
            Class::ContextOverflow => matches!(status, 400 | 413),
            Class::Fatal => true,
        };
        if !permitted || delivery != Delivery::Rejected {
            class = Class::Fatal;
            refusal = refusal.filter(|r| r.class() == Class::Fatal);
        }
        if let Some(ref mut r) = refusal
            && r.request_id.is_none()
        {
            r.request_id = request_id.map(str::to_owned);
        }
        Failure {
            message,
            class,
            usage,
            refusal,
            delivery,
        }
    }
}

/// This applies to an inference POST, never to an upgrade or a dial.
/// A proxy can return 502 or 504 after the origin has processed the
/// request. A generic 500 provides no stronger evidence. Only a refusal
/// allows another send (RFC 9110 sections 9.2.2 and 15.6).
pub(super) fn post_delivery(status: u16) -> Delivery {
    match status {
        400..=499 | 503 => Delivery::Rejected,
        _ => Delivery::Ambiguous,
    }
}

/// A typed denial takes precedence over a transient status or wording
/// that resembles an overflow. Only fall back to overflow text for
/// request-size failures. Authentication failures never cause replays.
pub fn classify_common_http_error(
    status: u16,
    body: &str,
    message: &str,
    sign_in_message: Option<&str>,
) -> (Class, Option<Refusal>) {
    let parsed = match object(body, false) {
        Ok(value) => value,
        Err(()) => return (Class::Fatal, None),
    };
    let error = parsed
        .as_ref()
        .map(|value| value.get("error").unwrap_or(value));
    let field = |name: &str| error.and_then(|e| e.get(name)?.as_str());
    let code = field("code");
    let kind = field("type");
    let recovery = match status {
        401 => Some(Recovery::SignInAgain),
        403 => Some(Recovery::Restricted),
        402 => Some(Recovery::UsageLimit),
        _ => [code, kind]
            .into_iter()
            .flatten()
            .find_map(|value| match value {
                "insufficient_quota"
                | "insufficient_credits"
                | "billing_hard_limit_reached" => Some(Recovery::UsageLimit),
                "invalid_api_key" | "authentication_error" => {
                    Some(Recovery::SignInAgain)
                }
                "billing_not_active"
                | "account_deactivated"
                | "permission_error" => Some(Recovery::Restricted),
                code => Recovery::of_code(code)
                    .filter(|r| *r != Recovery::RetryLater),
            }),
    };
    if let Some(recovery) = recovery {
        let reason = if recovery == Recovery::SignInAgain {
            sign_in_message.unwrap_or(message)
        } else {
            message
        };
        return (
            Class::Fatal,
            Some(Refusal::new(
                recovery,
                Some(status),
                code.or(kind).map(str::to_owned),
                None,
                body.to_owned(),
                reason,
            )),
        );
    }
    match status {
        400 | 413
            if crate::retry::is_context_overflow(code)
                || is_context_overflow(message)
                || is_context_overflow(body) =>
        {
            (Class::ContextOverflow, None)
        }
        408 | 429 | 503 => (Class::Retryable, None),
        _ => (Class::Fatal, None),
    }
}

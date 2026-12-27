//! Responses collapses several unrelated failures into server_error.
//! The specific kind is on the response object, outside its error.
//! <https://openrouter.ai/docs/api/reference/errors-and-debugging>

use serde_json::Value;

use crate::{
    refusal::Refusal,
    retry::{Class, Recovery},
};

pub(crate) struct Failure<'a> {
    pub kind: &'a str,
    pub class: Class,
    pub refusal: Option<Refusal>,
}

pub(crate) fn classify<'a>(
    frame: &'a Value,
    status: Option<u16>,
    accepted: bool,
    message: &str,
    body: impl FnOnce() -> String,
) -> Option<Failure<'a>> {
    let response = frame.get("response").unwrap_or(frame);
    let kind = response
        .get("error_type")
        .or_else(|| frame.get("error_type"))?
        .as_str()?;
    let code = response
        .get("error")
        .and_then(|e| e.get("code"))
        .or_else(|| response.get("code"))
        .and_then(Value::as_str);
    let mut class = Class::Fatal;
    let recovery = match kind {
        "authentication" => Some(Recovery::SignInAgain),
        "payment_required" | "token_limit_exceeded" => {
            Some(Recovery::UsageLimit)
        }
        "permission_denied" | "content_policy_violation" | "refusal" => {
            Some(Recovery::Restricted)
        }
        "invalid_request" | "invalid_prompt" | "string_too_long"
        | "payload_too_large" | "unprocessable" => Some(Recovery::FixRequest),
        "context_length_exceeded"
            if !accepted
                && matches!(status, None | Some(400 | 413))
                && matches!(
                    code,
                    None | Some("invalid_prompt" | "context_length_exceeded")
                ) =>
        {
            class = Class::ContextOverflow;
            None
        }
        "rate_limit_exceeded" | "provider_overloaded"
            if !accepted
                && matches!(status, None | Some(429 | 503))
                && matches!(
                    code,
                    None | Some("server_error" | "rate_limit_exceeded")
                ) =>
        {
            class = Class::Retryable;
            Some(Recovery::RetryLater)
        }
        // A timeout or invalid upstream response does not prove rejection.
        // A future unknown failure is not permission to replay either.
        _ => None,
    };
    Some(Failure {
        kind,
        class,
        refusal: recovery.map(|r| {
            Refusal::new(
                r,
                status,
                Some(kind.to_owned()),
                None,
                body(),
                message,
            )
        }),
    })
}

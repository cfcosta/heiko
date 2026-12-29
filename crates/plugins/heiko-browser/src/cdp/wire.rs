//! The shapes accepted from a Chromium DevTools socket.

use serde::{Deserialize, Serialize};
use serde_json::Value;

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Request {
    pub id: u64,
    pub method: String,
    pub params: Value,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub session_id: Option<String>,
}

#[derive(Debug, Deserialize, thiserror::Error)]
#[error("CDP error {code}: {message}")]
pub(crate) struct ProtocolError {
    code: i64,
    message: String,
}

/// A response carries exactly one result or error. Events never have an id.
#[derive(Debug, Deserialize)]
#[serde(untagged, deny_unknown_fields)]
pub(crate) enum Frame {
    Success {
        id: u64,
        result: Value,
        #[serde(rename = "sessionId")]
        _session: Option<String>,
    },
    Failure {
        id: u64,
        error: ProtocolError,
        #[serde(rename = "sessionId")]
        _session: Option<String>,
    },
    Event {
        method: Event,
        #[serde(default)]
        params: Value,
        #[serde(rename = "sessionId")]
        _session: Option<String>,
    },
}

#[derive(Debug, Deserialize)]
pub(crate) enum Event {
    #[serde(rename = "Target.detachedFromTarget")]
    Detached,
    #[serde(other)]
    Other,
}

#[derive(Debug, Deserialize)]
#[serde(try_from = "SessionReply")]
pub(crate) struct Session(String);

#[derive(Deserialize)]
struct SessionReply {
    #[serde(rename = "sessionId")]
    id: String,
}

impl TryFrom<SessionReply> for Session {
    type Error = &'static str;

    fn try_from(reply: SessionReply) -> Result<Self, Self::Error> {
        if reply.id.trim().is_empty() {
            return Err("missing browser session id");
        }
        Ok(Self(reply.id))
    }
}

impl Session {
    pub fn id(&self) -> &str {
        &self.0
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    #[test]
    fn rejects_ambiguous_replies_and_missing_outcomes() {
        for value in [
            json!({"id":1,"result":{},"error":{"code":1,"message":"failed"}}),
            json!({"id":1,"method":"event"}),
            json!({"id":1}),
            json!({"id":"1","result":{}}),
            json!({"id":1,"error":{}}),
        ] {
            assert!(serde_json::from_value::<Frame>(value).is_err());
        }
    }

    #[test]
    fn decodes_scoped_replies_and_events() {
        let reply = json!({"id":7,"sessionId":"session","result":{}});
        assert!(matches!(
            serde_json::from_value(reply),
            Ok(Frame::Success { id: 7, .. })
        ));
        let event =
            json!({"method":"Page.loadEventFired","sessionId":"session"});
        assert!(matches!(
            serde_json::from_value(event),
            Ok(Frame::Event { .. })
        ));
    }
}

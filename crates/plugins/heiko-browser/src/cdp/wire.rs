//! Chrome DevTools Protocol (CDP) JSON-RPC wire framing.
//!
//! Preserves the optional flat-session `sessionId` field on requests,
//! responses, and events so multiplexed target sessions round-trip cleanly.

use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

/// An outgoing CDP JSON-RPC command request.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CdpRequest {
    pub id: u64,
    pub method: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub params: Option<Value>,
    #[serde(
        rename = "sessionId",
        default,
        skip_serializing_if = "Option::is_none"
    )]
    pub session_id: Option<String>,
}

impl CdpRequest {
    /// Builds a new CDP request.
    pub fn new(
        id: u64,
        method: impl Into<String>,
        params: Option<Value>,
        session_id: Option<String>,
    ) -> Self {
        Self {
            id,
            method: method.into(),
            params,
            session_id,
        }
    }
}

/// A CDP JSON-RPC error object returned inside a [`CdpResponse`].
#[derive(
    Debug, Clone, PartialEq, Eq, Serialize, Deserialize, thiserror::Error,
)]
#[error("CDP error {code}: {message}")]
pub struct CdpError {
    pub code: i64,
    pub message: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub data: Option<Value>,
}

/// An incoming CDP JSON-RPC response matched to a prior [`CdpRequest`] by `id`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CdpResponse {
    pub id: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub result: Option<Value>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<CdpError>,
    #[serde(
        rename = "sessionId",
        default,
        skip_serializing_if = "Option::is_none"
    )]
    pub session_id: Option<String>,
}

impl CdpResponse {
    /// Converts the response into `Ok(result)` or `Err(error)`.
    ///
    /// When neither `error` nor `result` is present, yields an empty JSON object.
    pub fn into_result(self) -> Result<Value, CdpError> {
        if let Some(err) = self.error {
            Err(err)
        } else {
            Ok(self.result.unwrap_or_else(|| json!({})))
        }
    }
}

/// An incoming unsolicited CDP event notification.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CdpEvent {
    pub method: String,
    #[serde(default)]
    pub params: Value,
    #[serde(
        rename = "sessionId",
        default,
        skip_serializing_if = "Option::is_none"
    )]
    pub session_id: Option<String>,
}

/// A decoded incoming CDP WebSocket text frame.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum IncomingFrame {
    Response(CdpResponse),
    Event(CdpEvent),
}

/// Errors returned while encoding or decoding CDP JSON-RPC frames.
#[derive(Debug, thiserror::Error)]
pub enum WireError {
    #[error("invalid CDP JSON: {0}")]
    InvalidJson(#[from] serde_json::Error),
    #[error("malformed CDP frame: {0}")]
    MalformedFrame(String),
}

/// Serializes a [`CdpRequest`] into a JSON-RPC text frame.
pub fn encode_request(req: &CdpRequest) -> Result<String, WireError> {
    Ok(serde_json::to_string(req)?)
}

/// Decodes a JSON-RPC text frame into either a [`CdpResponse`] or a [`CdpEvent`].
pub fn decode_frame(text: &str) -> Result<IncomingFrame, WireError> {
    let value: Value = serde_json::from_str(text)?;
    let Some(obj) = value.as_object() else {
        return Err(WireError::MalformedFrame(
            "expected JSON object".to_string(),
        ));
    };

    let has_id = obj.contains_key("id");
    let has_method = obj.contains_key("method");

    match (has_id, has_method) {
        (true, false) => {
            let response: CdpResponse = serde_json::from_value(value)?;
            Ok(IncomingFrame::Response(response))
        }
        (false, true) => {
            let event: CdpEvent = serde_json::from_value(value)?;
            Ok(IncomingFrame::Event(event))
        }
        (true, true) => Err(WireError::MalformedFrame(
            "frame has both `id` and `method`".to_string(),
        )),
        (false, false) => Err(WireError::MalformedFrame(
            "frame missing both `id` and `method`".to_string(),
        )),
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    #[test]
    fn encode_request_omits_absent_optional_fields() {
        let req = CdpRequest::new(1, "Target.getTargets", None, None);
        let encoded = encode_request(&req).unwrap();
        let parsed: Value = serde_json::from_str(&encoded).unwrap();
        assert_eq!(parsed, json!({ "id": 1, "method": "Target.getTargets" }));
    }

    #[test]
    fn encode_request_preserves_session_id_and_params() {
        let req = CdpRequest::new(
            7,
            "Page.navigate",
            Some(json!({ "url": "https://example.com" })),
            Some("sess-42".into()),
        );
        let encoded = encode_request(&req).unwrap();
        let parsed: Value = serde_json::from_str(&encoded).unwrap();
        assert_eq!(
            parsed,
            json!({
                "id": 7,
                "method": "Page.navigate",
                "params": { "url": "https://example.com" },
                "sessionId": "sess-42"
            })
        );
    }

    #[test]
    fn decode_response_preserves_session_id_and_result() {
        let raw = r#"{"id":12,"result":{"frameId":"F1"},"sessionId":"sess-9"}"#;
        let frame = decode_frame(raw).unwrap();
        assert_eq!(
            frame,
            IncomingFrame::Response(CdpResponse {
                id: 12,
                result: Some(json!({ "frameId": "F1" })),
                error: None,
                session_id: Some("sess-9".into()),
            })
        );
    }

    #[test]
    fn decode_error_response() {
        let raw = r#"{"id":5,"error":{"code":-32000,"message":"Target closed","data":"gone"},"sessionId":"s1"}"#;
        let frame = decode_frame(raw).unwrap();
        let IncomingFrame::Response(resp) = frame else {
            panic!("expected response");
        };
        assert_eq!(resp.id, 5);
        assert_eq!(resp.session_id.as_deref(), Some("s1"));
        let err = resp.into_result().unwrap_err();
        assert_eq!(err.code, -32000);
        assert_eq!(err.message, "Target closed");
        assert_eq!(err.data, Some(json!("gone")));
    }

    #[test]
    fn decode_event_preserves_session_id_and_defaults_missing_params() {
        let raw = r#"{"method":"Target.detachedFromTarget","sessionId":"s-top","params":{"sessionId":"s-child","targetId":"t-1"}}"#;
        let frame = decode_frame(raw).unwrap();
        assert_eq!(
            frame,
            IncomingFrame::Event(CdpEvent {
                method: "Target.detachedFromTarget".into(),
                params: json!({ "sessionId": "s-child", "targetId": "t-1" }),
                session_id: Some("s-top".into()),
            })
        );

        let no_params = r#"{"method":"Page.loadEventFired"}"#;
        let frame = decode_frame(no_params).unwrap();
        assert_eq!(
            frame,
            IncomingFrame::Event(CdpEvent {
                method: "Page.loadEventFired".into(),
                params: Value::Null,
                session_id: None,
            })
        );
    }

    #[test]
    fn decode_rejects_malformed_frames() {
        assert!(matches!(
            decode_frame("not json"),
            Err(WireError::InvalidJson(_))
        ));
        assert!(matches!(
            decode_frame("[1, 2, 3]"),
            Err(WireError::MalformedFrame(_))
        ));
        assert!(matches!(
            decode_frame("{}"),
            Err(WireError::MalformedFrame(_))
        ));
        assert!(matches!(
            decode_frame(r#"{"id":1,"method":"Page.enable"}"#),
            Err(WireError::MalformedFrame(_))
        ));
        assert!(matches!(
            decode_frame(r#"{"id":"not-a-number","result":{}}"#),
            Err(WireError::InvalidJson(_))
        ));
    }
}

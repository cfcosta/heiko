//! End-to-end alternatives to driving the raw HTTP client. The peer
//! compares each POST to the public uncached conversion, byte for byte.

use std::{path::Path, sync::Arc};

use heiko_ai::{
    google,
    http::Limits,
    llm::{Llm, Settings},
    message::Message,
    openrouter,
};
use heiko_testing::inference;
use serde_json::{Value, json};

use super::{https::Peer, sse};

pub fn fixture(
    provider: &str,
    settings: &Settings,
    input: &[Message],
    payload: usize,
    deltas: usize,
) -> (Value, Vec<u8>) {
    let body = match provider {
        "google" => google::build_request_body(settings, input),
        "openrouter" => openrouter::build_request_body(settings, input),
        "raw" => {
            json!({"model":"test","input":"x".repeat(payload),"stream":true,"store":false})
        }
        _ => panic!("PROVIDER must be raw, google or openrouter"),
    };
    if provider != "google" {
        return (
            body,
            sse::openrouter_sse_payload(
                "id",
                &vec!["delta"; deltas],
                false,
                11,
                7,
            ),
        );
    }
    let mut data = sse::sse_data_frame(&json!({
        "event_type": "step.start", "step":{"type":"model_output","content":[]}
    }));
    let chunk = sse::sse_data_frame(&json!({
        "event_type":"step.delta","delta":{"type":"text","text":"delta"}
    }));
    data.push_str(&chunk.repeat(deltas));
    data.push_str(&sse::sse_data_frame(&json!({"event_type":"step.stop"})));
    data.push_str(&sse::sse_data_frame(&json!({
        "event_type":"interaction.completed","interaction":{
            "id":"id","status":"completed","usage":{
                "total_input_tokens":11,"total_output_tokens":7,"total_tokens":18
            }
        }
    })));
    (body, data.into_bytes())
}

pub async fn client(
    provider: &str,
    peer: &Peer,
    limits: Limits,
    dir: &Path,
) -> Option<Arc<dyn Llm>> {
    let port = peer.url.port().unwrap();
    match provider {
        "google" => {
            let mut endpoints = inference::google_mock_endpoints(port);
            endpoints.api_base_url = peer.url.join("/v1beta").unwrap();
            let model =
                inference::google_with_dialer(dir, endpoints, peer.tls.clone())
                    .await;
            Some(Arc::new(model.with_limits(limits, Default::default())))
        }
        "openrouter" => {
            let mut endpoints = inference::openrouter_endpoints(port);
            endpoints.api_base_url = peer.url.join("/api/v1").unwrap();
            let model = inference::openrouter_with_dialer(
                dir,
                endpoints,
                peer.tls.clone(),
            )
            .await;
            Some(Arc::new(model.with_limits(limits, Default::default())))
        }
        _ => None,
    }
}

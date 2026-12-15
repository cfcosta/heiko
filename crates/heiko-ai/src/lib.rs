//! OpenAI Responses over WebSocket: types, events, connection pool, retry and cost.

pub mod cbor_json;
pub mod chatgpt;
pub mod client;
pub mod cost;
pub mod event;
pub mod files;
pub mod google;
pub mod http;
pub mod llm;
pub mod message;
pub mod model;
pub mod oauth;
pub mod openrouter;
pub mod partial_json;
pub mod refusal;
pub mod responses;
pub mod retry;
pub mod sse;
pub mod time;
pub mod ws;

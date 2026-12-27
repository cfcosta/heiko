//! Every integration test of heiko-ai, in one binary: linking one
//! rather than one per file is most of what building the tests
//! costs (docs/reference/testing.md, "One binary per crate").

mod chatgpt;
mod chatgpt_fallback;
mod chatgpt_properties;
mod chatgpt_store;
mod chatgpt_transport;
mod client;
mod common;
mod continuation;
mod cost;
mod event;
mod files;
mod google_auth;
mod google_interactions;
mod http_stream;
mod lane;
mod message;
mod model;
mod openrouter;
mod partial_json;
mod plan_models;
mod pool;
mod prompt_cache;
mod responses_input;
mod responses_request;
mod responses_stream;
mod retry;
mod sse_and_oauth;
mod transport;
mod ws_connection;

//! Streaming inference, pooled HTTP and WebSocket connections, retry and cost.
//!
//! Create an account client and share it across runs. Each run opens its
//! own [session](llm::LlmSession). Choose [ChatGPT](client::OpenAi),
//! [Google](google::Google), [OpenRouter](openrouter::OpenRouter) or
//! [any provider that takes a key](keyed::Keyed).
//! Use [`call::InferenceCall`] to drive one input through retries under a
//! shared [`retry::AttemptBudget`]. Append messages to a [`history::Transcript`]
//! to reuse previous input conversions.

mod admission;
pub mod call;
pub mod chatgpt;
pub mod client;
pub mod cost;
pub mod event;
pub mod files;
pub mod google;
pub mod history;
pub mod http;
pub mod keyed;
pub mod llm;
pub use heiko_ai_types::{model, providers};
pub use heiko_messages as message;
pub mod oauth;
pub mod openrouter;
pub mod partial_json;
pub mod refusal;
pub mod responses;
pub mod retry;
pub mod sse;
pub mod time;
mod wire_json;
pub mod ws;

// Compile the standalone example without duplicating it in the API docs.
#[cfg(doctest)]
#[doc = include_str!("../README.md")]
struct Readme;

//! Renderer-agnostic typed state projections serialized into `window.state`.
//!
//! Every struct here derives [`serde::Serialize`] with
//! `#[serde(skip_serializing_if = "Option::is_none")]` on optional fields so
//! `None` omits the key (arriving as `nil` in Luau) without post-pass null
//! stripping.

pub mod agents;
pub mod issues;
pub mod models;
pub mod nav;
pub mod plugin_details;
pub mod review;
pub mod run;
pub mod setup;
pub mod workspace;

//! Integration tests and models of `heiko-ui`, in one
//! binary: linking one rather than one per file is most of what building the
//! tests costs (docs/reference/testing.md, "One binary per crate").

mod client_agent_roundtrip;
mod client_device_author_gate;
mod client_public_bundle_fork;
mod client_sync_effect_model;
mod client_upgrade_gate;
mod common;
mod headless_workspace;
mod phone_views;
mod queue_model;
mod shipping_coordinator_model;
mod sync_seam_model;
mod title_policy_picker;

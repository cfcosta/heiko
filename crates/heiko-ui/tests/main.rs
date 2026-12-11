//! Plugin-free integration tests and sans-I/O models of `heiko-ui`, in one
//! binary: linking one rather than one per file is most of what building the
//! tests costs (docs/reference/testing.md, "One binary per crate").

mod headless_workspace;
mod phone_views;
mod queue_model;
mod shipping_coordinator_model;
mod sync_seam_model;

//! heiko's interface in GPUI: a desktop layout with the run list, the
//! transcript and an inspector, and a one-column phone layout below
//! 720 px, with every plugin's views.
//!
//! The crate draws runs; it does not start them. A host wires it to
//! agents in two directions:
//!
//! - **In:** every [`HostUpdate`](update::HostUpdate) a host applies goes
//!   to [`Workspace::apply`]: the events runs stream, the catalog, what
//!   plugins answered.
//! - **Out:** the workspace emits a [`WorkspaceEvent`] when the user
//!   starts, steers, cancels or forks a run. Subscribe to it and call the
//!   matching `Agent` or `Run` method.
//!
//! ```ignore
//! let workspace = cx.new(|cx| Workspace::new("heiko-agent", vec![], catalog, window, cx));
//! cx.subscribe(&workspace, move |workspace, event, cx| match event {
//!     WorkspaceEvent::NewRun { prompt, .. } => {
//!         let run = agent.start(prompt, &store);
//!         // Apply what `run` streams as `HostUpdate::Event`s.
//!     }
//!     WorkspaceEvent::Cancel { run } => runs[run].cancel(),
//!     _ => {}
//! })
//! .detach();
//! ```
//!
//! heiko-ui's host is that wiring for a real coding agent, on the computer.
//! On a phone, [`remote`] is: it pairs with the heiko on a computer and
//! applies what that heiko's host applies. Onboarding ([`setup`]) and pull
//! requests ([`pull_request`]) follow the same pattern: the workspace
//! emits a request, the host answers with a [`HostUpdate`](update::HostUpdate).
//! So does a phone's pairing ([`pairing`]): the workspace emits a
//! [`PairRequest`](pairing::PairRequest), and the phone's remote answers
//! with [`Workspace::update_pairing`].

pub mod attach;
pub mod attention;
pub mod crew;
pub mod inbox;
pub mod motion;
pub mod picker;
pub mod pictures;
pub mod plugins;
pub mod remote;
pub mod repos;
pub mod search;
pub mod slash;
pub mod tree_inputs;
pub mod tree_widgets;
pub mod ui;
pub mod views;
pub mod workspace;

use gpui::App;
pub use heiko_ui_kit::{assets, input, markdown, theme};
pub use heiko_ui_state::{
    blobs,
    catalog,
    class_a,
    class_b,
    models,
    pairing,
    phones,
    pull_request,
    queue,
    route,
    setup,
    titles,
    update,
    view,
};
pub use workspace::{SystemBars, Workspace, WorkspaceEvent};

/// Sets up what the interface needs once per app: fonts, the theme and
/// the text field's keys.
pub fn init(cx: &mut App) {
    heiko_ui_kit::init(cx);
    workspace::bind_keys(cx);
    heiko_ui_kit::terminal::bind_keys(cx);
}

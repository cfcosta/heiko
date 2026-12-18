//! Dedicated UI-only plugin crate owning the `outputs_read` and
//! `outputs_destination` [`heiko_ui_plugin::client_surface::ClientSurface`]s
//! for the built-in `heiko-outputs` Luau plugin (ADR 0089).

pub mod outputs_destination_surface;
pub mod outputs_read_surface;

use heiko_ui_plugin::{Declaration, Manifest, UiPlugin};

/// Registry name for the UI-only `heiko-outputs` client-surface host.
pub const NAME: &str = "heiko-outputs-ui";

/// UI-only plugin registering `OutputsReadSurface` and
/// `OutputsDestinationSurface`.
#[derive(Debug, Clone, Copy, Default)]
pub struct OutputsUi;

impl UiPlugin for OutputsUi {
    type State = ();
    type Data = ();
    type ProjectData = ();
    type Settings = ();

    fn name(&self) -> &'static str {
        NAME
    }

    fn declaration(&self) -> Declaration {
        Declaration::new()
    }

    fn manifest(&self) -> Manifest<Self> {
        Manifest::new()
            .client_surface(outputs_read_surface::OutputsReadSurface)
            .client_surface(
                outputs_destination_surface::OutputsDestinationSurface,
            )
    }
}

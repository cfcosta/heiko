//! Availability of the TypeSafe decision service.

pub use heiko_ui_plugin::decide::{Data, Stats};
use heiko_ui_plugin::{Declaration, Manifest, UiPlugin, ViewCx};

use crate::{NAME, SYSTEM_ONE_URL};

/// Whether a TypeSafe key is saved, as another plugin's view reads it:
/// what its rows say when the decider cannot be asked.
pub fn keyed<P: UiPlugin>(view: &ViewCx<'_, P>) -> bool {
    view.data_of(&DecideUi).is_some_and(Data::available)
}

/// heiko-decide with its UI.
#[derive(Debug, Clone, Copy, Default)]
pub struct DecideUi;

impl UiPlugin for DecideUi {
    type State = ();
    type Data = Data;
    type ProjectData = ();
    type Settings = ();

    fn name(&self) -> &'static str {
        NAME
    }

    fn declaration(&self) -> Declaration {
        let host = SYSTEM_ONE_URL
            .trim_start_matches("https://")
            .split('/')
            .next()
            .unwrap_or_default();
        Declaration::new()
            .provides(&[
                crate::SERVICE,
                heiko_ui_plugin::services::names::DECIDE_KEY,
            ])
            .network(&[host])
            .secrets(&["typesafe"])
    }

    fn manifest(&self) -> Manifest<Self> {
        Manifest::new()
    }
}

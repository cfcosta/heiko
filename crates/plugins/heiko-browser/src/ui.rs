//! Register the headless browser as a tool provider.

use heiko_ui_plugin::{Declaration, Manifest, Seam, UiPlugin};

use crate::{NAME, Settings};

#[derive(Debug, Clone, Copy, Default)]
pub struct BrowserUi;

impl UiPlugin for BrowserUi {
    type State = ();
    type Data = ();
    type Settings = Settings;

    fn name(&self) -> &'static str {
        NAME
    }

    fn declaration(&self) -> Declaration {
        Declaration::new()
            .after(&["heiko-decide"])
            .before(&["heiko-codemode"])
            .seams(&[Seam::Tools, Seam::Finish])
            .services(&["heiko.decide"])
    }

    fn manifest(&self) -> Manifest<Self> {
        Manifest::new()
    }
}

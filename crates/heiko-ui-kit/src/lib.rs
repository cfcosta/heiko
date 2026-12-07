//! heiko's design language, shared by `heiko-ui` and every plugin's UI (ADR
//! 0017): the theme's tokens, the bundled icons and fonts, the shared
//! components, the text field, and marked-up text.
//!
//! Screens take their look from here and never write their own sizes or
//! colors; [`design::check`] keeps each crate that way.

pub mod assets;
pub mod components;
pub mod diff;
pub use heiko_ui_data::{design, format, markdown, ticker};
pub mod input;
pub mod pieces;
pub mod probe;
pub mod prose;
pub mod select;
pub mod syntax;
pub mod terminal;
pub mod theme;

use gpui::App;
#[cfg(target_os = "linux")]
use zed_font_kit as _;

/// Sets up what the design language needs once per app: the fonts, the
/// theme, the text field's keys and copying selected text.
pub fn init(cx: &mut App) {
    if let Err(error) = assets::load_fonts(cx) {
        eprintln!("heiko-ui-kit: could not load the bundled fonts: {error}");
    }
    cx.set_global(theme::Theme::heiko());
    input::bind_keys(cx);
    select::init(cx);
}

//! Any model provider that takes an API key, and model servers of the
//! person's own, as one plugin filling `heiko.provider` (ADR 0098).
//!
//! A provider is a row of the catalog in `heiko-ai-types`, not a plugin of
//! its own. A key is tried before it is kept, in a file only its owner can
//! read, and nothing it is shown to holds it.

#[cfg(feature = "host")]
mod computer;
#[cfg(feature = "host")]
mod half;
#[cfg(feature = "host")]
mod provider;
#[cfg(feature = "host")]
mod saved;
mod ui;

#[cfg(feature = "host")]
pub use computer::{Computer, LocalServer, ThisComputer};
#[cfg(feature = "host")]
pub use half::KeysHost;
pub use heiko_ui_plugin::keys::NAME;
pub use ui::KeysUi;

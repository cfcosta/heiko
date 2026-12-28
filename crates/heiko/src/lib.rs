//! heiko on the computer: the desktop app, re-exporting the headless host
//! composition root from [`heiko_host_app`] (ADR 0030, ADR 0069).

pub use heiko_host_app::{
    app_services,
    install,
    load_built_in_plugins,
    plugins,
};

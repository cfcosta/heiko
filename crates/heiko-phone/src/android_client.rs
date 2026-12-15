//! Direct boot of the compile-time embedded Luau root on Android.
//!
//! Android boots directly from the embedded `client/default/src/*.luau`
//! modules compiled into `heiko-ui-rune` — no `assets/client/default.bundle`
//! archive or `.sha256` sidecar is required in the APK.

use heiko_ui_rune::RuneShellState;
use heiko_ui_state::remote::Platform;
use rune::App;

pub(crate) fn boot(platform: Platform) -> std::io::Result<App<RuneShellState>> {
    crate::rune_phone::phone_app(platform)
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use super::*;

    #[test]
    fn android_client_boots_embedded_default_luau_root_without_apk_assets() {
        let dir = tempfile::tempdir().unwrap();
        let platform = Platform {
            dir: dir.path().to_owned(),
            scan: Arc::new(|| Ok(None)),
            name: "Android embedded test".into(),
        };
        let app = boot(platform);
        assert!(
            app.is_ok(),
            "embedded Android phone app should boot cleanly"
        );
    }
}

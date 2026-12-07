//! heiko's interface on an Android phone.
//!
//! The phone runs no agent: it pairs with the heiko on a computer and
//! shows and steers its runs (decision 0013), through heiko-ui-remote's
//! `heiko_ui_remote::remote`. Pairing reads the computer's code in
//! heiko's own viewfinder: a Java activity (`HeikoViewfinder`, on CameraX,
//! without Google Play services) shows the camera's preview full screen
//! and hands each frame's luminance, one at a time, to [`qr`] over JNI,
//! until one holds a heiko pairing code. It asks for the camera the first
//! time; without it, the address and code can be typed instead.
//!
//! While connected, what the computer's agents leave the person (a note,
//! a question) and an agent that reaches its cap show as Android
//! notifications, through `HeikoNotices` (ADR 0037). There is no push: a
//! phone that is not connected hears nothing until it is.
//!
//! To build the APK, from the repository's root:
//!
//! ```text
//! nix build .#heiko-phone-apk      # result/heiko-phone-debug.apk
//! nix run .#heiko-phone-install    # adb install -r on the phone adb sees
//! ```
//!
//! Nix cross-compiles this crate with the NDK's clang (API 31, arm64),
//! then runs the Gradle project in `android/` offline, from the
//! dependencies recorded in `android/deps.json`. After changing what
//! Gradle fetches (a plugin, CameraX, any dependency), rerun
//! `scripts/update-android-deps.sh` to record them again. Every debug
//! build is signed with `android/debug.keystore`, a public key committed
//! so that builds install over each other; it is never for a release.
//!
//! The same build by hand, in the flake's `android` shell (`nix develop
//! .#android`), fetching from Google's Maven:
//!
//! ```text
//! cargo ndk -t arm64-v8a -P 31 -o crates/heiko-phone/android/app/src/main/jniLibs \
//!     build -p heiko-phone --release
//! gradle -p crates/heiko-phone/android assembleDebug
//! ```
//!
//! The phone depends on heiko-ui-remote, with each plugin's views and none
//! of their host halves: none of the plugins' tools, nor Luau, jj-lib or
//! the MCP client,
//! come along. The APK still carries the NDK's `libc++_shared.so`,
//! which Luau needed, until one without it is shown to load
//! (`CARGO_NDK_LINK_LIBCXX_SHARED` in the shell).
//! The shell's APK is
//! `crates/heiko-phone/android/app/build/outputs/apk/debug/app-debug.apk`.

pub mod qr;
pub mod rune_phone;

#[cfg(target_os = "android")]
mod android;

/// Unpacks `(top_px << 32) | bottom_px` from `GpuiInputActivity.gpuiSystemBarInsetsPx()`
/// into logical `(top, bottom)` dp using `scale_factor`.
pub fn unpack_system_bar_insets(packed: i64, scale_factor: f32) -> (f32, f32) {
    let bits = packed as u64;
    let top_px = (bits >> 32) as u32 as f32;
    let bottom_px = (bits & 0xFFFF_FFFF) as u32 as f32;
    let scale = if scale_factor.is_finite() && scale_factor > 0.0 {
        scale_factor
    } else {
        1.0
    };
    (top_px / scale, bottom_px / scale)
}

#[cfg(test)]
mod tests {
    use super::unpack_system_bar_insets;

    #[test]
    fn unpacks_physical_system_bar_insets_into_logical_dp() {
        let packed = ((120_i64) << 32) | 72_i64;
        assert_eq!(unpack_system_bar_insets(packed, 3.0), (40.0, 24.0));
        assert_eq!(unpack_system_bar_insets(0, 3.0), (0.0, 0.0));
        assert_eq!(unpack_system_bar_insets(packed, 0.0), (120.0, 72.0));
    }

    #[hegel::test(test_cases = 100)]
    fn unpack_system_bar_insets_is_always_finite_and_non_negative(
        tc: hegel::TestCase,
    ) {
        use hegel::generators as gs;

        let top_px = tc.draw(gs::integers::<u32>());
        let bottom_px = tc.draw(gs::integers::<u32>());
        let packed = (((top_px as u64) << 32) | (bottom_px as u64)) as i64;
        let scale = match tc.draw(gs::integers::<u8>().max_value(5)) {
            0 => 0.0,
            1 => -2.0,
            2 => f32::NAN,
            3 => f32::INFINITY,
            4 => f32::NEG_INFINITY,
            _ => tc.draw(gs::floats::<f32>().min_value(0.25).max_value(8.0)),
        };
        let (top, bottom) = unpack_system_bar_insets(packed, scale);
        assert!(top.is_finite() && top >= 0.0, "top={top} scale={scale}");
        assert!(
            bottom.is_finite() && bottom >= 0.0,
            "bottom={bottom} scale={scale}"
        );
        if scale.is_finite() && scale > 0.0 {
            assert_eq!(top, top_px as f32 / scale);
            assert_eq!(bottom, bottom_px as f32 / scale);
        } else {
            assert_eq!(top, top_px as f32);
            assert_eq!(bottom, bottom_px as f32);
        }
    }
}

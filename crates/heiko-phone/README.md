# heiko-phone

heiko's interface on an Android phone, through Rune (`dev.rune.RuneActivity` /
`HeikoActivity`). The phone runs no agent. It pairs with the heiko running on a
computer, then shows and steers that computer's runs, sharing `heiko-ui-rune`
and `heiko-ui-state` with the desktop. To pair, it reads the computer's QR code
in heiko's own CameraX viewfinder, or the person types the address and code.

## What it provides

The crate builds the native library that Android loads. The QR decoder and
Rune phone state also build on the desktop for host-side tests.

| Item               | What it is                                                                                |
| ------------------ | ----------------------------------------------------------------------------------------- |
| Android startup    | Opens the phone's Rune shell and starts the pairing or reconnect flow                       |
| `qr::Frame`        | A camera frame's luminance: a byte per pixel, `stride` bytes per row                      |
| `qr::pairing_code` | Reads a heiko pairing code from a frame, or `None`                                        |
| `android/`         | The Gradle project: the manifest, `HeikoViewfinder` (CameraX) and `HeikoScanner`, in Java |

The viewfinder is a Java activity on CameraX, without Google Play services.
It shows the camera's preview and hands each frame's luminance to
`qr::pairing_code` over JNI until one holds a pairing code. It asks for the
camera the first time.

## How it fits

`heiko-remote` supplies the pairing code and transport. `heiko-ui-state::remote`
owns the phone-side connection and workspace state. `heiko-ui-rune` renders
the interface and runs approved client Luau locally through
`heiko-ui-client-luau`. Host plugins, agents, tools and service execution stay
on the paired computer. The phone sends scoped requests to that computer for
authorization and execution.

Android starts the native interface by default. For a debug launch with the
bundled Luau root, set the activity's `heiko_luau_root` boolean extra:

```sh
adb shell am start -n dev.cfcosta.heiko/.HeikoActivity --ez heiko_luau_root true
```

The bundled package can render before pairing. Android loads it from
`assets/client/default.bundle` and verifies it against
`assets/client/default.sha256`. The native pairing and recovery controls
remain available if the bundle fails to load.

A paired computer can publish a phone-compatible client release. The phone
downloads and checks the archive, then applies the approved follow or pin
choice for that pairing. A complete, approved release can reopen from the
private cache offline. The phone can show cached views and retain eligible
queued edits for reconnect. Fresh reads, host actions and agent notifications
depend on the connection.

## Building

The APK builds through Nix, on x86_64-linux only, from the repository's
root:

```sh
nix build .#heiko-phone-apk      # result/heiko-phone-debug.apk
nix run .#heiko-phone-install    # adb install -r on the phone adb sees
```

Nix cross-compiles the crate with the NDK's clang (API 31, arm64), then runs
the Gradle project in `android/` offline, from the dependencies recorded in
`android/deps.json`. After changing what Gradle fetches, record them again:

```sh
bash scripts/update-android-deps.sh
```

To assemble the debug APK with Gradle in the Android development shell, run:

```sh
nix develop .#android -c bash scripts/build-android-debug.sh
```

This command supplies the same immutable client archive, digest, licenses and
ARM64 libraries as the Nix package, then verifies the signed APK. A layout
edit rebuilds the client archive while reusing the native libraries.

That APK is
`crates/heiko-phone/android/app/build/outputs/apk/debug/app-debug.apk`.

Every debug build is signed with `android/debug.keystore`, a public key
committed so builds install over each other. Never sign a release with it.

## Testing

Run the phone presentation tests on the desktop:

```sh
nix develop -c cargo nextest run --locked --cargo-profile release-tests -p heiko-phone \
    -E 'test(client_phone_vm_boots_and_recovers_offline) | test(client_release_activate_registers_a_project_page) | test(client_android_bundle_asset_reader)'
```

These tests start the Luau root in a process with an empty plugin registry,
restore an approved project page offline, and reject a missing digest or
unreadable bundle. The same crate also tests decoding QR codes. Inspect a
built APK with `bash scripts/check-android-client-bundle.sh`. Android keyboard,
activity lifecycle and startup timing require a device run. [Device test tracker](https://github.com/cfcosta/heiko/issues/252).

To inspect the dependency path in the Android production target:

```sh
nix develop -c cargo tree --locked -p heiko-phone --target aarch64-linux-android \
    --edges normal --invert heiko-ui-client-luau
```

## Further reading

- [Client SDK and extension points](../../docs/reference/client-extension-points.md)
- [Luau UI and sync](../../docs/research/luau-ui-sync.md)
- [Phone pairing and connection design](../../docs/decisions/0013-phones-connect-to-a-running-heiko.md)

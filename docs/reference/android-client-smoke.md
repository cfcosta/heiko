# Offline Luau client smoke test on Android

Device verification is pending. The desktop phone harness exercises the local startup and recovery state machine. This gate requires an ARM64 Android device or a supported ARM64 emulator running the Android APK.

The first verified packaging build produced an 86,294,319-byte debug APK with a 60,053,592-byte stripped ARM64 JNI library and a 601-byte client archive. The archive SHA-256 was `eafa28874129fb3a828f9a7c6c3f1348ab0d7766055dc6058ecdb0f999b9780f`. Record these values again for the APKs used in the device run.

## Prepare the device and APKs

Use an isolated test device or emulator with a fresh Heiko installation. Leave the app unpaired throughout the test and use synthetic text in the pairing fields. Enable airplane mode and turn off Wi-Fi. Confirm both settings before collecting traces.

Build the healthy debug APK with `nix build .#heiko-phone-apk --no-link --print-out-paths`. Record the repository revision. Use the healthy APK for the default bundled Luau startup measurements. For the failure case, make a separate source copy of that revision, replace `client/default/src/layout.luau` with `error("Android client smoke fixture")`, and build another APK from that copy. The broken APK has a valid archive digest and fails while evaluating the helper.

Record the SHA-256 digest of each APK and read its bundled archive digest with `unzip -p "$apk" assets/client/default.sha256`. Record `ro.product.model`, `ro.product.cpu.abi`, `ro.build.version.sdk` and `ro.build.fingerprint` from `adb shell getprop`. Keep the two APKs, their digests and the Android system image fixed while measuring.

## Collect startup measurements

Run [`scripts/android-client-smoke.sh`](../../scripts/android-client-smoke.sh) inside `nix develop .#android` (with `--serial <serial> --healthy-apk <apk> --broken-apk <broken-apk>`) to automate the checks below and fail closed if the target, airplane mode, startup log marker, or timing sample is missing.

Target the isolated serial explicitly. Install the healthy APK. Collect at least five cold-start samples of the default bundled Luau root. Keep the display size, refresh rate, airplane mode and thermal conditions comparable.

```sh
package=dev.cfcosta.heiko
activity="$package/.HeikoActivity"
adb -s "$serial" shell am force-stop "$package"
adb -s "$serial" shell dumpsys gfxinfo "$package" reset
adb -s "$serial" shell am start -W -n "$activity"
adb -s "$serial" shell dumpsys meminfo "$package"
adb -s "$serial" shell dumpsys gfxinfo "$package" framestats
```

For each run, save the start result, a memory sample after the first interactive frame, and frame samples from the same pairing and return sequence. If the Rune surface has no usable Java frame timestamps, collect the layer name from `adb shell dumpsys SurfaceFlinger --list` and collect the timestamps with `adb shell dumpsys SurfaceFlinger --latency "$layer"`. Save the PID-scoped app log and an `adb exec-out screencap -p` capture. Require the `phone client startup mode=luau sha256=…` log marker for healthy startups (and `phone client startup mode=recovery sha256=…` for the broken-bundle recovery check). Record startup `TotalTime`, total PSS and the frame sample count and p50 and p95 intervals. An empty sample leaves the gate open.

## Exercise the offline flow

1. Start the app normally (the bundled Luau root boots by default). Capture the home frame with **Pair computer** and **Use native interface**. This shows the bundled root is active, alongside the trusted phone controls. Also capture the app log for the bundled archive.
2. Open **Pair computer**, then **Enter address**. Focus the address field, type `smoke.invalid:7443`, and confirm the keyboard and text appear. Press the Android Back key to close the keyboard. Use the trusted back control to return through pairing to the home frame.
3. Press Home to background the app. Resume it and confirm the home frame and pairing still work. Force-stop the app and relaunch it in airplane mode. Capture the home frame again.
4. Install the broken APK on the isolated test device. Launch offline and capture the visible recovery message and the native pairing screen. Save the `phone client startup mode=recovery sha256=…` entry and match it to the broken archive digest.
5. Reinstall the healthy APK and launch offline. Confirm the bundled Luau home frame returns and the trusted pairing flow still works.

The evidence should identify the healthy and broken archives, the startup mode, the device image and the revision for each run. Attach the startup measurements, PID-scoped logs and screenshots showing the bundled root, keyboard, pairing and recovery. The gate stays open until real Android captures include the bundled-root and recovery markers and nonempty timing samples.

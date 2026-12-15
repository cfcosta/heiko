# User-authored service and UI device gate (#412)

This document records the shipped binary digests, automated sync and security regression results, installed author CLI verification, and Droidloom Android 17 device observations for issue `#412`.

## Shipped binaries (`7833d9cead43`)

| Artifact                  | Path / Identifier                                                                         | SHA-256                                                            |
| ------------------------- | ----------------------------------------------------------------------------------------- | ------------------------------------------------------------------ |
| Desktop `heiko`           | `/nix/store/bkf75pj823p3r4i6drh8jx3hw3955phw-heiko/bin/heiko` (`heiko 0.1.0`)             | `9acbaba998b0858ba2d3fcbf6d3cecbab3979d6583a0f0fa4e031dbff462e1dc` |
| Author CLI `heiko-plugin` | `/nix/store/bkf75pj823p3r4i6drh8jx3hw3955phw-heiko/bin/heiko-plugin`                      | `ae414aec969f94b271987f4a688a90670132eda6454935ee1f51f3dbf64defc2` |
| Android APK               | `/nix/store/jwwkrix32rg23wbrwqc4aqmby9mqy42l-heiko-phone-apk-0.1.0/heiko-phone-debug.apk` | `3dfe2a40ab8e0c07c554374efd00149187683f8998b4139a941af0f90e43c18a` |
| Bundled Luau root archive | `assets/client/default.sha256` inside APK                                                 | `613a5f5b6d004af79f8f6a936d8d06ef61a4a0a8f13cd991c1cf2c907b3e4765` |

## Automated sync and security regression

Command:

```sh
export HEIKO_PLUGINS_DIR="$PWD/plugins"
cargo test --profile release-tests -p heiko-ui --test tests client_device_author_gate
```

Result (`3 passed; 0 failed; 0.05s`):

- `client_device_author_gate::client_device_author_gate_offline_edit_sync_and_both_views` — PASS
  - Creates a fresh two-field user package (`title`, `notes`) with `offline = "queue"`, queues an offline edit on the phone viewport (`window.viewport.width < 720`), reconnects, flushes the outbox, and verifies one authoritative write and both desktop and phone rendered views.
- `client_device_author_gate::client_device_author_gate_transitive_helper_update_approval_and_offline_pin` — PASS
  - Replaces a transitive helper module, republishes, approves the update, verifies the new rendered marker, and confirms the pinned release survives an offline restart.
- `client_device_author_gate::client_device_author_gate_grant_change_deny_corrupt_chunk_and_revoke_recovery` — PASS
  - Changes the grant requirement, denies the update, corrupts a bundle chunk, revokes the previous version, rejects unapproved code, and recovers offline to the trusted bundle.

## Unchanged desktop author CLI verification

Command:

```sh
bash scripts/check-installed-author-cli.sh /nix/store/bkf75pj823p3r4i6drh8jx3hw3955phw-heiko
```

Result (`exit 0`):

- Verified `checklist` and `row-editor` starters in an isolated `env -i` environment across `default`, `explicit`, and `missing` analyzer modes (`new`, `types`, `test`, `check`, `preview --headless`, `install`, and strict typo rejection).

## Android 17 (Droidloom) device observations

Device properties (`10.177.0.2:5555`):

- `ro.product.model`: `Droidloom`
- `ro.product.cpu.abi`: `x86_64` (runs `arm64-v8a` JNI via Berberis)
- `ro.build.version.sdk`: `37`
- `ro.build.fingerprint`: `Droidloom/droidloom/droidloom:17/CP2A.260605.016/15885347:user/release-keys`

Cold-start samples on `7833d9cead43` (`am start -n dev.cfcosta.heiko/.HeikoActivity`, default bundled Luau root, no intent flags):

| Sample | Cold start | Total PSS  | Startup log marker                                                                                       |
| ------ | ---------- | ---------- | -------------------------------------------------------------------------------------------------------- |
| 1      | `505 ms`   | `174.5 MB` | `phone client startup mode=luau sha256=613a5f5b6d004af79f8f6a936d8d06ef61a4a0a8f13cd991c1cf2c907b3e4765` |
| 2      | `501 ms`   | `173.0 MB` | `phone client startup mode=luau sha256=613a5f5b6d004af79f8f6a936d8d06ef61a4a0a8f13cd991c1cf2c907b3e4765` |
| 3      | `494 ms`   | `172.8 MB` | `phone client startup mode=luau sha256=613a5f5b6d004af79f8f6a936d8d06ef61a4a0a8f13cd991c1cf2c907b3e4765` |

## Interactive paired device checklist

To run the live paired walk-through on the unchanged binaries above:

1. Start the shipped desktop `heiko` binary with a disposable data directory (`XDG_DATA_HOME`), scaffold a fresh two-field package via `heiko-plugin new <id> --ui --row-editor`, and `heiko-plugin install .` into the disposable host.
2. Pair the installed Droidloom APK (`dev.cfcosta.heiko`) to the disposable desktop host.
3. Approve the package on the phone, create a record fixture, disable host connectivity, edit the record offline on the phone, reconnect, and verify the single authoritative write on both desktop and phone views.
4. Edit a transitive helper module, reinstall/publish, approve on the phone, verify the updated marker, force-stop and relaunch offline to confirm the pin survives.
5. Add a new grant requirement, deny the update on the phone, corrupt a staged chunk and revoke the prior release, and verify unapproved code is rejected and the phone recovers to the trusted bundled root.

#!/usr/bin/env bash
set -euo pipefail

cd "$(dirname "${BASH_SOURCE[0]}")/.."
project=crates/heiko-phone/android
flake=.
if ! git rev-parse --is-inside-work-tree >/dev/null 2>&1; then
  flake="path:$PWD"
fi
inputs=$(mktemp -d)
trap 'rm -rf "$inputs"' EXIT
assets=$(nix build "$flake#heiko-phone-assets" --out-link "$inputs/assets" --print-out-paths)
native=$(nix build "$flake#heiko-phone-lib" --out-link "$inputs/native" --print-out-paths)

gradle -p "$project" \
  "-PheikoPhoneAssets=$assets" \
  "-PheikoPhoneJniLibs=$native/lib" \
  assembleDebug

apk="$project/app/build/outputs/apk/debug/app-debug.apk"
python3 scripts/check-android-apk-assets.py \
  "$apk" "$project/phone-assets.json" "$assets" "$native/lib"
"${ANDROID_HOME:?use nix develop .#android}/build-tools/36.0.0/apksigner" verify --verbose "$apk"
printf '%s\n' "$apk"

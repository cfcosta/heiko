#!/usr/bin/env bash
set -euo pipefail

cd "$(git rev-parse --show-toplevel)"
work=$(mktemp -d)
trap 'rm -rf "$work"' EXIT
mkdir "$work/source"
git ls-files --deduplicate -z | while IFS= read -r -d '' path; do
  if [[ -e "$path" || -L "$path" ]]; then
    printf '%s\0' "$path"
  fi
done | tar --null -T - -cf - | tar -xf - -C "$work/source"

flake="path:$work/source"
nix develop "$flake" -c bash -s "$work/source" <<'SH'
set -euo pipefail
cd "$1"
rune_features() {
  cargo tree --locked --edges normal --format '{p} {f}' --prefix none "$@" |
    awk '/^rune / { print $NF == "(*)" ? $(NF - 1) : $NF }' |
    sort -u
}
phone=$(rune_features -p heiko-phone --target aarch64-linux-android)
desktop=$(rune_features -p heiko)
test -n "$phone"
test -n "$desktop"
case ",$phone," in
  *,tooling,*) echo "Android Rune unexpectedly enables desktop tooling" >&2; exit 1 ;;
esac
case ",$desktop," in
  *,tooling,*) ;;
  *) echo "Desktop Rune is missing release CLI tooling" >&2; exit 1 ;;
esac
SH

lib_before=$(nix eval --raw "$flake#heiko-phone-lib.drvPath")
apk_before=$(nix eval --raw "$flake#heiko-phone-apk.drvPath")
while read -r expected apk_change path; do
  input="$work/source/$path"
  test -s "$input"
  cp "$input" "$work/before-edit"
  printf '\n' >> "$input"
  if cmp -s "$work/before-edit" "$input"; then
    printf 'Failed to change %s\n' "$path" >&2
    exit 1
  fi
  lib_after=$(nix eval --raw "$flake#heiko-phone-lib.drvPath")
  apk_after=$(nix eval --raw "$flake#heiko-phone-apk.drvPath")
  case "$expected" in
    same) test "$lib_before" = "$lib_after" ;;
    different) test "$lib_before" != "$lib_after" ;;
  esac || {
    printf '%s wanted native derivation %s, got %s -> %s\n' "$path" "$expected" "$lib_before" "$lib_after" >&2
    exit 1
  }
  case "$apk_change" in
    same) test "$apk_before" = "$apk_after" ;;
    different) test "$apk_before" != "$apk_after" ;;
  esac || {
    printf '%s wanted APK derivation %s, got %s -> %s\n' "$path" "$apk_change" "$apk_before" "$apk_after" >&2
    exit 1
  }
  printf '%s: native %s, APK %s\n' "$path" "$expected" "$apk_change"
  mv "$work/before-edit" "$input"
done <<'MATRIX'
same same crates/heiko-plugin/examples/client-sdk/row-editor-test.luau
same same crates/heiko-plugin/examples/client-sdk/row-editor-preview.json
same same crates/heiko-plugin/examples/client-sdk/provider.toml
same same crates/heiko-plugin/examples/client-sdk/commands.txt
same same crates/heiko-plugin/tests/cli.rs
same same crates/heiko-plugin/tests/main.rs
same same crates/heiko-phone/README.md
different different client/default/src/layout.luau
same same plugins/heiko-issues/src/plugin.luau
same different crates/heiko-phone/android/app/build.gradle.kts
different different crates/heiko-phone/src/qr.rs
different different crates/heiko-ui-client-luau/src/sdk.luau
MATRIX
test "$(nix eval --raw "$flake#heiko-phone-lib.drvPath")" = "$lib_before"
test "$(nix eval --raw "$flake#heiko-phone-apk.drvPath")" = "$apk_before"

apk="$(nix build "$flake#heiko-phone-apk" --out-link "$work/apk" --print-out-paths)/heiko-phone-debug.apk"
assets=$(nix build "$flake#heiko-phone-assets" --out-link "$work/assets" --print-out-paths)
native=$(nix build "$flake#heiko-phone-lib" --out-link "$work/native" --print-out-paths)
for library in libheiko_phone.so libc++_shared.so; do
  LC_ALL=C readelf -h "$native/lib/arm64-v8a/$library" |
    awk '/Machine:[[:space:]]*AArch64/ { found = 1 } END { exit !found }'
done
LC_ALL=C readelf --wide --dyn-syms "$native/lib/arm64-v8a/libheiko_phone.so" |
  awk '$4 == "FUNC" && $5 == "GLOBAL" && $7 != "UND" && $8 == "JNI_OnLoad" { found = 1 } END { exit !found }'
python3 "$work/source/scripts/check-android-apk-assets.py" "$apk" \
  "$work/source/crates/heiko-phone/android/phone-assets.json" "$assets" "$native/lib"
python3 "$work/source/scripts/test-android-apk-assets.py"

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
    separate) : ;; # Desktop can separately invalidate the APK's asset producer.
  esac || {
    printf '%s wanted APK derivation %s, got %s -> %s\n' "$path" "$apk_change" "$apk_before" "$apk_after" >&2
    exit 1
  }
  printf '%s: native %s, APK %s\n' "$path" "$expected" "$apk_change"
  mv "$work/before-edit" "$input"
done <<'MATRIX'
same separate crates/heiko-plugin/examples/client-sdk/row-editor-test.luau
same separate crates/heiko-plugin/examples/client-sdk/row-editor-preview.json
same separate crates/heiko-plugin/examples/client-sdk/provider.toml
same separate crates/heiko-plugin/examples/client-sdk/commands.txt
same separate crates/heiko-plugin/src/sdk_examples.rs
same separate crates/heiko-plugin/tests/cli.rs
same separate crates/heiko-plugin/tests/main.rs
same separate crates/heiko-phone/README.md
same different client/default/src/layout.luau
same same plugins/heiko-todo/src/plugin.luau
same different crates/heiko-phone/android/app/build.gradle.kts
different different crates/heiko-phone/src/qr.rs
different different crates/heiko-ui-client-luau/src/sdk.luau
MATRIX
test "$(nix eval --raw "$flake#heiko-phone-lib.drvPath")" = "$lib_before"
test "$(nix eval --raw "$flake#heiko-phone-apk.drvPath")" = "$apk_before"

apk="$(nix build "$flake#heiko-phone-apk" --out-link "$work/apk" --print-out-paths)/heiko-phone-debug.apk"
desktop=$(nix build "$flake#heiko-client-bundle" --out-link "$work/desktop" --print-out-paths)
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
python3 - "$apk" "$desktop" "$work/source/client/default" <<'PY'
import hashlib
import json
import sys
import zipfile
from pathlib import Path

apk, desktop, source = map(Path, sys.argv[1:])
with zipfile.ZipFile(apk) as package:
    assert package.testzip() is None
    for name in ("default.bundle", "default.sha256"):
        assert package.read(f"assets/client/{name}") == (desktop / name).read_bytes()
    payload = package.read("assets/client/default.bundle")
    digest = package.read("assets/client/default.sha256").decode().strip()
    assert hashlib.sha256(payload).hexdigest() == digest

header = b"heiko-client-bundle\x00v1"
assert payload.startswith(header)
rest = memoryview(payload)[len(header):]

def field():
    global rest
    size = int.from_bytes(rest[:8], "big")
    assert len(rest) >= 8 + size
    value = rest[8:8+size].tobytes()
    rest = rest[8+size:]
    return value

manifest = json.loads(field())
assert manifest["entry"] == "src/client.luau"
assert json.loads(field()) == {}
files = {}
for _ in range(int.from_bytes(field(), "big")):
    name, checksum, content = field().decode(), field(), field()
    assert hashlib.sha256(content).digest() == checksum
    assert name not in files and ".." not in name.split("/")
    files[name] = content
assert not rest
asset_list = source / "client-assets.txt"
listed_assets = {path.strip() for path in asset_list.read_text().splitlines() if path.strip()} if asset_list.is_file() else set()
modules = {
    path.relative_to(source).as_posix()
    for path in (source / "src").glob("*.luau")
    if path.is_file()
}
assert "src/client.luau" in modules
assert set(files) == modules | listed_assets, (sorted(files), sorted(modules | listed_assets))
for name, content in files.items():
    assert (source / name).read_bytes() == content
for canary in (b"HOST-ONLY-SENTINEL", b"TEST-HELPER-SENTINEL", b"PRIVATE-METADATA", b"CREDENTIAL-SENTINEL", str(Path.cwd()).encode()):
    assert canary not in payload
print(f"APK {apk.stat().st_size} bytes")
print(f"client archive {len(payload)} bytes, SHA-256 {digest}")
PY

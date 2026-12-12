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
helper="$work/source/client/default/src/layout.luau"
cp "$helper" "$work/layout.luau"
printf '\n-- archive-only cache probe\n' >> "$helper"
test "$(nix eval --raw "$flake#heiko-phone-lib.drvPath")" = "$lib_before"
test "$(nix eval --raw "$flake#heiko-phone-apk.drvPath")" != "$apk_before"
printf 'Client helper edit reused %s and invalidated the APK\n' "$lib_before"

mv "$work/layout.luau" "$helper"
apk="$(nix build "$flake#heiko-phone-apk" --no-link --print-out-paths)/heiko-phone-debug.apk"
desktop=$(nix build "$flake#heiko-client-bundle" --no-link --print-out-paths)
python3 - "$apk" "$desktop" "$work/source/client/default" <<'PY'
import hashlib
import json
import struct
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
    for name in ("libheiko_phone.so", "libc++_shared.so"):
        library = package.read(f"lib/arm64-v8a/{name}")
        assert library[:4] == b"\x7fELF" and library[4:6] == b"\x02\x01"
        assert struct.unpack_from("<H", library, 18)[0] == 183
        print(f"{name} {len(library)} bytes")
    for name in ("LICENSE", "THIRD_PARTY_NOTICES.md", "OFL-InstrumentSans.txt", "OFL-JetBrainsMono.txt"):
        assert package.getinfo(f"assets/licenses/{name}").file_size > 0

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
assert set(files) == {"src/client.luau", "src/layout.luau"} | listed_assets
for name, content in files.items():
    assert (source / name).read_bytes() == content
for canary in (b"HOST-ONLY-SENTINEL", b"TEST-HELPER-SENTINEL", b"PRIVATE-METADATA", b"CREDENTIAL-SENTINEL", str(Path.cwd()).encode()):
    assert canary not in payload
print(f"APK {apk.stat().st_size} bytes")
print(f"client archive {len(payload)} bytes, SHA-256 {digest}")
PY

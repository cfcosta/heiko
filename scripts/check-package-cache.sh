#!/usr/bin/env bash
set -euo pipefail

cd "$(git rev-parse --show-toplevel)"
work=$(mktemp -d)
trap 'rm -rf "$work"' EXIT
mkdir -p "$work/source" "$work/empty-nixpkgs"
git ls-files --deduplicate -z | while IFS= read -r -d '' path; do
  if [[ -e "$path" || -L "$path" ]]; then
    printf '%s\0' "$path"
  fi
done | tar --null -T - -cf - | tar -xf - -C "$work/source"
printf '{ outputs = { self }: { }; }\n' > "$work/empty-nixpkgs/flake.nix"

flake="path:$work/source"
system=$(nix eval --impure --raw --expr builtins.currentSystem)
bundle="$flake#legacyPackages.$system.heiko-plugins"

snapshot() {
  local bin plugins client
  bin=$(nix eval --no-write-lock-file --raw "$flake#heiko-bin.drvPath")
  plugins=$(nix eval --no-write-lock-file --raw "$bundle")
  client=$(nix eval --no-write-lock-file --raw "$flake#heiko-client-bundle.drvPath")
  nix eval --no-write-lock-file --json "$flake#heiko" --apply \
    'p: { joined = p.drvPath; rustUnits = builtins.mapAttrs (_: unit: unit.drvPath) p.crates; }' \
    | jq -S --arg bin "$bin" --arg plugins "$plugins" --arg client "$client" \
      '. + { bin: $bin, plugins: $plugins, client: $client }'
}

snapshot > "$work/before.json"
plugin_path=$(jq -r .plugins "$work/before.json")
# An input with no nixpkgs outputs at all is enough to evaluate the bundle.
test "$(nix eval --no-write-lock-file --raw "$bundle" \
  --override-input nixpkgs "path:$work/empty-nixpkgs")" = "$plugin_path"
test -f "$plugin_path/built-in.toml"
test ! -d "$plugin_path/heiko-todo/tests"

stage=before
build() {
  nix build --out-link "$work/$stage-$1" --print-out-paths "$flake#$1"
}

sdk=crates/heiko-plugin/examples/client-sdk
sample="$work/source/$sdk/commands.txt"
root="$work/source/client/default"
fixture=crates/heiko-demo/tests/fixtures/client-checklist/provider/src/plugin.luau

# Realize the four baseline packages before changing any sources.
bin=$(build heiko-bin)
client=$(build heiko-client-bundle)
joined=$(build heiko)
bash "$work/source/scripts/check-installed-author-cli.sh" "$joined"
if [[ "$system" == x86_64-linux ]]; then
  apk="$(build heiko-phone-apk)/heiko-phone-debug.apk"
  python3 - "$apk" "$client" <<'PYAPK'
import sys
from hashlib import sha256
from pathlib import Path
from zipfile import ZipFile

with ZipFile(sys.argv[1]) as package:
    for name in ("default.bundle", "default.sha256"):
        entry = f"assets/client/{name}"
        assert package.namelist().count(entry) == 1, entry
        assert package.read(entry) == (Path(sys.argv[2]) / name).read_bytes(), entry
    digest = sha256(package.read("assets/client/default.bundle")).hexdigest()
    assert package.read("assets/client/default.sha256").decode().strip() == digest
    print(f"APK and desktop client archive SHA-256 {digest}")
PYAPK
fi

mkdir "$work/empty"
show_commands() (
  cd "$work/empty"
  "$1/bin/heiko-plugin" examples commands
)

check_examples() (
  cd "$work/empty"
  "$bin/bin/heiko-plugin" examples > "$work/published-sdk.txt"
  while read -r cli subcommand id; do
    test "$cli $subcommand" = "heiko-plugin examples"
    case "$id" in
      provider-manifest) path=provider.toml ;;
      preview-fixture) path=preview.json ;;
      row-editor-preview) path=row-editor-preview.json ;;
      commands) path=commands.txt ;;
      *) path="$id.luau" ;;
    esac
    "$bin/bin/heiko-plugin" examples "$id" > "$work/sdk-example"
    cmp "$work/source/$sdk/$path" "$work/sdk-example"
    printf '%s\n' "$path"
  done < "$work/published-sdk.txt" | sort > "$work/checked-sdk.txt"
  find "$work/source/$sdk" -maxdepth 1 -type f -printf '%f\n' | sort > "$work/source-sdk.txt"
  diff -u "$work/source-sdk.txt" "$work/checked-sdk.txt"
  printf 'Compared %s SDK samples from the packaged CLI.\n' "$(wc -l < "$work/checked-sdk.txt")"
)
check_examples
cli_drv=$(jq -er '.rustUnits[] | select(test("-crate-heiko-plugin-bin-heiko-plugin-[0-9].*[.]drv$"))' "$work/before.json")
staged=$(nix derivation show "$cli_drv" |
  jq -er '(.derivations // .)[].env.buildPhase | capture("cp -Rf (?<source>/nix/store/[^/ ]+)/[.]").source')
diff -ru "$work/source/$sdk" "$staged/$sdk"
rust_source=$(nix derivation show "$(jq -er .bin "$work/before.json")" |
  jq -er '(.derivations // .)[].env.src')
nix develop "$flake" -c bash "$work/source/scripts/check-cargo-development-files.sh" "$rust_source"
show_commands "$bin" > "$work/commands-before"
cmp "$sample" "$work/commands-before"

# Each probe starts with the baseline. The Rust unit identities must be the
# same throughout, even when a compile input changes a unit's derivation.
while read -r probe path prefix changed; do
  input="$work/source/$path"
  cp "$input" "$work/input-before"
  if [[ "$probe" == layout ]]; then
    python3 - "$input" <<'PYLAYOUT'
from pathlib import Path
from sys import argv

path = Path(argv[1])
source = path.read_text()
body = 'children = { body }'
assert source.count(body) == 1
path.write_text(source.replace(body, 'children = { heiko.ui.text("Package cache layout probe"), body }'))
PYLAYOUT
  else
    printf '\n%s package cache probe\n' "$prefix" >> "$input"
  fi
  snapshot > "$work/$probe.json"
  if ! jq -e -s --arg changes "$changed" '
    .[0] as $before | .[1] as $after |
    ($before.rustUnits | length > 0) and
    (($before.rustUnits | keys) == ($after.rustUnits | keys)) and
    ([($before | keys[]) as $key | select($before[$key] != $after[$key]) | $key]
      == ($changes | split(",") | map(select(length > 0))))
  ' "$work/before.json" "$work/$probe.json" > /dev/null; then
    printf 'Unexpected dependency changes for %s\n' "$probe" >&2
    diff -u "$work/before.json" "$work/$probe.json" >&2 || true
    exit 1
  fi
  stage="$probe"
  probe_bin=$(build heiko-bin)
  probe_client=$(build heiko-client-bundle)
  show_commands "$probe_bin" > "$work/commands-$probe"
  cmp "$sample" "$work/commands-$probe"
  if [[ "$probe" == sdk ]]; then
    if cmp -s "$work/commands-before" "$work/commands-$probe"; then
      echo 'Embedded SDK edit left the printed sample unchanged' >&2
      exit 1
    fi
    # Prove the byte oracle rejects the old CLI against the changed source.
    if cmp -s "$sample" "$work/commands-before"; then
      echo 'Stale CLI control unexpectedly matched the changed SDK sample' >&2
      exit 1
    fi
  else
    cmp "$work/commands-before" "$work/commands-$probe"
  fi
  if [[ "$probe" == layout ]]; then
    if cmp -s "$client/default.sha256" "$probe_client/default.sha256"; then
      echo 'Layout edit left the packaged digest unchanged' >&2
      exit 1
    fi
  else
    cmp "$client/default.sha256" "$probe_client/default.sha256"
  fi
  printf '%s SDK and client identities\n' "$probe"
  sha256sum "$work/commands-$probe" "$probe_client/default.bundle"
  mv "$work/input-before" "$input"
done <<MATRIX
phone-guide crates/heiko-phone/README.md # ,
phone-qr crates/heiko-phone/src/qr.rs // ,
sdk $sdk/commands.txt # bin,client,joined,rustUnits
plugin plugins/heiko-todo/src/plugin.luau -- joined,plugins
layout client/default/src/layout.luau -- client,joined
fixture $fixture -- ,
cli-test-body crates/heiko-plugin/tests/cli.rs // ,
MATRIX

if [[ -e "$root/README.md" ]]; then
  cp "$root/README.md" "$work/readme-before"
fi
printf '\nClient documentation probe\n' >> "$root/README.md"
mkdir -p "$root/tests"
probe_file=$(mktemp "$root/tests/cache-probe.XXXXXX.luau")
printf 'error("test code cannot ship")\n' > "$probe_file"
snapshot > "$work/client-docs.json"
diff -u "$work/before.json" "$work/client-docs.json"
if [[ -e "$work/readme-before" ]]; then
  mv "$work/readme-before" "$root/README.md"
else
  rm "$root/README.md"
fi
rm "$probe_file"

main="$work/source/crates/heiko/src/main.rs"
cp "$main" "$work/main.rs"
printf '\n// cache regression probe\n' >> "$main"
test "$(nix eval --no-write-lock-file --raw "$bundle")" = "$plugin_path"
mv "$work/main.rs" "$main"

unset HEIKO_PLUGINS_DIR HEIKO_CLIENT_BUNDLE
(
  cd "$work/empty"
  nix develop "$flake" -c bash -s "$joined/bin/heiko-plugin" <<'STARTERS'
set -euo pipefail
unset HEIKO_PLUGINS_DIR HEIKO_CLIENT_BUNDLE
cli=$1
"$cli" new checklist --ui
"$cli" new row-editor --ui --row-editor
for starter in checklist row-editor; do
  "$cli" check "$starter"
  "$cli" types "$starter"
  "$cli" test "$starter" --jobs 1
done
STARTERS
  "$joined/bin/heiko-plugin" check-root
  "$joined/bin/heiko" --demo --luau-root --snap "$work/root.png" > "$work/start.log" 2>&1
  test -s "$work/root.png"
  if rg 'native recovery after a Luau root failure' "$work/start.log"; then
    exit 1
  fi
  HEIKO_CLIENT_BUNDLE="$work/layout-heiko-client-bundle/default.bundle" \
    "$joined/bin/heiko" --demo --luau-root --snap "$work/layout.png" > "$work/layout.log" 2>&1
  test -s "$work/layout.png"
  if rg 'native recovery after a Luau root failure' "$work/layout.log" ||
    cmp -s "$work/root.png" "$work/layout.png"; then
    echo 'Layout edit did not produce a changed window' >&2
    exit 1
  fi

  cat "$joined/share/heiko/client/default.bundle" > "$work/corrupt.bundle"
  cp "$joined/share/heiko/client/default.sha256" "$work/corrupt.sha256"
  printf 'corrupt' >> "$work/corrupt.bundle"
  if HEIKO_CLIENT_BUNDLE="$work/missing.bundle" "$joined/bin/heiko-plugin" check-root; then
    exit 1
  fi
  HEIKO_CLIENT_BUNDLE="$work/corrupt.bundle" "$joined/bin/heiko" --demo --luau-root --snap "$work/recovery.png" > "$work/recovery.log" 2>&1
  test -s "$work/recovery.png"
  rg 'native recovery after a Luau root failure.*digest does not match' "$work/recovery.log"
)

printf 'Luau edit reused the Rust package and all %s Rust units.\n' \
  "$(jq '.rustUnits | length' "$work/before.json")"
printf '%s\n' 'The plugin bundle is independent of Rust source and nixpkgs.'
printf '%s\n' 'The packaged window root rendered through both launchers and recovered after corruption.'

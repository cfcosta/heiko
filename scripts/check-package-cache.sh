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

printf '\n-- cache regression probe\n' >> "$work/source/plugins/heiko-todo/src/plugin.luau"
snapshot > "$work/after.json"
if ! jq -e -s '
  .[0] as $before | .[1] as $after |
    ($before.rustUnits | length > 0) and
    ($before.rustUnits == $after.rustUnits) and
    ($before.bin == $after.bin) and
    ($before.plugins != $after.plugins) and
    ($before.client == $after.client) and
    ($before.joined != $after.joined)
' "$work/before.json" "$work/after.json" > /dev/null; then
  printf '%s\n' 'Unexpected package changes after a Luau edit:' >&2
  diff -u "$work/before.json" "$work/after.json" >&2 || true
  exit 1
fi

root="$work/source/client/default"
cp "$root/src/layout.luau" "$work/layout.luau"
printf '\n-- client helper cache regression probe\n' >> "$root/src/layout.luau"
snapshot > "$work/client.json"
if ! jq -e -s '
  .[0] as $before | .[1] as $after |
    ($before.rustUnits | length > 0) and
    ($before.rustUnits == $after.rustUnits) and
    ($before.bin == $after.bin) and
    ($before.plugins == $after.plugins) and
    ($before.client != $after.client) and
    ($before.joined != $after.joined)
' "$work/after.json" "$work/client.json" > /dev/null; then
  printf '%s\n' 'Unexpected package changes after a client helper edit:' >&2
  diff -u "$work/after.json" "$work/client.json" >&2 || true
  exit 1
fi
printf '\nClient documentation probe\n' >> "$root/README.md"
mkdir -p "$root/tests"
printf 'error("test code cannot ship")\n' > "$root/tests/only.luau"
snapshot > "$work/client-docs.json"
diff -u "$work/client.json" "$work/client-docs.json"
cp "$work/layout.luau" "$root/src/layout.luau"

cp "$work/source/crates/heiko/src/main.rs" "$work/main.rs"
printf '\n// cache regression probe\n' >> "$work/source/crates/heiko/src/main.rs"
test "$(nix eval --no-write-lock-file --raw "$bundle")" = "$(jq -r .plugins "$work/after.json")"
cp "$work/main.rs" "$work/source/crates/heiko/src/main.rs"
# Restore the shipped plugin so the smoke test builds the baseline outputs.
cp plugins/heiko-todo/src/plugin.luau "$work/source/plugins/heiko-todo/src/plugin.luau"

joined=$(nix build --no-link --print-out-paths "$flake#heiko")
mkdir "$work/empty"
unset HEIKO_PLUGINS_DIR HEIKO_CLIENT_BUNDLE
(
  cd "$work/empty"
  "$joined/bin/heiko-plugin" check-root
  "$joined/bin/heiko" --demo --luau-root --snap "$work/root.png" > "$work/start.log" 2>&1
  test -s "$work/root.png"
  if rg 'native recovery after a Luau root failure' "$work/start.log"; then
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

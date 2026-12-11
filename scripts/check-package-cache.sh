#!/usr/bin/env bash
set -euo pipefail

cd "$(git rev-parse --show-toplevel)"
work=$(mktemp -d)
trap 'rm -rf "$work"' EXIT
mkdir -p "$work/source" "$work/empty-nixpkgs"
git ls-files -z | tar --null -T - -cf - | tar -xf - -C "$work/source"
printf '{ outputs = { self }: { }; }\n' > "$work/empty-nixpkgs/flake.nix"

flake="path:$work/source"
system=$(nix eval --impure --raw --expr builtins.currentSystem)
bundle="$flake#legacyPackages.$system.heiko-plugins"

snapshot() {
  local bin plugins
  bin=$(nix eval --no-write-lock-file --raw "$flake#heiko-bin.drvPath")
  plugins=$(nix eval --no-write-lock-file --raw "$bundle")
  nix eval --no-write-lock-file --json "$flake#heiko" --apply \
    'p: { joined = p.drvPath; rustUnits = builtins.mapAttrs (_: unit: unit.drvPath) p.crates; }' \
    | jq -S --arg bin "$bin" --arg plugins "$plugins" '. + { bin: $bin, plugins: $plugins }'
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
    ($before.joined != $after.joined)
' "$work/before.json" "$work/after.json" > /dev/null; then
  printf '%s\n' 'Unexpected package changes after a Luau edit:' >&2
  diff -u "$work/before.json" "$work/after.json" >&2 || true
  exit 1
fi

printf '\n// cache regression probe\n' >> "$work/source/crates/heiko/src/main.rs"
test "$(nix eval --no-write-lock-file --raw "$bundle")" = "$(jq -r .plugins "$work/after.json")"

printf 'Luau edit reused the Rust package and all %s Rust units.\n' \
  "$(jq '.rustUnits | length' "$work/before.json")"
printf '%s\n' 'The plugin bundle is independent of Rust source and nixpkgs.'

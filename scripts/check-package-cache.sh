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
  local bin plugins
  bin=$(nix eval --no-write-lock-file --raw "$flake#heiko-bin.drvPath")
  plugins=$(nix eval --no-write-lock-file --raw "$bundle")
  nix eval --no-write-lock-file --json "$flake#heiko" --apply \
    'p: { joined = p.drvPath; rustUnits = builtins.mapAttrs (_: unit: unit.drvPath) p.crates; }' \
    | jq -S --arg bin "$bin" --arg plugins "$plugins" \
      '. + { bin: $bin, plugins: $plugins }'
}

snapshot > "$work/before.json"
plugin_path=$(jq -r .plugins "$work/before.json")
# An input with no nixpkgs outputs at all is enough to evaluate the bundle.
test "$(nix eval --no-write-lock-file --raw "$bundle" \
  --override-input nixpkgs "path:$work/empty-nixpkgs")" = "$plugin_path"
test -f "$plugin_path/built-in.toml"
test ! -d "$plugin_path/heiko-issues/tests"

root="$work/source/client/default"
joined=$(nix build --out-link "$work/joined" --print-out-paths "$flake#heiko")
bash "$work/source/scripts/check-installed-author-cli.sh" "$joined"
rust_source=$(nix derivation show "$(jq -er .bin "$work/before.json")" |
  jq -er '(.derivations // .)[].env.src')
nix develop "$flake" -c bash "$work/source/scripts/check-cargo-development-files.sh" "$rust_source"
# Each probe starts with the baseline. The Rust unit identities must be the
# same throughout, even when a compile input changes a unit's derivation.
while read -r probe path prefix changed; do
  input="$work/source/$path"
  cp "$input" "$work/input-before"
  printf '\n%s package cache probe %s\n' "$prefix" "$probe" >> "$input"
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
  if [[ "$probe" == layout ]]; then
    changed_bin=$(nix build --out-link "$work/client-edit" --print-out-paths "$flake#heiko-bin")
    "$changed_bin/bin/heiko-plugin" check-root
    # Verify the bytes in the executable, in addition to the input paths.
    marker='-- package cache probe layout'
    if grep -aFq -- "$marker" "$work/joined/libexec/heiko"; then
      echo "Layout probe unexpectedly present in original binary" >&2
      exit 1
    fi
    grep -aFq -- "$marker" "$changed_bin/libexec/heiko"
  fi
  mv "$work/input-before" "$input"
done <<MATRIX
phone-guide crates/heiko-phone/README.md # ,
phone-qr crates/heiko-phone/src/qr.rs // ,
sdk crates/heiko-plugin/examples/client-sdk/commands.txt # ,
plugin plugins/heiko-issues/src/plugin.luau -- joined,plugins
layout client/default/src/layout.luau -- bin,joined,rustUnits
fixture crates/heiko-ui-client-luau/tests/fixtures/route-types.luau -- ,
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
printf '%s\n' 'Plugin changes reuse Rust builds. Embedded client changes reach the packaged executable.'

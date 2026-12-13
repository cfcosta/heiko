#!/usr/bin/env bash
set -euo pipefail

repo=$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)
work=$(mktemp -d)
trap 'rm -rf "$work"' EXIT
mkdir "$work/workspace"

metadata() {
  cargo metadata --locked --offline --no-deps --format-version 1 --manifest-path "$1/Cargo.toml" |
    jq -r '.workspace_root as $root | .packages[] | .name as $package |
      .targets[] | [$package, .name, (.kind | join(",")), (.src_path | ltrimstr($root + "/"))] |
      @tsv' | sort
}

python3 - "$work/workspace" <<'PY'
from pathlib import Path
from sys import argv

root = Path(argv[1])
(root / "Cargo.toml").write_text('[workspace]\nmembers = ["crates/*"]\nresolver = "3"\n')
targets = {
    "manual": (
        'autotests = false',
        '[[test]]\nname = "main"\npath = "tests/main.rs"',
        {"tests/main.rs": "mod body;", "tests/body.rs": "#[test] fn works() {}"},
        "",
    ),
    "nested": (
        'autotests = false',
        '[[test]]\nname = "nested"',
        {"tests/nested/main.rs": "", "tests/module.rs": ""},
        "",
    ),
    "automatic": (
        "",
        "",
        {"tests/plain.rs": "", "tests/nested/main.rs": "", "examples/show.rs": "fn main() {}"},
        "",
    ),
    "custom": (
        'autotests = false',
        '[[test]]\nname = "outside"\npath = "tests/fixtures/entry.rs"',
        {"tests/fixtures/entry.rs": "", "tests/body.rs": ""},
        "",
    ),
    "embeds": (
        "",
        "",
        {"examples/payload/hello.txt": "kept\n", "examples/payload/unrelated.txt": "excluded\n"},
        'pub const DATA: &str = include_str!("../examples/payload/hello.txt");',
    ),
}
for name, (settings, declarations, files, lib) in targets.items():
    crate = root / "crates" / name
    for path, text in files.items() | {"src/lib.rs": lib}.items():
        file = crate / path
        file.parent.mkdir(parents=True, exist_ok=True)
        file.write_text(text + "\n")
    (crate / "Cargo.toml").write_text(
        f'[package]\nname = "{name}"\nversion = "0.1.0"\nedition = "2024"\n'
        f'{settings}\n\n{declarations}\n'
    )
PY
cargo generate-lockfile --offline --manifest-path "$work/workspace/Cargo.toml"

system=$(nix eval --raw --impure --expr builtins.currentSystem)
staged=$(nix eval --raw --impure --expr "
  let
    pkgs = (builtins.getFlake \"path:$repo\").inputs.nixpkgs.legacyPackages.${system};
    inherit (pkgs) lib;
    root = /. + \"$work/workspace\";
    keep = root + \"/crates/embeds/examples/payload/hello.txt\";
    crates = map (name: root + (\"/crates/\" + name))
      [ \"manual\" \"nested\" \"automatic\" \"custom\" \"embeds\" ];
    development = map (import $repo/nix/cargo-development-files.nix { inherit lib; }) crates;
  in lib.fileset.toSource {
    inherit root;
    fileset = lib.fileset.difference root (lib.fileset.difference
      (lib.fileset.unions development) keep);
  }
")
metadata "$work/workspace" > "$work/full"
metadata "$staged" > "$work/filtered"
test "$(wc -l < "$work/full")" = 11
diff -u "$work/full" "$work/filtered"
test ! -e "$staged/crates/manual/tests/body.rs"
test ! -e "$staged/crates/nested/tests/module.rs"
test ! -e "$staged/crates/custom/tests/body.rs"
test ! -e "$staged/crates/embeds/examples/payload/unrelated.txt"
cmp "$work/workspace/crates/embeds/examples/payload/hello.txt" "$staged/crates/embeds/examples/payload/hello.txt"
CARGO_TARGET_DIR="$work/target" cargo check --locked --offline --workspace --lib --examples --manifest-path "$staged/Cargo.toml"

rm "$work/workspace/crates/automatic/tests/nested/main.rs"
metadata "$work/workspace" > "$work/missing"
if cmp -s "$work/full" "$work/missing"; then
  echo 'Missing Cargo target unexpectedly matched the complete inventory' >&2
  exit 1
fi

if [[ $# -gt 0 ]]; then
  metadata "$repo" > "$work/heiko-full"
  metadata "$1" > "$work/heiko-filtered"
  test -s "$work/heiko-full"
  diff -u "$work/heiko-full" "$work/heiko-filtered"
  printf 'Compared %s Heiko Cargo targets.\n' "$(wc -l < "$work/heiko-full")"
fi
printf 'Compared %s generated Cargo targets across five crates.\n' "$(wc -l < "$work/full")"

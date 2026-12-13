#!/usr/bin/env bash
set -euo pipefail

package=$(realpath "${1:?pass the installed heiko package}")
cli="$package/bin/heiko-plugin"
if [[ $# -gt 1 ]]; then
  analyzer=$2
else
  analyzer=$(nix-store --query --requisites "$package" | while read -r output; do
    if [[ -x "$output/bin/luau-analyze" ]]; then printf '%s\n' "$output/bin/luau-analyze"; fi
  done)
fi
test -x "$analyzer"
core=$(dirname "$(readlink -f "$(command -v ls)")")
work=$(mktemp -d)
cleanup() {
  if [[ $1 -eq 0 ]]; then
    rm -rf "$work"
  else
    printf 'Author CLI results in %s\n' "$work" >&2
  fi
}
trap 'cleanup "$?"' EXIT

fixture_passed() {
  "${clean[@]}" "$cli" test . --jobs 1 --json > "$profile/test.json"
  jq -e 'length == 1 and (.[0].tests | length == 1 and .[0].passed == true)' "$profile/test.json" > /dev/null
}

unavailable() {
  if "${clean[@]}" "$cli" "$@" > "$profile/unavailable.log" 2>&1; then
    echo "Unexpected success with the unavailable analyzer: $*" >&2
    exit 1
  fi
  rg 'client_analyzer_unavailable' "$profile/unavailable.log"
}

for template in checklist row-editor; do
  flags=(--ui)
  if [[ "$template" == row-editor ]]; then flags+=(--row-editor); fi
  for mode in default explicit missing; do
    profile="$work/$template-$mode"
    mkdir -p "$profile/data"
    cd "$profile"
    clean=(env -i "HOME=$profile" "PATH=$package/bin:$core"
      "XDG_DATA_HOME=$profile/data" "XDG_CONFIG_HOME=$profile/config"
      "XDG_CACHE_HOME=$profile/cache" "XDG_STATE_HOME=$profile/state")
    case "$mode" in
      explicit) clean+=("HEIKO_LUAU_ANALYZE=$analyzer");;
      missing) clean+=("HEIKO_LUAU_ANALYZE=$profile/no-such-analyzer");;
    esac
    "${clean[@]}" "$cli" examples commands > "$profile/commands"
    "${clean[@]}" "$cli" check-root > "$profile/root"
    "${clean[@]}" "$package/bin/heiko" --version
    if [[ "$mode" == missing ]]; then
      unavailable new example-checklist "${flags[@]}"
    else
      "${clean[@]}" "$cli" new example-checklist "${flags[@]}"
    fi

    find example-checklist -type f -print0 | sort -z | xargs -0 sha256sum > "$profile/before-retry"
    if "${clean[@]}" "$cli" new example-checklist "${flags[@]}" > "$profile/retry.log" 2>&1; then
      echo 'A retry unexpectedly overwrote the starter' >&2
      exit 1
    fi
    find example-checklist -type f -print0 | sort -z | xargs -0 sha256sum > "$profile/after-retry"
    cmp "$profile/before-retry" "$profile/after-retry"

    cd example-checklist
    "${clean[@]}" "$cli" types .
    fixture_passed
    if [[ "$mode" == missing ]]; then
      unavailable check . --json
      unavailable preview . --headless
      unavailable install . --json
      test -z "$(find "$profile/data" -type f -print -quit)"
    else
      "${clean[@]}" "$cli" check .
      "${clean[@]}" "$cli" preview . --headless > "$profile/preview.json"
      if [[ "$template" == row-editor ]]; then mail=Mail; invoice=Invoice;
      else mail='Finish Mail'; invoice='Finish Invoice'; fi
      jq -e --arg mail "$mail" --arg invoice "$invoice" '
        .fixture == { reads: 1, commands: 0, writes: 0 }
        and ([.elements[] | select(.text == $mail)] | length == 1)
        and ([.elements[] | select(.text == $invoice)] | length == 1)
      ' "$profile/preview.json" > /dev/null
      "${clean[@]}" "$cli" install . --json > "$profile/install.json"
      jq -e '.name == "example-checklist" and (.commit | length > 0)' "$profile/install.json" > /dev/null

      # A fixture executes the page's behavior. Strict checking must also catch
      # an error in a function the fixture never calls.
      python3 - <<'PY'
from pathlib import Path

path = Path("src/client.luau")
source = path.read_text()
first, rest = source.split("\n", 1)
assert first == "--!strict"
path.write_text(first + '\nlocal function _check() return require("heiko").services.tasks.lsit() end\n' + rest)
PY
      fixture_passed
      if "${clean[@]}" "$cli" check . --json > "$profile/typo.json"; then
        echo 'Strict checking accepted a misspelled service member' >&2
        exit 1
      fi
      jq -e 'any(.[0].diagnostics[]; .code == "client_unknown_member" and .span.file == "src/client.luau")' "$profile/typo.json" > /dev/null
    fi
    printf 'Verified %s with the %s analyzer\n' "$template" "$mode"
  done
done

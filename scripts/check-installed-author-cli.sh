#!/usr/bin/env bash
set -euo pipefail

package=$(realpath "$1")
cli="$package/bin/heiko-plugin"
test -x "$cli"
work=$(mktemp -d)
trap 'rm -rf "$work"' EXIT
export HOME="$work" XDG_DATA_HOME="$work/data" XDG_CONFIG_HOME="$work/config" XDG_CACHE_HOME="$work/cache"
unset HEIKO_PLUGINS_DIR HEIKO_DATA_DIR
cd "$work"

"$cli" check-root
"$cli" check
"$cli" new greeter
"$cli" check greeter
"$cli" types --out definitions.luau
test -s definitions.luau
"$cli" test greeter --jobs 1 --json | jq -e '
  length == 1 and .[0].name == "greeter" and
  (.[0].tests | length > 0 and all(.passed))' >/dev/null

# Installation must run the tests, and repeating a transaction with no
# changes must not create another version.
cp greeter/tests/plugin.luau tests-before
printf '\nerror("broken starter")\n' >> greeter/tests/plugin.luau
if "$cli" install greeter --json > rejected.json 2>&1; then
  echo "Installed a package with broken tests" >&2
  exit 1
fi
grep -q 'broken starter' rejected.json
mv tests-before greeter/tests/plugin.luau
"$cli" install greeter --json > installed.json
jq -e '.name == "greeter" and (.commit | length > 0)' installed.json >/dev/null
"$cli" install greeter --json > repeated.json
cmp installed.json repeated.json

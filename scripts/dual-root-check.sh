#!/usr/bin/env bash
# Unified local, CI, and Nightly dual-root test runner & failure replay helper (issue #403).
#
# Usage:
#   scripts/dual-root-check.sh --mode ci [--out <dir>] [--seed <u64>] [--revision <sha>] [--nix]
#   scripts/dual-root-check.sh --mode nightly [--out <dir>] [--seed <u64>] [--revision <sha>] [--nix]
#   scripts/dual-root-check.sh --replay <artifact-dir> [--replay-root <root>] [--replay-test <name>]
set -euo pipefail

SCRIPT_DIR="$(CDPATH='' cd -- "$(dirname -- "${BASH_SOURCE[0]}")" && pwd)"
REPO_ROOT="$(CDPATH='' cd -- "$SCRIPT_DIR/.." && pwd)"
VERIFIER="$SCRIPT_DIR/verify-dual-root-artifacts.py"

MODE="ci"
OUT_DIR=""
REVISION=""
SEED=""
FILTER=""
FILTER_SET=0
CASES=""
TIMEOUT=""
USE_NIX=0
HEIKO_PLUGIN_BIN=""
UI_TRANSITIONS_BIN=""
REPLAY_DIR=""
REPLAY_ROOT=""
REPLAY_TEST=""
SKIP_FAULT_MATRIX=0

usage() {
  cat <<'EOF'
Usage: scripts/dual-root-check.sh [options]

Options:
  --mode <ci|nightly>         Run CI dual-root smoke (default) or Nightly full dual-root suite
  --out <dir>                 Output directory for sanitized replay artifacts
  --revision <sha>            Tested VCS revision (defaults to GITHUB_SHA / jj / git HEAD)
  --seed <u64>                Deterministic seed (default: 403 for ci, GITHUB_RUN_ID or 403 for nightly)
  --filter <text>             Override test filter (ci default: fault_workflow; nightly default: none)
  --cases <n>                 Override Hegel case count (ci default: 3; nightly default: 100)
  --timeout <secs>            Override per-property timeout (ci default: 120; nightly default: 600)
  --nix                       Wrap cargo invocations with `nix develop -c`
  --heiko-plugin <path>       Use a prebuilt heiko-plugin binary instead of `cargo run`
  --ui-transitions <path>     Use a prebuilt ui_transitions binary instead of `cargo run`
  --skip-fault-matrix         Nightly mode: skip running client_fault_matrix nextest target
  --replay <artifact-dir>     Replay one recorded failure from an artifact dir using the documented CLI
  --replay-root <root>        Select a specific root when replaying
  --replay-test <name>        Select a specific test substring when replaying
  -h, --help                  Show this help message
EOF
}

while [[ $# -gt 0 ]]; do
  case "$1" in
    --mode) MODE="$2"; shift 2 ;;
    --out) OUT_DIR="$2"; shift 2 ;;
    --revision) REVISION="$2"; shift 2 ;;
    --seed) SEED="$2"; shift 2 ;;
    --filter) FILTER="$2"; FILTER_SET=1; shift 2 ;;
    --cases) CASES="$2"; shift 2 ;;
    --timeout) TIMEOUT="$2"; shift 2 ;;
    --nix) USE_NIX=1; shift ;;
    --heiko-plugin) HEIKO_PLUGIN_BIN="$2"; shift 2 ;;
    --ui-transitions) UI_TRANSITIONS_BIN="$2"; shift 2 ;;
    --skip-fault-matrix) SKIP_FAULT_MATRIX=1; shift ;;
    --replay) REPLAY_DIR="$2"; shift 2 ;;
    --replay-root) REPLAY_ROOT="$2"; shift 2 ;;
    --replay-test) REPLAY_TEST="$2"; shift 2 ;;
    -h|--help) usage; exit 0 ;;
    *) echo "unknown option: $1" >&2; usage >&2; exit 2 ;;
  esac
done

run_cargo() {
  if [[ "$USE_NIX" -eq 1 ]]; then
    nix develop -c "$@"
  else
    "$@"
  fi
}

run_heiko_plugin() {
  if [[ -n "$HEIKO_PLUGIN_BIN" ]]; then
    "$HEIKO_PLUGIN_BIN" "$@"
  else
    run_cargo cargo run --profile release-tests -p heiko-plugin -- "$@"
  fi
}

run_ui_transitions() {
  if [[ -n "$UI_TRANSITIONS_BIN" ]]; then
    "$UI_TRANSITIONS_BIN" "$@"
  else
    run_cargo cargo run --profile release-tests -p heiko-plugin --example ui_transitions -- "$@"
  fi
}

detect_revision() {
  if [[ -n "${GITHUB_SHA:-}" ]]; then
    printf '%s\n' "$GITHUB_SHA"
    return
  fi
  if command -v jj >/dev/null 2>&1 && [[ -d "$REPO_ROOT/.jj" ]]; then
    local rev
    rev="$(jj --no-pager --color=never log --ignore-working-copy --no-graph -r @ -T 'commit_id' 2>/dev/null || true)"
    if [[ -n "$rev" ]]; then
      printf '%s\n' "$rev"
      return
    fi
  fi
  git -C "$REPO_ROOT" rev-parse HEAD
}

sha256_file() {
  python3 - "$1" <<'PY'
import hashlib, pathlib, sys
print(hashlib.sha256(pathlib.Path(sys.argv[1]).read_bytes()).hexdigest())
PY
}

cd "$REPO_ROOT"
export CARGO_PROFILE_DEV_DEBUG="${CARGO_PROFILE_DEV_DEBUG:-0}"
export CARGO_PROFILE_TEST_DEBUG="${CARGO_PROFILE_TEST_DEBUG:-0}"
export CARGO_INCREMENTAL="${CARGO_INCREMENTAL:-0}"
export HEIKO_PLUGINS_DIR="$REPO_ROOT/plugins"

if [[ -n "$REPLAY_DIR" ]]; then
  WORK_TMP="$(mktemp -d)"
  trap 'rm -rf "$WORK_TMP"' EXIT
  BUNDLE_PATH="$WORK_TMP/default-root.bundle"
  run_heiko_plugin pack-client client/default --out "$BUNDLE_PATH" >/dev/null
  export HEIKO_CLIENT_BUNDLE="$BUNDLE_PATH"

  mapfile -t REPLAY_ARGS < <(python3 - "$REPLAY_DIR" "$REPLAY_ROOT" "$REPLAY_TEST" <<'PY'
import json, pathlib, shlex, sys

artifact_dir = pathlib.Path(sys.argv[1])
want_root = sys.argv[2]
want_test = sys.argv[3]

traces_path = artifact_dir / "minimized-traces.json"
manifest_path = artifact_dir / "artifact-manifest.json"
selected_cmd = None

if traces_path.is_file():
    traces = json.loads(traces_path.read_text(encoding="utf-8"))
    for entry in traces.get("failure_traces", []):
        if want_root and entry.get("root") != want_root:
            continue
        if want_test and want_test not in str(entry.get("test", "")):
            continue
        if entry.get("replay_cli"):
            selected_cmd = entry["replay_cli"]
            break

if selected_cmd is None and manifest_path.is_file():
    manifest = json.loads(manifest_path.read_text(encoding="utf-8"))
    replay = manifest.get("replay_cli", {})
    if want_root and want_root in replay.get("per_root", {}):
        selected_cmd = replay["per_root"][want_root]
    else:
        selected_cmd = replay.get("matrix")
    if selected_cmd and want_test:
        selected_cmd = f"{selected_cmd} --filter {shlex.quote(want_test)}"

if not selected_cmd:
    print(f"no replay command found in {artifact_dir}", file=sys.stderr)
    sys.exit(1)

tokens = shlex.split(selected_cmd)
if tokens and tokens[0] == "heiko-plugin":
    tokens = tokens[1:]
for token in tokens:
    print(token)
PY
)
  echo "Replaying with documented CLI: heiko-plugin ${REPLAY_ARGS[*]}" >&2
  run_heiko_plugin "${REPLAY_ARGS[@]}"
  exit $?
fi

if [[ "$MODE" != "ci" && "$MODE" != "nightly" ]]; then
  echo "invalid --mode: $MODE (expected ci or nightly)" >&2
  exit 2
fi

if [[ -z "$OUT_DIR" ]]; then
  OUT_DIR="$REPO_ROOT/target/dual-root-artifacts/$MODE"
fi
if [[ -z "$REVISION" ]]; then
  REVISION="$(detect_revision)"
fi
if [[ -z "$SEED" ]]; then
  if [[ "$MODE" == "nightly" ]]; then
    SEED="${GITHUB_RUN_ID:-403}"
  else
    SEED="403"
  fi
fi
if [[ "$FILTER_SET" -eq 0 && "$MODE" == "ci" ]]; then
  FILTER="fault_workflow"
fi
if [[ -z "$CASES" ]]; then
  if [[ "$MODE" == "nightly" ]]; then
    CASES="100"
  else
    CASES="3"
  fi
fi
if [[ -z "$TIMEOUT" ]]; then
  if [[ "$MODE" == "nightly" ]]; then
    TIMEOUT="600"
  else
    TIMEOUT="120"
  fi
fi

WORK_TMP="$(mktemp -d)"
trap 'rm -rf "$WORK_TMP"' EXIT

BUNDLE_PATH="$WORK_TMP/default-root.bundle"
run_heiko_plugin pack-client client/default --out "$BUNDLE_PATH" >/dev/null
BUNDLE_SHA="$(sha256_file "$BUNDLE_PATH")"
export HEIKO_CLIENT_BUNDLE="$BUNDLE_PATH"

MATRIX_RAW="$WORK_TMP/raw-matrix-report.json"
MATRIX_CMD=(
  test tests/ui
  --screen-root-matrix "packaged,$BUNDLE_PATH"
  --seed "$SEED"
  --cases "$CASES"
  --timeout "$TIMEOUT"
  --json
)
if [[ "$MODE" == "nightly" ]]; then
  MATRIX_CMD+=(--exclude-layout-only)
fi
if [[ -n "$FILTER" ]]; then
  MATRIX_CMD+=(--filter "$FILTER")
fi

echo "Running dual-root $MODE matrix (rev=${REVISION:0:12}, seed=$SEED, cases=$CASES, bundle=${BUNDLE_SHA:0:12})" >&2
MATRIX_RC=0
run_heiko_plugin "${MATRIX_CMD[@]}" > "$MATRIX_RAW" || MATRIX_RC=$?

PACKAGE_ARGS=(
  package
  --out "$OUT_DIR"
  --mode "$MODE"
  --revision "$REVISION"
  --seed "$SEED"
  --matrix-report "$MATRIX_RAW"
  --package-digest "packaged=$BUNDLE_SHA"
)

FAULT_RC=0
TRANSITIONS_RC=0
if [[ "$MODE" == "nightly" ]]; then
  if [[ "$SKIP_FAULT_MATRIX" -eq 0 ]]; then
    echo "Running nightly client_fault_matrix" >&2
    run_cargo cargo nextest run --cargo-profile release-tests -p heiko-plugin --test client_fault_matrix --no-fail-fast || FAULT_RC=$?
    if [[ "$FAULT_RC" -eq 0 ]]; then
      PACKAGE_ARGS+=(--fault-matrix-passed true)
    else
      PACKAGE_ARGS+=(--fault-matrix-passed false)
    fi
  else
    PACKAGE_ARGS+=(--fault-matrix-passed true)
  fi

  echo "Checking ui_transitions expectations and generating dual-root transition reports" >&2
  run_cargo cargo test --profile release-tests -p heiko-plugin --example ui_transitions || TRANSITIONS_RC=$?
  TR_NATIVE="$WORK_TMP/ui-transitions-native.json"
  TR_PACKAGED="$WORK_TMP/ui-transitions-packaged.json"
  run_ui_transitions --root native > "$TR_NATIVE" || TRANSITIONS_RC=$?
  run_ui_transitions --root packaged > "$TR_PACKAGED" || TRANSITIONS_RC=$?
  if [[ -s "$TR_NATIVE" ]]; then
    PACKAGE_ARGS+=(--transitions-native "$TR_NATIVE")
  fi
  if [[ -s "$TR_PACKAGED" ]]; then
    PACKAGE_ARGS+=(--transitions-packaged "$TR_PACKAGED")
  fi
fi

# Always package sanitized traces before failing, then verify strictly.
if [[ "$MATRIX_RC" -ne 0 ]]; then
  python3 "$VERIFIER" "${PACKAGE_ARGS[@]}" --allow-failed-matrix || true
  echo "dual-root $MODE matrix failed (exit=$MATRIX_RC); sanitized traces saved to $OUT_DIR" >&2
  exit "$MATRIX_RC"
fi

if [[ "$FAULT_RC" -ne 0 ]]; then
  python3 "$VERIFIER" "${PACKAGE_ARGS[@]}" || true
  echo "nightly client_fault_matrix failed (exit=$FAULT_RC)" >&2
  exit "$FAULT_RC"
fi

if [[ "$TRANSITIONS_RC" -ne 0 ]]; then
  python3 "$VERIFIER" "${PACKAGE_ARGS[@]}" || true
  echo "nightly ui_transitions failed (exit=$TRANSITIONS_RC)" >&2
  exit "$TRANSITIONS_RC"
fi

python3 "$VERIFIER" "${PACKAGE_ARGS[@]}"

#!/usr/bin/env bash
# Reproducible Android offline startup, timing, and recovery smoke harness (#252).
#
# Usage:
#   scripts/android-client-smoke.sh --serial <adb-serial> --healthy-apk <path> [--broken-apk <path>] [--samples 5] [--out <dir>]
#
# Requires an isolated ARM64 Android device or supported ARM64 emulator with
# airplane mode ON and Wi-Fi OFF. Fails closed if any target, log marker, or
# timing sample is missing.
set -euo pipefail

PACKAGE="dev.cfcosta.heiko"
ACTIVITY="$PACKAGE/.HeikoActivity"
SERIAL=""
HEALTHY_APK=""
BROKEN_APK=""
SAMPLES=5
OUT_DIR=""

usage() {
  cat <<'EOF'
Usage: scripts/android-client-smoke.sh --serial <serial> --healthy-apk <apk> [options]

Options:
  --serial <serial>       Explicit adb target serial (required)
  --healthy-apk <path>    Path to the healthy debug APK (required)
  --broken-apk <path>     Path to the broken-layout debug APK for recovery check
  --samples <n>           Alternating cold-start samples per mode (default: 5)
  --out <dir>             Output artifact directory (default: mktemp -d)
  -h, --help              Show this help
EOF
}

while [ $# -gt 0 ]; do
  case "$1" in
    --serial) SERIAL="${2:?}"; shift 2 ;;
    --healthy-apk) HEALTHY_APK="${2:?}"; shift 2 ;;
    --broken-apk) BROKEN_APK="${2:?}"; shift 2 ;;
    --samples) SAMPLES="${2:?}"; shift 2 ;;
    --out) OUT_DIR="${2:?}"; shift 2 ;;
    -h|--help) usage; exit 0 ;;
    *) echo "android-client-smoke: unknown argument: $1" >&2; usage >&2; exit 2 ;;
  esac
done

if [ -z "$SERIAL" ] || [ -z "$HEALTHY_APK" ]; then
  echo "android-client-smoke: --serial and --healthy-apk are required" >&2
  usage >&2
  exit 2
fi
if [ ! -f "$HEALTHY_APK" ]; then
  echo "android-client-smoke: healthy APK not found: $HEALTHY_APK" >&2
  exit 2
fi
if [ -n "$BROKEN_APK" ] && [ ! -f "$BROKEN_APK" ]; then
  echo "android-client-smoke: broken APK not found: $BROKEN_APK" >&2
  exit 2
fi
if ! command -v adb >/dev/null 2>&1; then
  echo "android-client-smoke: adb not found (run inside 'nix develop .#android')" >&2
  exit 2
fi

OUT_DIR="${OUT_DIR:-$(mktemp -d "${TMPDIR:-/tmp}/heiko-android-smoke.XXXXXX")}"
mkdir -p "$OUT_DIR"

adb_s() {
  adb -s "$SERIAL" "$@"
}

# Verify target exists and is online.
if ! adb devices | awk -v s="$SERIAL" '$1 == s && $2 == "device" { found = 1 } END { exit !found }'; then
  echo "android-client-smoke: target '$SERIAL' is not online in 'adb devices'" >&2
  exit 1
fi

# Verify airplane mode is enabled and Wi-Fi is disabled.
AIRPLANE=$(adb_s shell settings get global airplane_mode_on | tr -d '\r')
WIFI=$(adb_s shell settings get global wifi_on | tr -d '\r')
if [ "$AIRPLANE" != "1" ] || [ "$WIFI" != "0" ]; then
  echo "android-client-smoke: require airplane_mode_on=1 and wifi_on=0 (got airplane=$AIRPLANE wifi=$WIFI)" >&2
  exit 1
fi

# Capture device, revision, and APK metadata.
HEALTHY_APK_SHA=$(sha256sum "$HEALTHY_APK" | awk '{print $1}')
HEALTHY_BUNDLE_SHA=$(unzip -p "$HEALTHY_APK" assets/client/default.sha256 | tr -d '\r\n ')
REV=$(git rev-parse HEAD 2>/dev/null || echo "unknown")

{
  echo "revision=$REV"
  echo "serial=$SERIAL"
  echo "airplane_mode_on=$AIRPLANE"
  echo "wifi_on=$WIFI"
  echo "ro.product.model=$(adb_s shell getprop ro.product.model | tr -d '\r')"
  echo "ro.product.cpu.abi=$(adb_s shell getprop ro.product.cpu.abi | tr -d '\r')"
  echo "ro.build.version.sdk=$(adb_s shell getprop ro.build.version.sdk | tr -d '\r')"
  echo "ro.build.fingerprint=$(adb_s shell getprop ro.build.fingerprint | tr -d '\r')"
  echo "healthy_apk_sha256=$HEALTHY_APK_SHA"
  echo "healthy_bundle_sha256=$HEALTHY_BUNDLE_SHA"
} > "$OUT_DIR/environment.txt"

if [ -n "$BROKEN_APK" ]; then
  BROKEN_APK_SHA=$(sha256sum "$BROKEN_APK" | awk '{print $1}')
  BROKEN_BUNDLE_SHA=$(unzip -p "$BROKEN_APK" assets/client/default.sha256 | tr -d '\r\n ')
  {
    echo "broken_apk_sha256=$BROKEN_APK_SHA"
    echo "broken_bundle_sha256=$BROKEN_BUNDLE_SHA"
  } >> "$OUT_DIR/environment.txt"
fi

run_sample() {
  local mode="$1"      # luau | native | recovery
  local enabled="$2"   # true | false
  local expected_marker="$3"
  local tag="$4"

  adb_s shell am force-stop "$PACKAGE"
  adb_s logcat -c
  adb_s shell dumpsys gfxinfo "$PACKAGE" reset >/dev/null 2>&1 || true

  local start_out
  start_out=$(adb_s shell am start -W -n "$ACTIVITY" --ez heiko_luau_root "$enabled" | tr -d '\r')
  printf '%s\n' "$start_out" > "$OUT_DIR/${tag}.start.txt"

  local total_time
  total_time=$(printf '%s\n' "$start_out" | awk -F': ' '/^TotalTime:/ {print $2}')
  if [ -z "$total_time" ]; then
    echo "android-client-smoke: missing TotalTime for $tag" >&2
    exit 1
  fi

  sleep 2
  local pid
  pid=$(adb_s shell pidof "$PACKAGE" | tr -d '\r' | awk '{print $1}')
  if [ -z "$pid" ]; then
    echo "android-client-smoke: app process not running for $tag" >&2
    exit 1
  fi

  adb_s logcat -d --pid="$pid" > "$OUT_DIR/${tag}.logcat.txt"
  if ! grep -Fq "$expected_marker" "$OUT_DIR/${tag}.logcat.txt"; then
    echo "android-client-smoke: missing expected log marker '$expected_marker' in $OUT_DIR/${tag}.logcat.txt" >&2
    exit 1
  fi

  adb_s shell dumpsys meminfo "$PACKAGE" > "$OUT_DIR/${tag}.meminfo.txt"
  adb_s shell dumpsys gfxinfo "$PACKAGE" framestats > "$OUT_DIR/${tag}.gfxinfo.txt"
  adb_s exec-out screencap -p > "$OUT_DIR/${tag}.png"

  local pss
  pss=$(awk '/TOTAL PSS:/ {print $3; exit}' "$OUT_DIR/${tag}.meminfo.txt")
  echo "$tag mode=$mode total_time_ms=$total_time total_pss_kb=${pss:-unknown}" >> "$OUT_DIR/summary.txt"
}

echo "Installing healthy APK on $SERIAL..."
adb_s install -r "$HEALTHY_APK" >/dev/null

for i in $(seq 1 "$SAMPLES"); do
  run_sample "native" "false" "phone client startup mode=native" "native-${i}"
  run_sample "luau" "true" "phone client startup mode=luau sha256=${HEALTHY_BUNDLE_SHA}" "luau-${i}"
done

if [ -n "$BROKEN_APK" ]; then
  echo "Installing broken APK on $SERIAL for offline recovery check..."
  adb_s install -r "$BROKEN_APK" >/dev/null
  run_sample "recovery" "true" "phone client startup mode=recovery sha256=${BROKEN_BUNDLE_SHA}" "recovery-1"
  echo "Reinstalling healthy APK on $SERIAL..."
  adb_s install -r "$HEALTHY_APK" >/dev/null
  run_sample "luau" "true" "phone client startup mode=luau sha256=${HEALTHY_BUNDLE_SHA}" "luau-restored"
fi

echo "Android offline smoke complete. Artifacts written to: $OUT_DIR"
cat "$OUT_DIR/summary.txt"

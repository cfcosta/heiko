#!/usr/bin/env bash
# Pull-request checks for model inference. Synthetic credentials and local
# peers only. Set CARGO_NET_OFFLINE=true with an already populated cache.
set -euo pipefail
cd "$(dirname "$0")/.."

packages=(
  -p heiko-ai -p heiko-agent -p heiko-messages -p heiko-scripted -p heiko-testing
  -p heiko-chatgpt -p heiko-google -p heiko-openrouter
)
selection=(--locked --release --profile default "${packages[@]}")
cargo nextest list "${selection[@]}" --message-format json |
  jq -erf scripts/inference-tests.jq
cargo nextest run "${selection[@]}" --no-fail-fast --no-tests fail
cargo test --locked --release --doc "${packages[@]}"
RUSTDOCFLAGS="${RUSTDOCFLAGS:-} -D warnings" \
  cargo doc --locked --no-deps -p heiko-ai
cargo clippy --locked "${packages[@]}" --all-targets -- -D warnings

# These are correctness checks on small workloads. Timing on a shared
# runner has no pass threshold. Each executable validates its own output.
export RUNS=3 TURNS=8 PAYLOAD=2048 DELTAS=12 THINK_MS=0
export HISTORY=1 VERIFY=1 JSON=1
cargo bench --locked -p heiko-ai --bench input --bench transport

# Exercise all supported TLS modes. HTTP/1.1 checkout can race a second
# dial. Assert reuse and leave the exact number of racing dials open.
for provider in raw google openrouter; do
  for mode in once http1 http2; do
    PROVIDER="$provider" MODE="$mode" cargo bench --locked -p heiko-ai --bench http |
      jq -es --arg mode "$mode" --arg provider "$provider" \
        --argjson runs "$RUNS" --argjson turns "$TURNS" '
        length == 1 and (.[0] |
          .mode == $mode and .provider == $provider and
          .requests == $runs * $turns and
          .count == .requests and .first_turn.count == $runs and
          .later_turns.count == ($turns - 1) * $runs and
          (if $mode == "once" then .h2 == 0 and .handshakes == .requests
           elif $mode == "http1" then .h2 == 0 and
             .connections_used > 0 and .connections_used < .requests
           else .h2 == 1 and .handshakes == 1 end))
      '
  done
done

# Check all three reuse modes. A zero deadline exercises the goodput
# calculation without giving a shared runner a speed requirement.
for control in cold full delta; do
  WS_CONTROL="$control" RUNS=1 SLO_US=0 \
    cargo bench --locked -p heiko-ai --bench transport |
    jq -es --arg control "$control" --argjson turns "$TURNS" '
      length == 1 and (.[0] |
        .mode == $control and .count == $turns and .first_turn.count == 1 and
        .later_turns.count == $turns - 1 and
        .slo_us == 0 and .on_time == 0 and .on_time_per_second == 0)
    '
done

# Check the agent and plugin paths with two failures before success.
for mode in agent side; do
  MODE="$mode" BLOCKS=3 FAILURES=2 cargo bench --locked -p heiko-agent --bench calls |
    jq -es --arg mode "$mode" --argjson turns "$TURNS" '
      length == 1 and (.[0] |
        .mode == $mode and .count == $turns and .attempts == 3 * $turns and
        .blocks == 3 and .failures == 2 and
        ((.ttft_us == null) == ($mode == "side")))
    '
done

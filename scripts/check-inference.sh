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
cargo clippy --locked "${packages[@]}" --all-targets -- -D warnings

# These are correctness checks on small workloads. Timing on a shared
# runner has no pass threshold. Each executable validates its own output.
export RUNS=3 TURNS=8 PAYLOAD=2048 DELTAS=12 THINK_MS=0
export HISTORY=1 VERIFY=1 MODE=http1 JSON=1
cargo bench --locked -p heiko-ai --bench input --bench transport --bench http

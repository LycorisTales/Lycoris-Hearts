#!/usr/bin/env bash
# Run the workspace tests on this Mac and keep the output. Tests that read the
# game ISO run only when LYCORIS_GAME_PATH (and LYCORIS_USA_ISO /
# LYCORIS_JAPAN_ISO) name it; the rest need nothing but the checkout.
set -euo pipefail
source "$(dirname "$0")/system-info.sh"

cd "$repo"
log="$logs/test-$(date +%Y-%m-%d_%H-%M-%S).log"
{
  echo "Lycoris Hearts tests, $(date)"
  system_info
  echo
} > "$log"
echo "Log: $log"
# Debug test builds need a large main-thread stack, as on Windows.
RUST_MIN_STACK=67108864 cargo test --workspace --locked --no-fail-fast 2>&1 | tee -a "$log"

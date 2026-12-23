#!/usr/bin/env bash
# Build Lycoris Hearts for this Mac and run it from the terminal, keeping a log
# of everything it prints. When the game closes, the log (and a trace's
# cadence CSV) is also copied to the checkout's artifacts/apple, which is the
# PC's folder when the checkout is its network share. Arguments go to the
# game, for example:
#
#   bash platform/apple/macos/run-macos.sh --game-path ~/Games/game.iso
set -euo pipefail
source "$(dirname "$0")/system-info.sh"

cd "$repo"
cargo build --release --locked -p lycoris-app --bin LycorisHearts

log="$logs/run-$(date +%Y-%m-%d_%H-%M-%S).log"
{
  echo "Lycoris Hearts run, $(date)"
  system_info
  echo "arguments: $*"
  env | grep -E '^(LYCORIS_|MTL_|WGPU_|RUST_LOG)' || true
  echo
} > "$log"
echo "Log: $log"
status=0
"$CARGO_TARGET_DIR/release/LycorisHearts" "$@" 2>&1 | tee -a "$log" || status=$?
mkdir -p "$repo/artifacts/apple" &&
  cp "$log" ${LYCORIS_CADENCE_PROBE:+"$LYCORIS_CADENCE_PROBE"} "$repo/artifacts/apple/" &&
  echo "Copied to $repo/artifacts/apple" || true
exit "$status"

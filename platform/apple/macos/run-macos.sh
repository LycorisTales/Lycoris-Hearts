#!/usr/bin/env bash
# Build Lycoris Tales for this Mac and run it from the terminal, keeping a log
# of everything it prints. Arguments go to the game, for example:
#
#   bash platform/apple/macos/run-macos.sh --game-path ~/Games/game.iso
set -euo pipefail
source "$(dirname "$0")/system-info.sh"

cd "$repo"
cargo build --release --locked -p lycoris-app --bin lycoris-game

log="$logs/run-$(date +%Y-%m-%d_%H-%M-%S).log"
{
  echo "Lycoris Tales run, $(date)"
  system_info
  echo "arguments: $*"
  env | grep -E '^(LYCORIS_|MTL_|WGPU_|RUST_LOG)' || true
  echo
} > "$log"
echo "Log: $log"
"$CARGO_TARGET_DIR/release/lycoris-game" "$@" 2>&1 | tee -a "$log"

#!/usr/bin/env bash
# Run the game like run-macos.sh with its timing traces on, for lag reports:
# scene, scene-build (shader compile) and picture-preparation timings in the
# run log, a cadence CSV next to it, macOS's Metal performance HUD on screen
# (GPU time per frame), and a memory log with the Mac's memory statistics
# every few seconds, which tells swapping or compression from rendering cost.
#
#   bash platform/apple/macos/trace-macos.sh --game-path ~/Games/game.iso
#
# PACER=0 makes a second run without audio-paced pictures, which tells a
# pacing stall from rendering cost. HUD=0 leaves the Metal HUD off, so it
# cannot affect the presentation times in the cadence CSV.
set -euo pipefail
source "$(dirname "$0")/system-info.sh"
stamp="$(date +%Y-%m-%d_%H-%M-%S)"
export LYCORIS_CADENCE_PROBE="$logs/cadence-$stamp.csv"
export LYCORIS_SCENE_TIMING=1 LYCORIS_PICTURE_TIMING=1 LYCORIS_LAYOUT_PROBE=1
export LYCORIS_ORDERED_ALPHA_PROBE=1
if [ "${HUD:-1}" != 0 ]; then
  export MTL_HUD_ENABLED=1
fi
if [ "${PACER:-1}" = 0 ]; then
  export LYCORIS_AUDIO_PRESENT_PACER=0
fi

# vm_stat and the memory pressure level every 5 seconds while the game runs;
# the loop ends with this script.
memory="$logs/memory-$stamp.log"
sample_memory() {
  echo "Lycoris Hearts memory samples, $(date), every 5 s while LycorisHearts runs"
  while kill -0 "$$" 2> /dev/null; do
    if pgrep -x LycorisHearts > /dev/null; then
      echo "== $(date +%H:%M:%S)"
      vm_stat || true
      sysctl vm.swapusage kern.memorystatus_vm_pressure_level kern.memorystatus_level || true
    fi
    sleep 5
  done
}
sample_memory > "$memory" 2>&1 &
sampler=$!
trap 'kill "$sampler" 2> /dev/null || true' EXIT
echo "Memory log: $memory"

status=0
bash "$(dirname "$0")/run-macos.sh" "$@" || status=$?
kill "$sampler" 2> /dev/null || true
wait "$sampler" 2> /dev/null || true
mkdir -p "$repo/artifacts/apple" &&
  cp "$memory" "$repo/artifacts/apple/" &&
  echo "Copied $(basename "$memory") to $repo/artifacts/apple" || true
exit "$status"

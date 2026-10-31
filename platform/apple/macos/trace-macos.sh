#!/usr/bin/env bash
# Run the game like run-macos.sh with its timing traces on, for lag reports:
# scene, scene-build (shader compile) and picture-preparation timings in the
# run log, a cadence CSV next to it, and macOS's Metal performance HUD on
# screen (GPU time per frame).
#
#   bash platform/apple/macos/trace-macos.sh --game-path ~/Games/game.iso
#
# PACER=0 makes a second run without audio-paced pictures, which tells a
# pacing stall from rendering cost.
set -euo pipefail
logs="$HOME/Library/Logs/Lycoris Tales"
mkdir -p "$logs"
export LYCORIS_CADENCE_PROBE="$logs/cadence-$(date +%Y-%m-%d_%H-%M-%S).csv"
export LYCORIS_SCENE_TIMING=1 LYCORIS_PICTURE_TIMING=1 LYCORIS_LAYOUT_PROBE=1
export LYCORIS_ORDERED_ALPHA_PROBE=1
export MTL_HUD_ENABLED=1
if [ "${PACER:-1}" = 0 ]; then
  export LYCORIS_AUDIO_PRESENT_PACER=0
fi
exec bash "$(dirname "$0")/run-macos.sh" "$@"

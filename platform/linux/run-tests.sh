#!/usr/bin/env bash
# Runs the Linux source picker's tests: the unit tests, and the ones that talk
# to a real session bus, which are marked #[ignore] because they need
# dbus-daemon (install-deps.sh installs it). Used by the Build workflow's Linux
# job and by test-pipeline.sh, so the two cannot drift apart.
set -euo pipefail
cd "$(dirname "${BASH_SOURCE[0]}")/../.."

export PATH="${CARGO_HOME:-$HOME/.cargo}/bin:$PATH"
FILTER="source_picker::linux"

die() { printf 'error: %s\n' "$*" >&2; exit 1; }

command -v dbus-daemon > /dev/null 2>&1 || die "dbus-daemon is missing (install-deps.sh installs it)"

# A filter that matches nothing passes quietly, so look for the real-bus tests
# first: if the module moves or they are renamed, this fails instead of the
# tests silently not running.
listed="$(cargo test --locked --workspace "$FILTER" -- --include-ignored --list 2> /dev/null | grep -c 'real_bus_' || true)"
[[ "${listed:-0}" -ge 1 ]] || die "found no real-bus tests under $FILTER; was the module renamed?"

printf '==> Running %s tests (%s need dbus-daemon)\n' "$FILTER" "$listed"
cargo test --locked --workspace "$FILTER" -- --include-ignored

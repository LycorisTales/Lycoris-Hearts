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

command -v dbus-daemon > /dev/null 2>&1 || die "dbus-daemon is missing, run install-deps.sh first."

# The tests are in the app's library. Building first lets a compile error show
# as itself, not as missing tests.
cargo test --locked -p lycoris-app --lib --no-run

listed="$(cargo test --locked -p lycoris-app --lib "$FILTER" -- --include-ignored --list | grep -c 'real_bus_' || true)"
[[ "${listed:-0}" -ge 1 ]] || die "found no real-bus tests under $FILTER; was the module renamed?"

printf '==> Running %s tests (%s need dbus-daemon)\n' "$FILTER" "$listed"
cargo test --locked -p lycoris-app --lib "$FILTER" -- --include-ignored

#!/usr/bin/env bash
# Installs what the Linux build needs on a Debian or Ubuntu machine, then Rust.
# Used by the Build workflow's Linux job and by test-pipeline.sh, so the two
# cannot drift apart.
#
# LINUX_PACKAGES  extra apt packages, space separated (none)
set -euo pipefail
cd "$(dirname "${BASH_SOURCE[0]}")/../.."

RUSTUP_VERSION="1.29.1"
RUSTUP_SHA256="dda7234360b7f578ca8b0ddcb80145646fa61a67c1720a5abc7051b35c9fcb71"

SUDO=""
[[ $(id -u) -eq 0 ]] || SUDO="sudo"

export DEBIAN_FRONTEND=noninteractive
$SUDO apt-get update
# build-essential brings binutils, which the glibc check in build-tarball.sh
# uses. python3 runs tools/license-notices.py. libasound2-dev is the one system
# library the game's crates link at build time (alsa-sys); the Wayland client
# library is loaded at run time. dbus-daemon gives run-tests.sh a private
# session bus for the portal tests.
# shellcheck disable=SC2086
$SUDO apt-get install -y --no-install-recommends \
    build-essential pkg-config curl ca-certificates git python3 \
    libasound2-dev dbus-daemon ${LINUX_PACKAGES:-}

export CARGO_HOME="${CARGO_HOME:-$HOME/.cargo}"
export PATH="$CARGO_HOME/bin:$PATH"
if ! command -v rustup > /dev/null 2>&1; then
    if [[ "$(uname -m)" != "x86_64" ]]; then
        echo "error: the pinned rustup installer is for x86-64; install rustup yourself on this machine" >&2
        exit 1
    fi
    installer="$(mktemp -d)"
    trap 'rm -rf "$installer"' EXIT
    curl --proto '=https' --tlsv1.2 -sSfL -o "$installer/rustup-init" \
        "https://static.rust-lang.org/rustup/archive/$RUSTUP_VERSION/x86_64-unknown-linux-gnu/rustup-init"
    echo "$RUSTUP_SHA256  $installer/rustup-init" | sha256sum -c -
    chmod +x "$installer/rustup-init"
    "$installer/rustup-init" -y --profile minimal --default-toolchain none --no-modify-path
fi

rustup toolchain install
rustc --version

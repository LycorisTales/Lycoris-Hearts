#!/usr/bin/env bash
# Installs what the Linux build needs on a Debian or Ubuntu machine, then Rust.
# Used by the Build workflow's Linux job and by test-pipeline.sh, so the two
# cannot drift apart.
#
# LINUX_PACKAGES  extra apt packages, space separated (none)
set -euo pipefail
cd "$(dirname "${BASH_SOURCE[0]}")/../.."

SUDO=""
[[ $(id -u) -eq 0 ]] || SUDO="sudo"

export DEBIAN_FRONTEND=noninteractive
$SUDO apt-get update
# build-essential brings binutils, which the glibc check in build-tarball.sh
# uses. python3 runs tools/license-notices.py. The -dev packages are the
# system libraries the game's crates link at build time.
# shellcheck disable=SC2086
$SUDO apt-get install -y --no-install-recommends \
    build-essential pkg-config curl ca-certificates git python3 \
    libasound2-dev libudev-dev ${LINUX_PACKAGES:-}

export CARGO_HOME="${CARGO_HOME:-$HOME/.cargo}"
export PATH="$CARGO_HOME/bin:$PATH"
if ! command -v rustup > /dev/null 2>&1; then
    curl --proto '=https' --tlsv1.2 -sSf https://sh.rustup.rs |
        sh -s -- -y --profile minimal --default-toolchain none --no-modify-path
fi

rustup toolchain install
rustc --version

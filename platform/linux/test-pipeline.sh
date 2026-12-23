#!/usr/bin/env bash
# Runs the Linux half of the Build workflow on this machine.
#
#   platform/linux/test-pipeline.sh          build in the same container image
#                                            as CI (docker or podman)
#   LYCORIS_DESKTOP_PROFILE=dist platform/linux/test-pipeline.sh   smaller binary
#   platform/linux/test-pipeline.sh --lint   only check the workflows and
#                                            scripts, no build
#
# The container run keeps its Rust toolchain, crate downloads and build output
# in named volumes (lycoris-linux-*), so the second run is fast. Delete them
# with `docker volume rm lycoris-linux-cargo lycoris-linux-rustup lycoris-linux-target`.
set -euo pipefail
ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)"
cd "$ROOT"

OUT="$ROOT/target/test-pipeline"
TARBALL="$OUT/lycoris-hearts-linux-x64.tar.gz"
mode="container"
case "${1:-}" in
    "") ;;
    --lint) mode="lint" ;;
    *) echo "usage: $0 [--lint]" >&2; exit 2 ;;
esac

log() { printf '==> %s\n' "$*"; }
die() { printf 'error: %s\n' "$*" >&2; exit 1; }

lint() {
    if command -v actionlint > /dev/null 2>&1; then
        log "actionlint"
        actionlint .github/workflows/*.yml
    else
        echo "skipping workflow lint: actionlint is not installed"
    fi
    if command -v shellcheck > /dev/null 2>&1; then
        log "shellcheck"
        shellcheck platform/linux/*.sh
    else
        echo "skipping script lint: shellcheck is not installed"
    fi
}

verify() {
    log "Checking the tarball"
    [[ -f "$TARBALL" ]] || die "missing $TARBALL"
    local listing
    listing="$(tar -tvzf "$TARBALL")"
    grep -Eq '^-rwx[^ ]* .* Lycoris-Hearts/LycorisHearts$' <<< "$listing" ||
        die "LycorisHearts is missing or not executable in the tarball"
    for path in LICENSE THIRD_PARTY_LICENSES.md licensing/dependencies.json licensing/rust/COPYRIGHT-library.html; do
        grep -Fq " Lycoris-Hearts/$path" <<< "$listing" || die "tarball lacks $path"
    done
    sha256sum "$TARBALL"
    head -20 <<< "$listing"
    log "Pipeline OK"
}

if [[ "$mode" == "lint" ]]; then
    lint
    exit 0
fi

lint

# The image is read from build.yml so this run and CI use the same one.
image="${LINUX_IMAGE:-$(awk '/^  linux:/ {f=1} f && /image:/ {print $2; exit}' .github/workflows/build.yml)}"
[[ -n "$image" ]] || die "could not find the Linux job's container image in build.yml"

engine=""
for candidate in docker podman; do
    if command -v "$candidate" > /dev/null 2>&1; then engine="$candidate"; break; fi
done
[[ -n "$engine" ]] || die "docker or podman is needed"

# Rootless engines map the container's root to the host user already, so files
# the container creates are owned correctly and a chown would hand them to a
# sub-uid instead.
rootless() {
    case "$engine" in
        podman) [[ "$(podman info --format '{{.Host.Security.Rootless}}' 2> /dev/null)" == "true" ]] ;;
        docker) docker info --format '{{.SecurityOptions}}' 2> /dev/null | grep -q rootless ;;
    esac
}
chown_back=1
if rootless; then chown_back=0; fi

mkdir -p "$OUT"
# The container builds the files git tracks or would track, so ignored folders
# (game images, build output) are not copied into it.
git ls-files -z --cached --others --exclude-standard > /dev/null 2>&1 ||
    die "this needs a git checkout, to tell which files to build"
git ls-files -z --cached --others --exclude-standard |
    while IFS= read -r -d '' file; do
        if [[ -e "$file" || -L "$file" ]]; then printf '%s\0' "$file"; fi
    done > "$OUT/files.list"
# The copy has no git history, so the tarball's file times are read here.
epoch="${SOURCE_DATE_EPOCH:-$(git log -1 --format=%ct)}"

log "Building in $image with $engine"
# --platform: only x86-64 is packaged, so an Arm host must run the amd64 image.
# :Z relabels the mounts for SELinux hosts and does nothing elsewhere. The
# checkout is read-only; the container copies it to /work and builds there.
# shellcheck disable=SC2016
"$engine" run --rm --platform linux/amd64 \
    -v "$ROOT:/repo:ro,Z" -v "$OUT:/out:Z" -w /work \
    -v lycoris-linux-cargo:/cache/cargo \
    -v lycoris-linux-rustup:/cache/rustup \
    -v lycoris-linux-target:/cache/target \
    -e CARGO_HOME=/cache/cargo -e RUSTUP_HOME=/cache/rustup \
    -e CARGO_TARGET_DIR=/cache/target -e OUT_DIR=/out \
    -e LYCORIS_DESKTOP_PROFILE="${LYCORIS_DESKTOP_PROFILE:-release}" \
    -e SOURCE_DATE_EPOCH="$epoch" \
    -e HOST_UID="$(id -u)" -e HOST_GID="$(id -g)" -e CHOWN_BACK="$chown_back" \
    ${MAX_GLIBC:+-e MAX_GLIBC="$MAX_GLIBC"} \
    "$image" bash -c '
        set -euo pipefail
        handback() {
            [[ "$CHOWN_BACK" == 1 ]] || return 0
            chown -R "$HOST_UID:$HOST_GID" /out 2> /dev/null || true
        }
        trap handback EXIT
        tar -C /repo --null --no-recursion --files-from=/out/files.list -cf - |
            tar -C /work --no-same-owner -xf -
        rm -f /out/files.list
        bash platform/linux/install-deps.sh
        bash platform/linux/run-tests.sh
        bash platform/linux/build-tarball.sh
    '

verify

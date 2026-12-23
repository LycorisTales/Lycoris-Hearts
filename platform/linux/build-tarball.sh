#!/usr/bin/env bash
# Builds the Linux release and packs it as a tarball:
#
#   dist/linux/lycoris-hearts-linux-x64.tar.gz
#     Lycoris-Hearts/LycorisHearts
#     Lycoris-Hearts/LICENSE, THIRD_PARTY_LICENSES.md
#     Lycoris-Hearts/licensing/dependencies.json, licensing/rust/
#
# Run it from anywhere; it works from the repository root. The Rust toolchain
# and the system libraries must already be installed (install-deps.sh).
#
# MAX_GLIBC  highest glibc symbol version the built binary may require;
#            the build fails if it pulls in a newer one       (2.36)
# OUT_DIR    where the tarball goes                           (<repo>/dist/linux)
# LYCORIS_DESKTOP_PROFILE  release (default) or dist for a smaller executable
#
# Running natively on a distro newer than the CI baseline may link newer
# GLIBC_* symbols and fail the check; use platform/linux/test-pipeline.sh
# to build inside the CI environment.
set -euo pipefail
cd "$(dirname "${BASH_SOURCE[0]}")/../.."
ROOT="$PWD"

export PATH="${CARGO_HOME:-$HOME/.cargo}/bin:$PATH"
MAX_GLIBC="${MAX_GLIBC:-2.36}"
OUT_DIR="${OUT_DIR:-$ROOT/dist/linux}"
TARGET_DIR="${CARGO_TARGET_DIR:-$ROOT/target}"
NAME="Lycoris-Hearts"
BIN="LycorisHearts"
TARBALL="$OUT_DIR/lycoris-hearts-linux-x64.tar.gz"

log() { printf '==> %s\n' "$*"; }
die() { printf 'error: %s\n' "$*" >&2; exit 1; }

[[ "$(uname -s)" == "Linux" ]] || die "this builds the Linux package; run it on Linux or in the container (test-pipeline.sh)"
[[ "$(uname -m)" == "x86_64" ]] || die "only x86-64 is packaged, this machine is $(uname -m)"

profile="${LYCORIS_DESKTOP_PROFILE:-release}"
case "$profile" in
    release|dist) ;;
    *) die "LYCORIS_DESKTOP_PROFILE must be release or dist" ;;
esac
log "Building $BIN with the $profile profile"
cargo build --profile "$profile" --locked -p lycoris-app --bin "$BIN"
BINARY="$TARGET_DIR/$profile/$BIN"
[[ -x "$BINARY" ]] || die "build did not produce $BINARY"

# The notice tool reads every dependency's sources offline.
log "Licence notices"
cargo fetch --locked
python3 tools/license-notices.py --target x86_64-unknown-linux-gnu

# ---- Portability checks -----------------------------------------------------

log "Checking glibc requirement (ceiling $MAX_GLIBC)"
command -v objdump > /dev/null 2>&1 || die "objdump is missing (install binutils)"
command -v readelf > /dev/null 2>&1 || die "readelf is missing (install binutils)"
# objdump exits 1 for a static binary, and grep exits 1 when nothing matches;
# under pipefail either would end the script before the message below.
symbols="$(objdump -T "$BINARY" 2>&1 || true)"
found="$(grep -o 'GLIBC_[0-9][0-9.]*' <<< "$symbols" | sed 's/^GLIBC_//' | sort -Vu | tail -1 || true)"
[[ -n "$found" ]] || die "found no glibc symbols in $BINARY; is it statically linked? (objdump said: $(grep -m1 -E 'objdump:|not a dynamic' <<< "$symbols" || echo nothing))"
echo "binary needs glibc $found"
if [[ "$(printf '%s\n%s\n' "$MAX_GLIBC" "$found" | sort -V | tail -1)" != "$MAX_GLIBC" ]]; then
    die "binary needs glibc $found, above the ceiling $MAX_GLIBC; build in the CI image with platform/linux/test-pipeline.sh"
fi

log "Shared libraries the binary asks for"
readelf -d "$BINARY" | awk -F'[][]' '/NEEDED/ {print "  " $2}'

# ---- Package ----------------------------------------------------------------

if [[ -z "${SOURCE_DATE_EPOCH:-}" ]]; then
    if ! SOURCE_DATE_EPOCH="$(git -c safe.directory="$ROOT" log -1 --format=%ct 2> /dev/null)" ||
        [[ -z "$SOURCE_DATE_EPOCH" ]]; then
        [[ -z "${CI:-}" ]] ||
            die "cannot read the commit time from git, so the tarball would not be reproducible"
        echo "warning: no git history; stamping the tarball with the current time" >&2
        SOURCE_DATE_EPOCH="$(date +%s)"
    fi
fi

log "Packaging $TARBALL"
partial="$TARBALL.partial"
stage="$(mktemp -d)"
trap 'rm -rf "$stage" "$partial"' EXIT
mkdir -p "$stage/$NAME/licensing" "$OUT_DIR"
install -m 755 "$BINARY" "$stage/$NAME/$BIN"
cp LICENSE THIRD_PARTY_LICENSES.md "$stage/$NAME/"
[[ -d licensing/rust ]] || die "licensing/rust is missing; the licence notices step should have created it"
cp -R licensing/dependencies.json licensing/rust "$stage/$NAME/licensing/"
# Modes would otherwise follow the builder's umask. Directories and the
# program end up 755 and other files 644 (X keeps only existing execute bits).
chmod -R u=rwX,go=rX "$stage/$NAME"

tar --sort=name --owner=0 --group=0 --numeric-owner \
    --mtime="@$SOURCE_DATE_EPOCH" -C "$stage" -cf - "$NAME" |
    gzip -9n > "$partial"
mv -f "$partial" "$TARBALL"

sha256sum "$TARBALL"
log "Done"

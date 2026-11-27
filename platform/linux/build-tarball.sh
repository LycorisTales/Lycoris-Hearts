#!/usr/bin/env bash
# Builds the Linux release and packs it as a tarball:
#
#   dist/linux/lycoris-tales-linux-x64.tar.gz
#     Lycoris-Tales/LycorisTales
#     Lycoris-Tales/LICENSE, THIRD_PARTY_LICENSES.md, licensing/rust/
#
# Run it from anywhere; it works from the repository root. The Rust toolchain
# and the system libraries must already be installed (install-deps.sh).
#
# MAX_GLIBC  newer versions of glibc break builds for older systems; in particular,
#            some steam decks, so the build fails if the image changes. (2.36)
# OUT_DIR    where the tarball goes                           (<repo>/dist/linux)
set -euo pipefail
cd "$(dirname "${BASH_SOURCE[0]}")/../.."
ROOT="$PWD"

export PATH="${CARGO_HOME:-$HOME/.cargo}/bin:$PATH"
MAX_GLIBC="${MAX_GLIBC:-2.36}"
OUT_DIR="${OUT_DIR:-$ROOT/dist/linux}"
TARGET_DIR="${CARGO_TARGET_DIR:-$ROOT/target}"
NAME="Lycoris-Tales"
BIN="LycorisTales"
TARBALL="$OUT_DIR/lycoris-tales-linux-x64.tar.gz"

log() { printf '==> %s\n' "$*"; }
die() { printf 'error: %s\n' "$*" >&2; exit 1; }

[[ "$(uname -s)" == "Linux" ]] || die "this builds the Linux package; run it on Linux or in the container (test-pipeline.sh)"
[[ "$(uname -m)" == "x86_64" ]] || die "only x86-64 is packaged, this machine is $(uname -m)"

log "Building $BIN"
cargo build --release --locked -p lycoris-app --bin "$BIN"
BINARY="$TARGET_DIR/release/$BIN"
[[ -x "$BINARY" ]] || die "build did not produce $BINARY"

# The notice tool reads every dependency's sources offline.
log "Licence notices"
cargo fetch --locked
python3 tools/license-notices.py --target x86_64-unknown-linux-gnu

# ---- Portability checks -----------------------------------------------------

log "Checking glibc requirement (ceiling $MAX_GLIBC)"
found="$(objdump -T "$BINARY" | grep -o 'GLIBC_[0-9][0-9.]*' | sed 's/^GLIBC_//' | sort -Vu | tail -1)"
[[ -n "$found" ]] || die "found no glibc symbols in $BINARY; is it statically linked?"
echo "binary needs glibc $found"
if [[ "$(printf '%s\n%s\n' "$MAX_GLIBC" "$found" | sort -V | tail -1)" != "$MAX_GLIBC" ]]; then
    die "binary needs glibc $found, above the ceiling $MAX_GLIBC"
fi

log "Shared libraries the binary asks for"
readelf -d "$BINARY" | awk -F'[][]' '/NEEDED/ {print "  " $2}'

# ---- Package ----------------------------------------------------------------

if [[ -z "${SOURCE_DATE_EPOCH:-}" ]]; then
    git config --global --add safe.directory "$ROOT" 2> /dev/null || true
    SOURCE_DATE_EPOCH="$(git log -1 --format=%ct 2> /dev/null || date +%s)"
fi

log "Packaging $TARBALL"
stage="$(mktemp -d)"
trap 'rm -rf "$stage"' EXIT
mkdir -p "$stage/$NAME/licensing" "$OUT_DIR"
install -m 755 "$BINARY" "$stage/$NAME/$BIN"
cp LICENSE THIRD_PARTY_LICENSES.md "$stage/$NAME/"
cp -R licensing/rust "$stage/$NAME/licensing/"

# Sorted entries, fixed owner and times, no gzip timestamp: the same commit
# packs to the same bytes.
tar --sort=name --owner=0 --group=0 --numeric-owner \
    --mtime="@$SOURCE_DATE_EPOCH" -C "$stage" -cf - "$NAME" |
    gzip -9n > "$TARBALL"

sha256sum "$TARBALL"
log "Done"

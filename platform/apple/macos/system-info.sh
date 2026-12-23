# Sourced by the macOS scripts: where builds and logs go, and a log header
# describing this Mac, so a log read on another machine says what produced it.

repo="$(cd "$(dirname "${BASH_SOURCE[0]}")/../../.." && pwd)"
# Builds stay on this Mac's own disk, also when the checkout is a network share.
export CARGO_TARGET_DIR="${CARGO_TARGET_DIR:-$HOME/lycoris-target}"
logs="$HOME/Library/Logs/Lycoris Hearts"
mkdir -p "$logs"

# Both bundle version fields take the numeric part. The game retains the
# full release string, including a possible alpha, beta or rc suffix.
bundle_version() {
  local version="${LYCORIS_RELEASE_VERSION:-}"
  if [ -z "$version" ]; then
    version="$(sed -n 's/^version = "\(.*\)"$/\1/p' "$repo/Cargo.toml" | head -n 1)"
  fi
  echo "${version%%-*}"
}

system_info() {
  echo "commit: $(git -C "$repo" -c safe.directory='*' rev-parse --short HEAD 2>/dev/null || echo unknown)"
  sw_vers
  echo "cpu: $(sysctl -n machdep.cpu.brand_string)"
  echo "memory: $(( $(sysctl -n hw.memsize) / 1073741824 )) GB"
  system_profiler SPDisplaysDataType 2>/dev/null |
    grep -E 'Chipset Model|Total Number of Cores|Metal|Resolution|UI Looks like' || true
  echo "rust: $(rustc --version)"
}

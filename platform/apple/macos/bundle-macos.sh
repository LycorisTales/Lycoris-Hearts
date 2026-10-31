#!/usr/bin/env bash
# Build "Lycoris Tales.app": the release game with its Info.plist and icon,
# ad-hoc signed (Apple Silicon runs nothing unsigned). Started from Finder or
# the Dock, it writes ~/Library/Logs/Lycoris Tales/lycoris-<date_time>.log.
#
#   bash platform/apple/macos/bundle-macos.sh            # ~/lycoris-target/bundle
#   bash platform/apple/macos/bundle-macos.sh --install  # also ~/Applications
set -euo pipefail
source "$(dirname "$0")/system-info.sh"

cd "$repo"
cargo build --release --locked -p lycoris-app --bin lycoris-game

app="$CARGO_TARGET_DIR/bundle/Lycoris Tales.app"
rm -rf "$app"
mkdir -p "$app/Contents/MacOS" "$app/Contents/Resources"
cp "$CARGO_TARGET_DIR/release/lycoris-game" "$app/Contents/MacOS/"
version="$(sed -n 's/^version = "\(.*\)"$/\1/p' Cargo.toml | head -n 1)"
sed "s/@VERSION@/$version/g" platform/apple/macos/Info.plist > "$app/Contents/Info.plist"

work="$(mktemp -d)"
iconset="$work/AppIcon.iconset"
mkdir "$iconset"
for size in 16 32 128 256 512; do
  sips -z "$size" "$size" platform/icons/lycoris-icon-macos.png \
    --out "$iconset/icon_${size}x${size}.png" > /dev/null
  sips -z "$((size * 2))" "$((size * 2))" platform/icons/lycoris-icon-macos.png \
    --out "$iconset/icon_${size}x${size}@2x.png" > /dev/null
done
iconutil -c icns "$iconset" -o "$app/Contents/Resources/AppIcon.icns"
rm -rf "$work"

codesign --force --sign - "$app"
echo "Built: $app"

if [ "${1:-}" = "--install" ]; then
  mkdir -p "$HOME/Applications"
  rm -rf "$HOME/Applications/Lycoris Tales.app"
  cp -R "$app" "$HOME/Applications/"
  echo "Installed: $HOME/Applications/Lycoris Tales.app"
fi

#!/usr/bin/env bash
# Build Lycoris Tales for the iOS Simulator on an Apple Silicon Mac, install it
# on the booted simulator and launch it. Use it to try iPad and iPhone shapes
# (including any new model Xcode ships a simulator for) without the device.
#
#   bash platform/apple/ios/build-sim.sh [path/to/game.iso]
#
# Boot a simulator first: Xcode > Open Developer Tool > Simulator, then
# File > Open Simulator and pick an iPad or iPhone. Or from Terminal:
#   xcrun simctl list devices available
#   xcrun simctl boot "<device name>" && open -a Simulator
# An ISO path copies the game into the app's Documents/Games, where the game
# library finds it; without one, drag the ISO onto the simulator window and
# import it with Add Game. Rotate with Cmd+Left/Right; resize an iPad window
# with Stage Manager or Split View to try Fit to window's shapes.
#
# The simulator draws through the Mac's GPU: use it for layouts and flows,
# and a real device for performance.
set -euo pipefail
source "$(dirname "$0")/../macos/system-info.sh"

if ! xcrun --sdk iphonesimulator --show-sdk-path > /dev/null 2>&1; then
  echo "The iOS Simulator SDK was not found; the active developer folder is $(xcode-select -p)."
  echo "Install Xcode from the App Store, open it once (it offers the iOS"
  echo "Simulator download), then run:"
  echo "  sudo xcode-select --switch /Applications/Xcode.app/Contents/Developer"
  exit 1
fi
if ! xcrun simctl list devices booted | grep -q "(Booted)"; then
  echo "No simulator is booted. Open one in Simulator.app, or:"
  echo "  xcrun simctl list devices available"
  echo "  xcrun simctl boot \"<device name>\" && open -a Simulator"
  exit 1
fi

# Resolve the ISO before changing folder, so a relative path names the file
# it did where the script was started.
iso=""
if [ $# -ge 1 ]; then
  iso="$(cd "$(dirname "$1")" && pwd)/$(basename "$1")"
  if [ ! -f "$iso" ]; then
    echo "No ISO at $1."
    exit 1
  fi
fi

cd "$repo"
rustup target add aarch64-apple-ios-sim > /dev/null
export IPHONEOS_DEPLOYMENT_TARGET=16.0
cargo build --release --locked --target aarch64-apple-ios-sim -p lycoris-app --bin LycorisTales

bundle_id="com.lycoristales.LycorisTales"
work="$(mktemp -d)"
app="$work/Lycoris Tales.app"
mkdir -p "$app"
cp "$CARGO_TARGET_DIR/aarch64-apple-ios-sim/release/LycorisTales" "$app/"
version="$(sed -n 's/^version = "\(.*\)"$/\1/p' Cargo.toml | head -n 1)"
# The device Info.plist, naming the simulator platform instead.
sed -e "s/@VERSION@/$version/g" \
  -e 's#<string>iPhoneOS</string>#<string>iPhoneSimulator</string>#' \
  platform/apple/ios/Info.plist > "$app/Info.plist"
cp platform/apple/ios/icons/*.png "$app/"
printf 'APPL????' > "$app/PkgInfo"
plutil -convert binary1 "$app/Info.plist"
# Simulator apps need no certificate, only an ad-hoc signature.
codesign --force --sign - --timestamp=none "$app" > /dev/null

xcrun simctl terminate booted "$bundle_id" > /dev/null 2>&1 || true
xcrun simctl install booted "$app"
rm -rf "$work"
if [ -n "$iso" ]; then
  data="$(xcrun simctl get_app_container booted "$bundle_id" data)"
  mkdir -p "$data/Documents/Games"
  cp "$iso" "$data/Documents/Games/"
  echo "Copied $(basename "$iso") into the game library."
fi
xcrun simctl launch booted "$bundle_id"
echo "Installed on: $(xcrun simctl list devices booted | grep "(Booted)" | head -n 1 | sed 's/^ *//')"

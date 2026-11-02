#!/usr/bin/env bash
# Build an unsigned "Lycoris Tales.ipa" for iPhone and iPad (iOS 16+). Feather
# signs it with your certificate and installs it; nothing here signs.
#
#   bash platform/apple/ios/build-ipa.sh
#
# The IPA lands in ~/lycoris-target/ipa/ (and the checkout's artifacts/apple/
# when that folder can be written). AirDrop it or copy it through Files to
# the device, then open it in Feather.
set -euo pipefail
source "$(dirname "$0")/../macos/system-info.sh"

# Linking for iOS needs the iPhoneOS SDK, which only the full Xcode app has
# (the Command Line Tools alone build for macOS only).
if ! xcrun --sdk iphoneos --show-sdk-path > /dev/null 2>&1; then
  echo "The iOS SDK was not found; the active developer folder is $(xcode-select -p)."
  echo "Install Xcode from the App Store, open it once, then run:"
  echo "  sudo xcode-select --switch /Applications/Xcode.app/Contents/Developer"
  echo "  sudo xcodebuild -license accept"
  exit 1
fi

cd "$repo"
rustup target add aarch64-apple-ios > /dev/null
export IPHONEOS_DEPLOYMENT_TARGET=16.0
cargo build --release --locked --target aarch64-apple-ios -p lycoris-app --bin lycoris-game

work="$(mktemp -d)"
app="$work/Payload/Lycoris Tales.app"
mkdir -p "$app"
cp "$CARGO_TARGET_DIR/aarch64-apple-ios/release/lycoris-game" "$app/"
version="$(sed -n 's/^version = "\(.*\)"$/\1/p' Cargo.toml | head -n 1)"
sed "s/@VERSION@/$version/g" platform/apple/ios/Info.plist > "$app/Info.plist"
cp platform/apple/ios/icons/*.png "$app/"
printf 'APPL????' > "$app/PkgInfo"

# An asset catalog (Assets.car) is how current iOS prefers its icon; the PNGs
# above remain the fallback when actool is unavailable or refuses.
catalog="$work/Assets.xcassets/AppIcon.appiconset"
mkdir -p "$catalog"
cp platform/icons/lycoris-icon-square.png "$catalog/AppIcon-1024.png"
cat > "$work/Assets.xcassets/Contents.json" << 'JSON'
{ "info" : { "author" : "xcode", "version" : 1 } }
JSON
cat > "$catalog/Contents.json" << 'JSON'
{
  "images" : [
    { "filename" : "AppIcon-1024.png", "idiom" : "universal", "platform" : "ios", "size" : "1024x1024" }
  ],
  "info" : { "author" : "xcode", "version" : 1 }
}
JSON
if xcrun actool "$work/Assets.xcassets" --compile "$app" --platform iphoneos \
  --minimum-deployment-target 16.0 --app-icon AppIcon \
  --target-device iphone --target-device ipad \
  --output-partial-info-plist "$work/partial.plist" > "$work/actool.log" 2>&1; then
  /usr/libexec/PlistBuddy -c "Merge $work/partial.plist" "$app/Info.plist" > /dev/null 2>&1 || true
else
  echo "actool was unavailable or failed; the IPA uses the PNG icons ($work/actool.log)"
fi
plutil -convert binary1 "$app/Info.plist"

out="$CARGO_TARGET_DIR/ipa"
mkdir -p "$out"
rm -f "$out/Lycoris Tales.ipa"
(cd "$work" && zip -qry "$out/Lycoris Tales.ipa" Payload)
rm -rf "$work"
echo "Built: $out/Lycoris Tales.ipa"
if mkdir -p "$repo/artifacts/apple" 2> /dev/null && cp "$out/Lycoris Tales.ipa" "$repo/artifacts/apple/"; then
  echo "Copied to $repo/artifacts/apple"
fi

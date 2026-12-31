#!/bin/bash
# Builds Patchbay.app, signs it with a certificate from your keychain, and packs a disk image.
# Usage: scripts/release.sh ["certificate name or hash"]      SKIP_BUILD=1 signs what is already built.
# Put the name in a file called .signing-identity to use it every time. Without either, the app is
# signed without a certificate, which is enough to run it on this Mac.
set -euo pipefail
cd "$(dirname "$0")/.."
ID="${1:-$(cat .signing-identity 2>/dev/null || echo -)}"
# Spotlight skips folders with this ending, so it lists only the copy in Applications.
APP="target/app.noindex/Patchbay.app"
OUT="target/release/bundle/dmg"

if [ -z "${SKIP_BUILD:-}" ]; then
  node scripts/licences.mjs
  npx tauri build --bundles app --config '{"bundle":{"resources":{"licences.txt":"licences.txt"}}}'
  rm -rf "$APP" && mkdir -p "$(dirname "$APP")"
  mv target/release/bundle/macos/Patchbay.app "$APP"
fi
xattr -cr "$APP"
# macOS may ask for permission to use the certificate. "Always Allow" stops it asking again.
codesign --force --options runtime --timestamp=none --sign "$ID" "$APP"
codesign --verify --strict --deep "$APP"

STAGE="$(mktemp -d)"; trap 'rm -rf "$STAGE"' EXIT
ditto "$APP" "$STAGE/Patchbay.app"
ln -s /Applications "$STAGE/Applications"
mkdir -p "$OUT"
VERSION="$(plutil -extract CFBundleShortVersionString raw "$APP/Contents/Info.plist")"
DMG="$OUT/Patchbay-$VERSION-$(uname -m).dmg"
hdiutil create -quiet -volname Patchbay -srcfolder "$STAGE" -ov -format UDZO "$DMG"
codesign --force --timestamp=none --sign "$ID" "$DMG"

codesign -dvv "$APP" 2>&1 | grep -E "^(Identifier|Authority|CodeDirectory|Signature)" || true
echo "App:   $PWD/$APP"
echo "Image: $PWD/$DMG"

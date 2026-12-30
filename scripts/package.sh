#!/bin/bash
# Makes the files for the Releases page, in target/packages:
#   patchbay-apple-silicon.zip   M1 and newer
#   patchbay-intel.zip           Intel Macs
#   SHA256SUMS                   to check a download against
# One build per chip, because macOS warns about universal apps once their Intel half runs.
# "Update now" expects exactly these names, signed with the same certificate every time.
set -euo pipefail
cd "$(dirname "$0")/.."
ID="${SIGN_ID:-IPS Local Apps}"
OUT="target/packages"

# A release is what is in git.
[ -z "$(git status --porcelain)" ] || { echo "Commit or stash your changes first." >&2; exit 1; }
security find-identity -p codesigning | grep -qF "\"$ID\"" || { echo "There is no certificate called \"$ID\" in the keychain. Set SIGN_ID to use another." >&2; exit 1; }

rm -rf "$OUT" && mkdir -p "$OUT"
# Without this, every error message in the program carries the path of this home folder.
export RUSTFLAGS="--remap-path-prefix=$HOME=/build"
export CFLAGS="-ffile-prefix-map=$HOME=/build" CXXFLAGS="-ffile-prefix-map=$HOME=/build"
node scripts/licences.mjs
for pair in aarch64-apple-darwin:arm64:apple-silicon x86_64-apple-darwin:x86_64:intel; do
  IFS=: read -r target arch name <<< "$pair"
  npx tauri build --target "$target" --bundles app --config '{"bundle":{"resources":{"licences.txt":"licences.txt"}}}'
  app="target/$target/release/bundle/macos/Patchbay.app"
  [ "$(lipo -archs "$app/Contents/MacOS/patchbay")" = "$arch" ] || { echo "$app is not built for $arch" >&2; exit 1; }
  if grep -aqF "$HOME" "$app/Contents/MacOS/patchbay"; then echo "The program contains the path of your home folder." >&2; exit 1; fi
  xattr -cr "$app"
  codesign --force --options runtime --timestamp=none --sign "$ID" "$app"
  codesign --verify --strict --deep "$app"
  # The zip has to hold the app and nothing else, or "Update now" refuses it.
  ditto -c -k --norsrc --keepParent "$app" "$OUT/patchbay-$name.zip"
  # Otherwise Spotlight lists it beside the installed app.
  rm -rf "$app"
done
(cd "$OUT" && shasum -a 256 patchbay-*.zip > SHA256SUMS && cat SHA256SUMS)

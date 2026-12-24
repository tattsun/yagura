#!/bin/sh
# Wrap a built yagura binary into yagura.app (Info.plist, icon and licenses).
# release.yml lists the files it expects in here: a new one goes there too.
# macOS only: uses sips, iconutil and plutil. Signing is left to the caller.
#
#   macos/bundle.sh <binary> <out.app>
set -eu

BIN=$1
APP=$2
ROOT=$(cd "$(dirname "$0")/.." && pwd)
VERSION=$(sed -n 's/^version = "\(.*\)"$/\1/p' "$ROOT/Cargo.toml" | head -n 1)

rm -rf "$APP"
mkdir -p "$APP/Contents/MacOS" "$APP/Contents/Resources"
cp "$BIN" "$APP/Contents/MacOS/yagura"
cp "$ROOT/LICENSE" "$ROOT/THIRD-PARTY-LICENSES.txt" "$APP/Contents/Resources/"

PLIST="$APP/Contents/Info.plist"
cp "$ROOT/macos/Info.plist" "$PLIST"
plutil -replace CFBundleShortVersionString -string "$VERSION" "$PLIST"
plutil -replace CFBundleVersion -string "$VERSION" "$PLIST"
plutil -lint "$PLIST" >/dev/null

TMP=$(mktemp -d)
ICONSET="$TMP/yagura.iconset"
mkdir "$ICONSET"
for s in 16 32 128 256 512; do
    sips -z "$s" "$s" "$ROOT/assets/icon.png" --out "$ICONSET/icon_${s}x${s}.png" >/dev/null
    d=$((s * 2))
    sips -z "$d" "$d" "$ROOT/assets/icon.png" --out "$ICONSET/icon_${s}x${s}@2x.png" >/dev/null
done
iconutil -c icns -o "$APP/Contents/Resources/yagura.icns" "$ICONSET"
rm -rf "$TMP"

echo "$APP ($VERSION)"

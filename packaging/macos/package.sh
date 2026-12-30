#!/usr/bin/env bash
# Usage: package.sh <arm64 binary> <x86-64 binary> <version> <output folder>
set -euo pipefail
arm=$1 intel=$2 version=$3 out=$4
here=$(cd "$(dirname "$0")" && pwd)
work=$(mktemp -d)
app="$work/Shipdeck.app"
mkdir -p "$app/Contents/MacOS" "$app/Contents/Resources" "$work/icon.iconset" "$out"
lipo -create "$arm" "$intel" -output "$app/Contents/MacOS/shipdeck"
sed "s/VERSION/$version/g" "$here/Info.plist" > "$app/Contents/Info.plist"
for size in 16 32 128 256 512; do
  sips -z $size $size "$here/icon.png" --out "$work/icon.iconset/icon_${size}x${size}.png" >/dev/null
  sips -z $((size * 2)) $((size * 2)) "$here/icon.png" --out "$work/icon.iconset/icon_${size}x${size}@2x.png" >/dev/null
done
iconutil -c icns "$work/icon.iconset" -o "$app/Contents/Resources/icon.icns"
codesign --force --sign - "$app"
ditto -c -k --keepParent "$app" "$out/Shipdeck-macos-universal.zip"

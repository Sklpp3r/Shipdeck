#!/usr/bin/env bash
# Usage: package.sh <binary> <output folder>. Needs appimagetool on PATH.
set -euo pipefail
binary=$1 out=$2
here=$(cd "$(dirname "$0")" && pwd)
dir=$(mktemp -d)/Shipdeck.AppDir
mkdir -p "$dir/usr/bin" "$out"
install -m755 "$binary" "$dir/usr/bin/shipdeck"
cp "$here/shipdeck.desktop" "$dir/"
cp "$here/../../ui/icons/logo.svg" "$dir/shipdeck.svg"
ln -s usr/bin/shipdeck "$dir/AppRun"
ARCH=x86_64 appimagetool --no-appstream "$dir" "$out/Shipdeck-linux-x86_64.AppImage"

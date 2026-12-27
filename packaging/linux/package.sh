#!/usr/bin/env bash
# Usage: package.sh <binary> <output folder>. Needs appimagetool on PATH.
set -euo pipefail
binary=$1 out=$2
here=$(cd "$(dirname "$0")" && pwd)
dir=$(mktemp -d)/Samovar.AppDir
mkdir -p "$dir/usr/bin" "$out"
install -m755 "$binary" "$dir/usr/bin/samovar"
cp "$here/samovar.desktop" "$dir/"
cp "$here/../../ui/icons/logo.svg" "$dir/samovar.svg"
ln -s usr/bin/samovar "$dir/AppRun"
ARCH=x86_64 appimagetool --no-appstream "$dir" "$out/Samovar-linux-x86_64.AppImage"

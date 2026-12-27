#!/usr/bin/env bash
# Installs the real SteamCMD and runs a test build up to the sign-in prompt (exit code 4).
# Usage: smoke.sh <program>
set -euo pipefail
program=$(cd "$(dirname "$1")" && pwd)/$(basename "$1")
home=$(mktemp -d)
command -v cygpath >/dev/null && home=$(cygpath -m "$home")
export SAMOVAR_HOME=$home
mkdir -p "$home/config" "$home/Yapı Çıktısı"
echo hello > "$home/Yapı Çıktısı/game.txt"
cat > "$home/config/config.json" <<JSON
{"username":"samovar_smoke_test","games":[{"name":"Çöl Şövalyesi","app_id":"480","depots":[{"id":"481","path":"$home/Yapı Çıktısı"}]}]}
JSON
"$program" install --json
"$program" check "çöl şövalyesi" --json
code=0
"$program" test "Çöl Şövalyesi" --json || code=$?
[ "$code" = 4 ] || { echo "expected exit code 4, got $code"; exit 1; }

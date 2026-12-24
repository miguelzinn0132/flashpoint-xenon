#!/bin/bash
# Gathers what the console needs into build/stage/flashpoint-xenon, to copy whole to its hard disk or a USB drive.
# With PROFILE=1, the debug build that logs where the time goes (tools/build.sh), into build/stage/flashpoint-xenon-profile.
set -euo pipefail
cd "$(dirname "$0")/.."
P=
[ "${PROFILE:-0}" = 0 ] || P=-profile
out=build/stage/flashpoint-xenon$P
rm -rf "$out/licenses"
mkdir -p "$out/licenses" "$out/fonts"
cp "build/xenon$P/flashpoint-xenon.xex" "$out/default.xex"
cp assets/cacert.pem "$out/"
cp assets/fallback.ttf "$out/fonts/"
cp LICENSE "$out/licenses/flashpoint-xenon-gpl-2.0.txt"
cp THIRD_PARTY.md "$out/licenses/"
cp assets/licenses/* "$out/licenses/"
python3 tools/licenses.py "$out/licenses/rust-crates.txt"
cp assets/fallback-LICENSE.txt "$out/licenses/droid-sans-fallback.txt"
cp assets/OFL.txt "$out/licenses/carlito-ofl.txt"
cp third_party/ruffle/LICENSE.md "$out/licenses/ruffle.md"
cp host/miniz/LICENSE "$out/licenses/miniz.txt"
cp third_party/curl-xenon/COPYING "$out/licenses/curl.txt"
cp third_party/mbedtls-xenon/LICENSE "$out/licenses/mbedtls.txt"
long=$(cd "$out" && find . -printf '%f\n' | awk 'length > 42' | wc -l)
[ "$long" = 0 ] || echo "warning: $long names are longer than the console's 42 characters"
du -sh "$out"

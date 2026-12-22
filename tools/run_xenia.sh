#!/bin/bash
# Runs the console build in Xenia Edge for SECONDS_MAX seconds, with the launcher's arguments if any:
#   tools/run_xenia.sh [--play <id>]
# PAD='wait 60;press a' plays the controller, as in run_pc.sh, and PAD_FILE=file one that's made already. It runs in test mode (host/platform_xenon.c): frames land in build/xenia/shots as pictures. A smoke test only:
# Xenia's timings mean nothing for the console.
cd "$(dirname "$0")/.."
XENIA=${XENIA:-xenia_edge}  # the Xenia Edge AppImage, by its path or on PATH
game=$PWD/build/xenia/game run=$PWD/build/xenia
rm -f "$run"/shots/*.ppm
mkdir -p "$run/xdg" "$run/shots" "$game"
rsync -r build/stage/flashpoint-xenon/ "$game/"
[ "${PROFILE:-0}" = 0 ] && P= || P=-profile
cp "build/xenon$P/flashpoint-xenon.xex" "$game/default.xex"
echo "$*" > "$game/test.txt"
touch "$game/dbgprint.txt"
rm -f "$game/pad.txt"
[ -z "${PAD_FILE:-}" ] || cp "$PAD_FILE" "$game/pad.txt"
if [ -n "${PAD:-}" ]; then
	IFS=';' read -ra steps <<< "$PAD"
	python3 tools/pad_script.py "${steps[@]}" > "$game/pad.txt"
fi
Xvfb :97 -screen 0 1280x720x24 > /dev/null 2>&1 &
xvfb=$!
trap 'kill $xvfb 2>/dev/null' EXIT
sleep 1
cd "$run"
env -u WAYLAND_DISPLAY VK_LOADER_DRIVERS_SELECT="*lvp*" DISPLAY=:97 GDK_BACKEND=x11 SDL_VIDEODRIVER=x11 SDL_AUDIODRIVER=dummy \
	XDG_DATA_HOME="$run/xdg" XDG_SESSION_TYPE=x11 timeout -k 3 "${SECONDS_MAX:-55}" "$XENIA" --hid=keyboard --apu=sdl \
	--license_mask=-1 --allow_game_relative_writes=true --writable_code_segments=true --log_level=2 "$game/default.xex" > "$run/xenia.out" 2>&1
echo "xenia: exit $?"
# The AppImage's inner process can outlive it; this path is only ever this script's own.
pkill -9 -f -- "$game/default.xex"
mv "$game"/frame*.ppm "$run/shots/" 2>/dev/null
grep -a DbgPrint "$run/xenia.out" | grep -v NtCreateFile | sed 's/.*(DbgPrint) //' > "$run/game.log"

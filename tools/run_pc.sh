#!/bin/bash
# Runs the PC test build: tools/run_pc.sh <name> [game args...]. Frames go to build/shots/<name>, the log to
# build/shots/<name>/log, and the launcher's files to build/shots/<name>/root. PAD='wait 60;press a' plays the controller.
cd "$(dirname "$0")/.."
name=$1; shift
out=build/shots/$name
mkdir -p "$out/root/fonts"
cp assets/fallback.ttf "$out/root/fonts/"
rm -f "$out"/*.ppm
export FPX_SHOTS=$out FPX_SHOT_EVERY=${FPX_SHOT_EVERY:-60} FPX_FRAMES=${FPX_FRAMES:-1600} RUST_BACKTRACE=1
if [ -n "${PAD:-}" ]; then
	IFS=';' read -ra steps <<< "$PAD"
	python3 tools/pad_script.py "${steps[@]}" > "$out/pad"
	export FPX_PAD=$out/pad
fi
timeout "${SECONDS_MAX:-55}" build/pc/fpx-pc "$out/root" "$@" > "$out/log" 2>&1
echo "$name: exit $?"

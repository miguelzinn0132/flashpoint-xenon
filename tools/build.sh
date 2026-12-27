#!/bin/bash
# Builds the port a step at a time, each step from the one before:
#   tools/build.sh wasm      Ruffle and the launcher to WebAssembly   (build/wasm)
#   tools/build.sh gen       that to C, with w2c2                     (build/gen)
#   tools/build.sh shaders   both platforms' shaders                  (build/shaders-*)
#   tools/build.sh net       both platforms' curl and Mbed TLS        (build/net-*)
#   tools/build.sh pc        the PC test build                        (build/pc/fpx-pc)
#   tools/build.sh xenon     the Xbox 360 build                       (build/xenon/flashpoint-xenon.xex)
# With PROFILE=1, the wasm, gen, pc and xenon steps make a debug build that logs which functions take the time
# (host/profile.c), in folders of their own: build/wasm-profile and so on. Without it nothing of that is built in.
set -euo pipefail
cd "$(dirname "$0")/.."
W2C2=${W2C2:-$HOME/Tools/w2c2}
WABT=${WABT:-$HOME/Tools/wabt/build}
XSDK=${XSDK:-$HOME/Git/xsdk-edge}
XSDK_GCC=${XSDK_GCC:-$HOME/xsdk-edge-gcc}
V4X=${V4X:-$HOME/Git/vulkan4xenon}
JOBS=${JOBS:-5}
P= profile=OFF features=()
[ "${PROFILE:-0}" = 0 ] || P=-profile profile=ON features+=(--features probe)
wasm=build/wasm$P/wasm32-wasip1-threads/release/flashpoint-xenon.wasm

case "${1:-}" in
wasm)
	cd player
	[ $profile = OFF ] || export CARGO_PROFILE_RELEASE_STRIP=none
	cargo +1.100.1 build -j"$JOBS" --release --target-dir "../build/wasm$P" ${features[@]+"${features[@]}"}
	;;
gen)
	rm -rf build/gen$P.new && mkdir -p build/gen$P.new
	cp "$wasm" build/gen$P.new/game.wasm
	[ $profile = OFF ] || "$WABT/wasm-strip" build/gen$P.new/game.wasm
	(cd build/gen$P.new && "$W2C2/build/w2c2/w2c2" -p -m -f 120 -t 4 -d gnu-ld game.wasm game.c && mv game.wasm "../game$P.wasm")
	python3 tools/imports.py build/gen$P.new/game.h build/gen$P.new/game_names.h
	pages=$("$WABT/wasm-objdump" -x -j Import "build/game$P.wasm" | sed -n 's/.*memory\[0\] pages: initial=\([0-9]*\).*/\1/p')
	echo "#define GAME_INITIAL_PAGES $pages" >> build/gen$P.new/game_names.h
	data=$(cd build/gen$P.new && ls *.data)
	symbol=$(grep -ohE 'extern [^;]*Data\b' build/gen$P.new/*.c build/gen$P.new/*.h | grep -oE '\w+Data$' | sort -u | head -1)
	printf '#define GAME_DATA %s\n#define GAME_DATA_FILE "%s"\n' "$symbol" "$PWD/build/gen$P/$data" > build/gen$P.new/data_name.h
	# Its loads and stores of the memory have it at GAME_BASE, and its memory.grow asks the host (host/wasm.c).
	sed -e 's/_unchecked(mem->data,/_unchecked(GAME_BASE,/' \
		-e 's/^    memory->pages = (U32)newPages;$/    { extern int game_memory_grow(U64); if (memory->shared \&\& !game_memory_grow(newSize)) { result = (U32)-1; goto done; } }\n&/' \
		"$W2C2/w2c2/w2c2_base.h" > build/gen$P.new/w2c2_base.h
	[ "$(grep -c 'game_memory_grow(newSize)' build/gen$P.new/w2c2_base.h)" = 1 ] || { echo 'w2c2_base.h has no memory.grow as expected'; exit 1; }
	[ "$(grep -c '_unchecked(GAME_BASE,' build/gen$P.new/w2c2_base.h)" = 2 ] || { echo 'w2c2_base.h is not as host/game_base.h expects'; exit 1; }
	cat host/game_numbers.h >> build/gen$P.new/game.h
	[ $profile = OFF ] || python3 tools/profile.py build/gen$P.new "$wasm"
	# Files that come out the same keep their times, so only what changed compiles again; data_name.h is what
	# the data depends on, so it is always new.
	mkdir -p "build/gen$P"
	rsync -rc --delete build/gen$P.new/ build/gen$P/
	touch build/gen$P/data_name.h
	rm -r build/gen$P.new
	;;
shaders)
	python3 tools/shaders.py shaders/flash.glsl build/shaders-pc
	python3 tools/shaders.py shaders/flash.glsl build/shaders-xenon --v4x "$V4X" --xost "$XSDK/xenos-toolchain"
	;;
net)
	tools/build_net.sh pc & pc=$!
	tools/build_net.sh xenon
	wait $pc
	;;
pc)
	cmake -S host -B build/pc$P -G Ninja -DCMAKE_BUILD_TYPE=Release -DPROFILE=$profile -DW2C2="$W2C2/w2c2" > /dev/null
	ninja -C build/pc$P -j"$JOBS"
	;;
xenon)
	cmake -S host/xenon -B build/xenon$P -G Ninja -DCMAKE_TOOLCHAIN_FILE="$XSDK/cmake/xsdk.cmake" -DXSDK_TOOLCHAIN="$XSDK_GCC" -DW2C2="$W2C2/w2c2" -DV4X="$V4X" \
		-DGAME_OPTIMIZE="${GAME_OPTIMIZE:--O2}" -DHEAP_CHECK="${HEAP_CHECK:-OFF}" -DPROFILE=$profile > /dev/null
	ninja -C build/xenon$P -j"$JOBS"
	;;
*) sed -n '2,10p' "$0"; exit 2 ;;
esac

#!/bin/bash
# Fetches third_party at the versions this was built with, and patches Ruffle and its garbage collector.
set -euo pipefail
cd "$(dirname "$0")/.."
get() { # folder, address, commit
	[ -e "third_party/$1" ] && { echo "third_party/$1 is already there"; return 1; }
	git init -q "third_party/$1"
	git -C "third_party/$1" remote add origin "$2"
	git -C "third_party/$1" fetch -q --depth 1 origin "$3"
	git -C "third_party/$1" checkout -q FETCH_HEAD
}
if get ruffle https://github.com/ruffle-rs/ruffle 2fb92854aeba117f799db562d3abdeca98b8a362; then git -C third_party/ruffle apply "$PWD/patches/ruffle.patch"; fi
if [ -e third_party/gc-arena ]; then echo "third_party/gc-arena is already there"; else
	crate=$(mktemp)
	curl -sSfL -o "$crate" https://static.crates.io/crates/gc-arena/gc-arena-0.7.0.crate
	echo "160a11f93020eea95cb4c59e2eda2e4c6353f75aa4fbb01f2bf8729b2e4d6dd2  $crate" | sha256sum -c --quiet
	mkdir -p third_party/gc-arena
	tar xzf "$crate" --strip-components=1 -C third_party/gc-arena
	rm "$crate"
	patch -s -d third_party/gc-arena -p1 < patches/gc-arena.patch
fi
get curl-xenon https://github.com/xenosworks/curl-xenon a6b70bd06820e1c625f47fe0e592e08c5daaa6b4 || true
if get mbedtls-xenon https://github.com/xenosworks/mbedtls-xenon 591b04adbec4bc5582649601f4407506a610162b; then
	git -C third_party/mbedtls-xenon submodule update --init --depth 1 framework
fi

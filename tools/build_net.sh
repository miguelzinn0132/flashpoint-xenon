#!/bin/bash
# Builds Mbed TLS and curl, from the same sources for both: tools/build_net.sh pc|xenon  (build/net-<which>)
set -euo pipefail
cd "$(dirname "$0")/.."
which=${1:?pc or xenon}
XSDK=${XSDK:-$HOME/Git/xsdk}
out=$PWD/build/net-$which
common=(-G Ninja -DCMAKE_BUILD_TYPE=Release -DCMAKE_INSTALL_PREFIX="$out/prefix" -DCMAKE_INSTALL_LIBDIR=lib)
extra=()
if [ "$which" = xenon ]; then common+=(-DCMAKE_TOOLCHAIN_FILE="$XSDK/cmake/xsdk.cmake" -DCMAKE_C_COMPILER_LAUNCHER="python3;$PWD/tools/cr0_cc.py")
else extra=(-DHTTP_ONLY=ON -DBUILD_SHARED_LIBS=OFF -DBUILD_CURL_EXE=OFF -DCURL_USE_OPENSSL=OFF -DCURL_USE_MBEDTLS=ON -DCURL_USE_LIBPSL=OFF
	-DCURL_USE_LIBSSH2=OFF -DUSE_LIBIDN2=OFF -DUSE_NGHTTP2=OFF -DCURL_ZLIB=OFF -DCURL_BROTLI=OFF -DCURL_ZSTD=OFF -DBUILD_LIBCURL_DOCS=OFF
	-DBUILD_MISC_DOCS=OFF -DENABLE_CURL_MANUAL=OFF -DBUILD_TESTING=OFF
	# curl has to see the configuration Mbed TLS has; the console's build takes it from Mbed TLS's package.
	-DCMAKE_C_FLAGS="-DMBEDTLS_USER_CONFIG_FILE='\"$PWD/host/mbedtls_user_config.h\"'"); fi
cmake -S third_party/mbedtls-xenon -B "$out/mbedtls" "${common[@]}" -DENABLE_TESTING=OFF -DENABLE_PROGRAMS=OFF \
	-DMBEDTLS_USER_CONFIG_FILE="$PWD/host/mbedtls_user_config.h" > /dev/null
ninja -C "$out/mbedtls" -j"${JOBS:-3}" install > /dev/null
cmake -S third_party/curl-xenon -B "$out/curl" "${common[@]}" "${extra[@]}" -DMbedTLS_DIR="$out/prefix/lib/cmake/MbedTLS" > /dev/null
ninja -C "$out/curl" -j"${JOBS:-3}" install > /dev/null
ls -la "$out"/prefix/lib/*.a

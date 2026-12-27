# The Xbox 360 build: tools/build.sh xenon configures it with xsdk's toolchain file.
#   W2C2: the folder with w2c2_base.h; V4X: vulkan4xenon, built.
cmake_minimum_required(VERSION 3.25)
project(flashpoint_xenon C ASM)
if(NOT XSDK)
	message(FATAL_ERROR "Configure with -DCMAKE_TOOLCHAIN_FILE=<xsdk>/cmake/xsdk.cmake")
endif()
get_filename_component(PORT "${CMAKE_CURRENT_SOURCE_DIR}/../.." ABSOLUTE)
set(NET "${PORT}/build/net-xenon/prefix")
option(PROFILE "Log where the game's time goes (host/profile.c), from the C in build/gen-profile" OFF)
set(GAME "${PORT}/build/gen")
if(PROFILE)
	set(GAME "${PORT}/build/gen-profile")
endif()
# Not a cache entry, so a build folder made before can't keep an older amount. More than the console has free beside
# textures: xsdk-edge's swap sends pages to a file beside the .xex when it runs short (host/platform_xenon.c).
set(GAME_MEMORY_MB 512)
set(CMAKE_C_COMPILER_LAUNCHER python3 "${PORT}/tools/cr0_cc.py")
file(GLOB GEN CONFIGURE_DEPENDS "${GAME}/*.c")
string(TIMESTAMP BUILD_TIME "%s" UTC)
string(TIMESTAMP VERSION "%Y-%m-%d %H:%M")
if(PROFILE)
	string(APPEND VERSION " debug")
else()
	string(APPEND VERSION " release")
endif()

# Signed chars and no strict aliasing, as w2c2's C expects; no fused multiply-adds, so floats match the PC's. A counted
# loop keeps its count in CTR, of which 32-bit mode tests half, so there are none.
set(FLAGS -fsigned-char -fno-strict-aliasing -ffp-contract=off -fno-branch-count-reg -ffunction-sections
	-fdata-sections -fno-asynchronous-unwind-tables -fno-unwind-tables)
add_library(game OBJECT ${GEN})
target_compile_options(game PRIVATE ${FLAGS} ${GAME_OPTIMIZE} -std=gnu99 -w "SHELL:-include ${CMAKE_CURRENT_SOURCE_DIR}/rounding.h"
	"SHELL:-include ${PORT}/host/game_base.h")
target_compile_definitions(game PRIVATE WASM_THREADS_PTHREADS)
target_include_directories(game PRIVATE "${GAME}" "${W2C2}")

set(HOST "${PORT}/host")
add_executable(flashpoint-xenon "${HOST}/data.S" "${HOST}/wasm.c" "${HOST}/wasi.c" "${HOST}/gpu.c" "${HOST}/net.c" "${HOST}/imports.c" "${HOST}/unzip.c" "${HOST}/crash.c" "${HOST}/blend.c"
	"${HOST}/platform_xenon.c" "${HOST}/jit.c" "${HOST}/jit_ppc.c" "${HOST}/jit_check.c" "${PORT}/build/shaders-xenon/shaders.c" "${PORT}/build/shaders-xenon/xenos.c")
set_source_files_properties("${HOST}/data.S" PROPERTIES OBJECT_DEPENDS "${GAME}/data_name.h;${PORT}/assets/cacert.pem"
	COMPILE_DEFINITIONS "CERTIFICATES_FILE=\"${PORT}/assets/cacert.pem\"")
set_source_files_properties("${HOST}/platform_xenon.c" PROPERTIES COMPILE_DEFINITIONS "VERSION=\"${VERSION}\"")
set_source_files_properties("${HOST}/net.c" PROPERTIES COMPILE_DEFINITIONS "BUILD_TIME=${BUILD_TIME}")
target_compile_options(flashpoint-xenon PRIVATE $<$<COMPILE_LANGUAGE:C>:-O2 ${FLAGS} -std=gnu17 -Wall -Wno-unused-function>)
target_compile_definitions(flashpoint-xenon PRIVATE WASM_THREADS_PTHREADS CURL_STATICLIB GAME_MEMORY_MB=${GAME_MEMORY_MB})
target_include_directories(flashpoint-xenon PRIVATE "${HOST}" "${GAME}" "${PORT}/build/shaders-xenon" "${W2C2}"
	"${NET}/include" "${V4X}/include" "${V4X}/third_party/vulkan-headers/include")
target_link_libraries(flashpoint-xenon PRIVATE game "${V4X}/build/libvulkan4xenon.a" "${NET}/lib/libcurl.a" "${NET}/lib/libmbedtls.a"
	"${NET}/lib/libmbedx509.a" "${NET}/lib/libmbedcrypto.a" "${NET}/lib/libeverest.a" "${NET}/lib/libp256m.a")
target_link_options(flashpoint-xenon PRIVATE "-Wl,--gc-sections,--wrap=time,-Map,${CMAKE_CURRENT_BINARY_DIR}/flashpoint-xenon.map")
xsdk_add_xex(flashpoint-xenon TITLE_ID 0x46505831 NAME "flashpoint-xenon")
option(HEAP_CHECK "Report writes outside the heap's blocks (host/heap_check.c)" OFF)
if(HEAP_CHECK)
	target_sources(flashpoint-xenon PRIVATE "${HOST}/heap_check.c")
	target_link_options(flashpoint-xenon PRIVATE "-Wl,--wrap=malloc,--wrap=calloc,--wrap=realloc,--wrap=free,--wrap=memalign")
endif()
if(PROFILE)
	target_sources(flashpoint-xenon PRIVATE "${HOST}/profile.c")
	target_compile_definitions(flashpoint-xenon PRIVATE PROFILE)
endif()

// The "fx" imports that go straight to the platform.
#include <pthread.h>

#include "host.h"

// Lines from the game's stderr, which comes in pieces, one for each part of what's printed.
void host_log_text(const char *text, size_t bytes) {
	static pthread_mutex_t lock = PTHREAD_MUTEX_INITIALIZER;
	static char line[480];
	static size_t length;
	pthread_mutex_lock(&lock);
	for (; bytes; bytes--, text++) {
		if (*text != '\n') line[length++] = *text;
		if (*text == '\n' || length == sizeof line - 1) {
			line[length] = 0;
			host_log("%s", line);
			length = 0;
		}
	}
	pthread_mutex_unlock(&lock);
}

#ifdef PROFILE
// For the probe of the debug build (Ruffle's core/src/probe.rs), in whatever unit is quick to read.
#include <time.h>
U64 import_ticks(wasmModuleInstance *i) {
	(void)i;
#ifdef _ARCH_PPC
	return __builtin_ppc_get_timebase();
#else
	struct timespec t;
	clock_gettime(CLOCK_MONOTONIC, &t);
	return (U64)t.tv_sec * 1000000000 + (U64)t.tv_nsec;
#endif
}
#endif

U32 import_running(wasmModuleInstance *i) { (void)i; return platform_running(); }
U32 import_free_mb(wasmModuleInstance *i) { (void)i; return platform_free_mb(0); }
U32 import_swapped_mb(wasmModuleInstance *i) { (void)i; return platform_swapped_mb(); }
U32 import_swap_ready(wasmModuleInstance *i) { (void)i; return platform_swap_ready(); }
U32 import_swap_set(wasmModuleInstance *i, U32 on) { (void)i; return platform_swap_set(on != 0); }
U32 import_swap_bring_back(wasmModuleInstance *i, U32 mb) { (void)i; return platform_swap_bring_back(mb); }
void import_swap_banner(wasmModuleInstance *i, U32 rgba, U32 w, U32 h, U32 x, U32 y) {
	(void)i;
	platform_swap_banner(w && h ? at(rgba) : NULL, w, h, x, y);
}
U32 import_swap_overlay(wasmModuleInstance *i, U32 state, U32 to) { (void)i; return platform_swap_overlay(state, at(to)); }
// The whole 64 KB pages of a block the game set aside: what it gives back.
static bool inside(U32 p, U32 bytes, uint8_t **from, uint8_t **to) {
	uintptr_t a = ((uintptr_t)at(p) + 0xFFFF) & ~(uintptr_t)0xFFFF, b = ((uintptr_t)at(p) + bytes) & ~(uintptr_t)0xFFFF;
	*from = (uint8_t *)a, *to = (uint8_t *)b;
	return b > a;
}
U32 import_release(wasmModuleInstance *i, U32 p, U32 bytes) {
	(void)i;
	uint8_t *a, *b;
	if (!inside(p, bytes, &a, &b)) return 0;
	platform_release(a, b);
	return (U32)(b - a);
}
void import_hold_growth(wasmModuleInstance *i, U32 held) {
	(void)i;
	game_memory_hold(held != 0);
}
U32 import_retake(wasmModuleInstance *i, U32 p, U32 bytes) {
	(void)i;
	uint8_t *a, *b;
	return !inside(p, bytes, &a, &b) || platform_retake(a, b);
}
U32 import_mouse_open(wasmModuleInstance *i) {
	(void)i;
	return platform_mouse_open();
}
U32 import_mouse_read(wasmModuleInstance *i, U32 p) {
	(void)i;
	int32_t state[5];
	const bool any = platform_mouse(state);
	for (int n = 0; n < 5; n++) wr32(p + 4 * n, (uint32_t)state[n]);
	return any;
}
U32 import_key_read(wasmModuleInstance *i, U32 p) {
	(void)i;
	uint32_t key[3];
	if (!platform_key(key)) return 0;
	for (int n = 0; n < 3; n++) wr32(p + 4 * n, key[n]);
	return 1;
}
U32 import_pad_read(wasmModuleInstance *i, U32 index, U32 p) {
	(void)i;
	int32_t state[7];
	bool there = platform_pad(index, state);
	if (!there) return 0;
	for (int n = 0; n < 7; n++) wr32(p + 4 * n, (uint32_t)state[n]);
	return 1;
}
void import_audio_queue(wasmModuleInstance *i, U32 p, U32 frames) {
	(void)i;
	float samples[512];
	if (frames > 256) host_fail("audio_queue: %u frames", frames);
	for (U32 n = 0; n < frames * 2; n++) {
		uint32_t v = rd32(p + 4 * n);
		memcpy(&samples[n], &v, 4);
	}
	platform_audio(samples, frames);
}

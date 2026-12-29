#include <sys/mman.h>
// The PC build, to try the port without a console: draws off screen, with frames written as PPM files and a
// controller played from a script.
//   fpx-pc <root> [args...], with FPX_SHOTS=folder, FPX_SHOT_EVERY=n, FPX_FRAMES=n, FPX_MEMORY_MB=n and
//   FPX_PAD=file: lines of "frame lx ly rx ry lt rt buttons", sticks and triggers from -32767 to 32767, buttons in hex,
//   each held till the next line's frame. FPX_STEADY_POINTER=1 moves the pointer by frames, not time, so a script
//   lands where it aims. FPX_PAD2 to FPX_PAD4, the same for the other controllers.
#include <pthread.h>
#include <stdarg.h>
#include <stdio.h>
#include <stdlib.h>
#include <time.h>
#include <unistd.h>

#include "host.h"

static unsigned frames, last_frame = 0xffffffff, shot_every = 60;
static const char *shots;
// Each controller's.
static struct { unsigned frame; int32_t state[7]; } script[4][2048];
static unsigned script_lines[4];
static double started;

static double now(void) {
	struct timespec t;
	clock_gettime(CLOCK_MONOTONIC, &t);
	return (double)t.tv_sec + (double)t.tv_nsec * 1e-9;
}
void host_log(const char *format, ...) {
	va_list a;
	va_start(a, format);
	char line[512];
	vsnprintf(line, sizeof line, format, a);
	va_end(a);
	crash_note(line);
	fprintf(stderr, "host %7.2f  %s\n", now() - started, line);
}
void host_fail(const char *format, ...) {
	va_list a;
	va_start(a, format);
	char line[512];
	vsnprintf(line, sizeof line, format, a);
	va_end(a);
	if (!crash_first()) abort();
	fprintf(stderr, "host FAILED: %s\n", line);
	crash_write(line);
	abort();
}
void platform_exit(int code) {
	host_log("exit %d after %u frames, %u MB of wasm memory", code, frames, game_memory.pages / 16);
	fflush(NULL);
	_exit(code);
}
bool platform_running(void) { return frames < last_frame; }
bool platform_wants_frame(unsigned frame) {
	if (frame == UINT32_MAX) return shots != NULL;
	frames = frame + 1;
	// As the console's screen does.
	static double due;
	double t = now();
	if (due < t - 0.05) due = t;
	due += 1.0 / 60.0;
	if (due > t) usleep((useconds_t)((due - t) * 1e6));
	return shots && frame % shot_every == 0;
}
void platform_frame(unsigned frame, const uint8_t *p, uint32_t w, uint32_t h) {
	char path[512];
	snprintf(path, sizeof path, "%s/%06u.ppm", shots, frame);
	write_ppm(path, p, w, h);
}
bool platform_pad(unsigned index, int32_t state[7]) {
	if (index > 3 || !script_lines[index]) return false;
	memset(state, 0, 7 * sizeof *state);
	for (unsigned i = 0; i < script_lines[index] && script[index][i].frame <= frames; i++) memcpy(state, script[index][i].state, sizeof script[index][i].state);
	return true;
}
void platform_set_time(int64_t seconds) { host_log("the clock would be set to %lld", (long long)seconds); }
void *platform_memory(uint32_t mb, uint64_t bytes) {
	(void)bytes;
	return calloc(mb, 1 << 20);
}
bool platform_memory_grow(uint64_t bytes) {
	(void)bytes;
	return true;
}
// FPX_FREE_MB: as if there were so many for the textures and the game, which the textures take from, as on the
// console (where the game's memory does too).
uint32_t platform_free_mb(uint32_t textures) {
	(void)textures;
	const char *s = getenv("FPX_FREE_MB");
	uint32_t all = s ? (uint32_t)atoi(s) : 1 << 20, taken = gpu_texture_mb() + (uint32_t)(game_memory.pages / 16);
	return all > taken ? all - taken : 0;
}
void platform_thread_started(unsigned n) {
	char name[16];
	snprintf(name, sizeof name, "wasm %u", n);
	pthread_setname_np(pthread_self(), name);
}
// No device: keeps the mixer to real time, and notes the loudest sample so a test can tell sound was made.
void platform_audio(const float *samples, uint32_t count) {
	static double due;
	static float loudest;
	for (uint32_t i = 0; i < count * 2; i++) {
		float v = samples[i] < 0 ? -samples[i] : samples[i];
		if (v > loudest + 0.1f) host_log("audio: a sample of %.2f", (double)(loudest = v));
	}
	double t = now();
	if (due < t - 0.1) due = t;
	due += count / 48000.0;
	if (due > t) usleep((useconds_t)((due - t) * 1e6));
}

int main(int argc, char **argv) {
	started = now();
	if (argc < 2) return fprintf(stderr, "usage: %s <root> [args...]\n", argv[0]), 2;
	const char *s;
	shots = getenv("FPX_SHOTS");
	if ((s = getenv("FPX_SHOT_EVERY"))) shot_every = (unsigned)atoi(s);
	if ((s = getenv("FPX_FRAMES"))) last_frame = (unsigned)atoi(s);
	static const char *const pads[4] = {"FPX_PAD", "FPX_PAD2", "FPX_PAD3", "FPX_PAD4"};
	for (unsigned n = 0; n < 4; n++) {
		if (!(s = getenv(pads[n]))) continue;
		FILE *f = fopen(s, "r");
		char line[256];
		unsigned *lines = &script_lines[n];
		while (f && fgets(line, sizeof line, f) && *lines < 2048) {
			int32_t *p = script[n][*lines].state;
			if (sscanf(line, "%u %d %d %d %d %d %d %x", &script[n][*lines].frame, p, p + 1, p + 2, p + 3, p + 4, p + 5, (unsigned *)p + 6) == 8)
				++*lines;
		}
		if (f) fclose(f);
	}
	const char *env[8] = {"HOME=/"};  // room for all of the list below
	int n = 1;
	for (const char *const *e = (const char *const[]){"RUST_LOG", "RUST_BACKTRACE", "FPX_STEADY_POINTER", "FPX_UPDATE_REPO", "FPX_UPDATE_VERSION", NULL}; *e; e++)
		if ((s = getenv(*e))) {
			char *both = malloc(strlen(*e) + strlen(s) + 2);
			sprintf(both, "%s=%s", *e, s);
			env[n++] = both;
		}
	static const char *args[64] = {"flashpoint-xenon"};
	for (int i = 2; i < argc && i < 63; i++) args[i - 1] = argv[i];
	wasi_init(argv[1], args, env);
	net_init((s = getenv("FPX_CERTIFICATES")) ? s : "assets/cacert.pem");
	if (!gpu_init()) host_fail("no Vulkan device");
	wasm_run((s = getenv("FPX_MEMORY_MB")) ? (uint32_t)atoi(s) : 512);
	platform_exit(0);
}

// Unreadable too while given back, so a test finds anything that still uses it.
void platform_release(uint8_t *at, uint8_t *end) {
	madvise(at, (size_t)(end - at), MADV_DONTNEED);
	mprotect(at, (size_t)(end - at), PROT_NONE);
}
bool platform_retake(uint8_t *at, uint8_t *end) { return mprotect(at, (size_t)(end - at), PROT_READ | PROT_WRITE) == 0; }
bool platform_make_room(uint32_t bytes) { (void)bytes; return false; }
void platform_kernel_uses(const void *at, uint32_t bytes) { (void)at, (void)bytes; }
void platform_kernel_done(const void *at, uint32_t bytes) { (void)at, (void)bytes; }
uint32_t platform_swapped_mb(void) { return 0; }
bool platform_swap_ready(void) { return false; }
bool platform_swap_set(bool on) { (void)on; return false; }
uint32_t platform_swap_bring_back(uint32_t mb) { (void)mb; return 0; }
void platform_swap_banner(const uint8_t *rgba, uint32_t w, uint32_t h, uint32_t x, uint32_t y) {
	(void)rgba, (void)w, (void)h, (void)x, (void)y;
}
bool platform_swap_overlay(uint32_t state, uint8_t *to) { (void)state, (void)to; return false; }
bool platform_key(uint32_t key[3]) { (void)key; return false; }
bool platform_mouse_open(void) { return false; }
bool platform_mouse(int32_t state[5]) { memset(state, 0, 5 * sizeof *state); return false; }

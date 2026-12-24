// The Xbox 360's side: the log, controllers, sound and where each thread runs. Files are below game:, beside the .xex.
#include <pthread.h>
#include <stdarg.h>
#include <stdio.h>
#include <stdlib.h>
#include <time.h>
#include <xsdk/audio.h>
#include <xsdk/kernel.h>
#include <xsdk/log.h>
#include <xsdk/net.h>
#include <xsdk/thread.h>

#include "host.h"
#include "jit.h"
#define ROUNDING_TEST
#include "xenon/rounding.h"

// XAM's sockets buffer 16 KB each way unless a title asks for more, 63 at most: downloads went at half the speed
// (xsdk's docs/GUIDE.md, "Downloading"). The browser's pictures come over a few connections a thread.
const XsdkNetworkLimits xsdk_network_limits = {.stream_sockets = 64, .datagram_sockets = 0, .receive_kb = 63, .send_kb = 63};

enum { WASM_MB = GAME_MEMORY_MB };
// With a test.txt beside the .xex, its words are the game's arguments, and the game draws off screen, saving some
// frames as pictures.
static bool testing;
// A test's controller, from pad.txt as tools/pad_script.py writes it: each line holds till the next one's frame.
static struct { unsigned frame; int32_t state[7]; } script[2048];
static unsigned script_lines, frames;
static void read_script(void) {
	FILE *f = fopen("pad.txt", "r");
	char line[128];
	while (f && script_lines < 2048 && fgets(line, sizeof line, f)) {
		long v[8];
		char *at = line;
		for (int n = 0; n < 8; n++) v[n] = strtol(at, &at, n == 7 ? 16 : 10);
		script[script_lines].frame = (unsigned)v[0];
		for (int n = 0; n < 7; n++) script[script_lines].state[n] = (int32_t)v[n + 1];
		script_lines++;
	}
	if (f) fclose(f);
}

// A line takes the disk some 20 ms, which the game would stand still for, so a thread of its own writes them.
static struct {
	pthread_mutex_t lock;
	pthread_cond_t more;
	char lines[64][512];
	unsigned first, count;
	bool started;
} later = {.lock = PTHREAD_MUTEX_INITIALIZER, .more = PTHREAD_COND_INITIALIZER};

static void *write_lines(void *unused) {
	(void)unused;
	static char line[512];
	platform_thread_started(1);
	pthread_mutex_lock(&later.lock);
	for (;;) {
		while (!later.count) pthread_cond_wait(&later.more, &later.lock);
		memcpy(line, later.lines[later.first], sizeof line);
		later.first = (later.first + 1) % 64, later.count--;
		pthread_mutex_unlock(&later.lock);
		xsdk_log_write("%s", line);
		pthread_mutex_lock(&later.lock);
	}
	return NULL;
}
// False before the thread is there, or if it has fallen far behind.
static bool write_later(const char *line) {
	pthread_mutex_lock(&later.lock);
	bool room = later.started && later.count < 64;
	if (room) {
		strcpy(later.lines[(later.first + later.count++) % 64], line);
		pthread_cond_signal(&later.more);
	}
	pthread_mutex_unlock(&later.lock);
	return room;
}
// What's left is written here, as the title is ending, and so is all that follows.
static void write_now(void) {
	pthread_mutex_lock(&later.lock);
	later.started = false;
	for (; later.count; later.count--, later.first = (later.first + 1) % 64) xsdk_log_write("%s", later.lines[later.first]);
	pthread_mutex_unlock(&later.lock);
}

void host_log(const char *format, ...) {
	va_list a;
	va_start(a, format);
	char line[512];
	vsnprintf(line, sizeof line, format, a);
	va_end(a);
	crash_note(line);
	if (!write_later(line)) xsdk_log_write("%s", line);
}
uint32_t platform_free_mb(uint32_t textures) {
	(void)textures;
	MM_QUERY_STATISTICS_RESULT s = {.size = sizeof s};
	return NT_SUCCESS(MmQueryStatistics(&s)) ? (uint32_t)(s.title.available_pages >> 8) : 0;
}
static void log_memory(const char *when) {
	MM_QUERY_STATISTICS_RESULT s = {.size = sizeof s};
	if (NT_SUCCESS(MmQueryStatistics(&s)))
		host_log("%s: %u MB free of %u", when, (unsigned)(s.title.available_pages >> 8), (unsigned)(s.total_physical_pages >> 8));
}
void host_fail(const char *format, ...) {
	va_list a;
	va_start(a, format);
	char line[512];
	vsnprintf(line, sizeof line, format, a);
	va_end(a);
	write_now();
	xsdk_log_write("FAILED: %s", line);
	log_memory("then");
	crash_write(line);
	abort();
}
void platform_exit(int code) {
	gpu_finish();
	write_now();
	host_log("the game ended with %d; %u MB of its memory used", code, (unsigned)(game_memory.pages / 16));
	exit(code);
}
// The game's memory is one block of 64 KB pages, as the game reaches all over it and the CPU has few entries for small
// ones. Its room is set aside at the start, and pages are taken as it grows: what it doesn't use is there for textures.
static uint8_t *memory_base;
static uint32_t memory_committed;
enum { MEMORY_STEP = 1 << 20, LEFT_MB = 24 };
static bool commit(uint32_t bytes) {
	if (bytes <= memory_committed) return true;
	void *at = memory_base + memory_committed;
	uint32_t more = (bytes - memory_committed + MEMORY_STEP - 1) & ~(uint32_t)(MEMORY_STEP - 1);
	NTSTATUS status = NtAllocateVirtualMemory(&at, &more, MEM_COMMIT | MEM_LARGE_PAGES, PAGE_READWRITE, 0);
	if (!NT_SUCCESS(status)) {
		host_log("game's memory: %u MB more: %08X", (unsigned)(more >> 20), (unsigned)status);
		return false;
	}
	memory_committed += more;
	return true;
}
void *platform_memory(uint32_t mb, uint64_t bytes) {
	void *base = NULL;
	uint32_t room = mb << 20;
	NTSTATUS status = NtAllocateVirtualMemory(&base, &room, MEM_RESERVE | MEM_LARGE_PAGES, PAGE_READWRITE, 0);
	if (NT_SUCCESS(status)) {
		memory_base = base;
		if (commit((uint32_t)bytes)) {
			log_memory("after the game's memory");
			return base;
		}
		room = 0;
		NtFreeVirtualMemory(&base, &room, MEM_RELEASE, 0);
	}
	// All of it at once, then.
	host_log("%u MB for the game, as it grows: %08X", (unsigned)mb, (unsigned)status);
	base = NULL, room = mb << 20;
	status = NtAllocateVirtualMemory(&base, &room, MEM_RESERVE | MEM_COMMIT | MEM_LARGE_PAGES, PAGE_READWRITE, 0);
	if (!NT_SUCCESS(status)) host_log("%u MB for the game: %08X", (unsigned)mb, (unsigned)status);
	memory_base = NULL;
	log_memory("after the game's memory");
	return NT_SUCCESS(status) ? base : NULL;
}
bool platform_memory_grow(uint64_t bytes) {
	if (!memory_base) return true;
	// Textures, threads and sound need some, or the console stops.
	if (bytes > memory_committed && platform_free_mb(0) < LEFT_MB + (uint32_t)((bytes - memory_committed) >> 20)) {
		host_log("game's memory: no room to grow to %u MB", (unsigned)(bytes >> 20));
		return false;
	}
	return commit((uint32_t)bytes);
}
// Newlib's time() doesn't reach the console's clock, so Mbed TLS and curl are linked to this one (--wrap=time).
static int64_t clock_offset;
time_t __wrap_time(time_t *out) {
	struct timespec t = {0};
	clock_gettime(CLOCK_REALTIME, &t);
	time_t now = (time_t)(t.tv_sec + clock_offset);
	if (out) *out = now;
	return now;
}
void platform_set_time(int64_t seconds) {
	struct timespec t = {0};
	clock_gettime(CLOCK_REALTIME, &t);
	clock_offset = seconds - t.tv_sec;
}
bool platform_running(void) { return true; }
bool platform_wants_frame(unsigned frame) {
	if (frame != UINT32_MAX) frames = frame;
	if (frame != UINT32_MAX && frame % 600 == 0) log_memory("memory");
	return testing && (frame == UINT32_MAX || frame % (script_lines ? 50 : 200) == (script_lines ? 0 : 100));
}
void platform_frame(unsigned frame, const uint8_t *p, uint32_t w, uint32_t h) {
	char path[32];
	snprintf(path, sizeof path, "frame%06u.ppm", frame);
	write_ppm(path, p, w, h);
}

// The sticks and buttons as SDL numbers them.
bool platform_pad(unsigned index, int32_t state[7]) {
	if (script_lines) {
		memset(state, 0, 7 * sizeof *state);
		for (unsigned i = 0; i < script_lines && script[i].frame <= frames; i++) memcpy(state, script[i].state, sizeof script[i].state);
		static unsigned said;
		if (index == 0 && frames >= said) said = frames + 100, host_log("pad at frame %u: %d %d %d %d %x", frames, (int)state[0], (int)state[1], (int)state[2], (int)state[3], (unsigned)state[6]);
		return index == 0;
	}
	// Asking after an empty port is slow, so it's asked once a second.
	static uint64_t next[4];
	struct timespec t;
	clock_gettime(CLOCK_MONOTONIC, &t);
	uint64_t now = (uint64_t)t.tv_sec * 1000 + (uint64_t)t.tv_nsec / 1000000;
	if (index > 3 || now < next[index]) return false;
	INPUT_STATE in;
	if (XamInputGetState(index, 1, &in)) {
		next[index] = now + 1000;
		return false;
	}
	next[index] = 0;
	static const uint16_t buttons[15] = {INPUT_GAMEPAD_A, INPUT_GAMEPAD_B, INPUT_GAMEPAD_X, INPUT_GAMEPAD_Y, INPUT_GAMEPAD_BACK,
		INPUT_GAMEPAD_GUIDE, INPUT_GAMEPAD_START, INPUT_GAMEPAD_LEFT_THUMB, INPUT_GAMEPAD_RIGHT_THUMB, INPUT_GAMEPAD_LEFT_SHOULDER,
		INPUT_GAMEPAD_RIGHT_SHOULDER, INPUT_GAMEPAD_DPAD_UP, INPUT_GAMEPAD_DPAD_DOWN, INPUT_GAMEPAD_DPAD_LEFT, INPUT_GAMEPAD_DPAD_RIGHT};
	const INPUT_GAMEPAD *g = &in.gamepad;
	state[0] = g->thumb_lx;
	state[1] = -1 - g->thumb_ly; // down is positive
	state[2] = g->thumb_rx;
	state[3] = -1 - g->thumb_ry;
	state[4] = g->left_trigger * 32767 / 255;
	state[5] = g->right_trigger * 32767 / 255;
	state[6] = 0;
	for (int i = 0; i < 15; i++)
		if (g->buttons & buttons[i]) state[6] |= 1 << i;
	return true;
}

void platform_audio(const float *stereo, uint32_t frames) {
	static bool open, failed;
	if (!open && !failed) {
		NTSTATUS status = xsdk_audio_open(0);
		if (!NT_SUCCESS(status)) host_log("no sound: %08X", (unsigned)status), failed = true;
		open = !failed;
	}
	float *out;
	if (!open || frames != XSDK_AUDIO_FRAME_SAMPLES || !NT_SUCCESS(xsdk_audio_next_frame(1000, &out))) {
		xsdk_thread_sleep(5);
		return;
	}
	memset(out, 0, XSDK_AUDIO_FRAME_FLOATS * sizeof *out);
	for (uint32_t i = 0; i < frames; i++) {
		out[XSDK_AUDIO_FRONT_LEFT * XSDK_AUDIO_FRAME_SAMPLES + i] = stereo[2 * i];
		out[XSDK_AUDIO_FRONT_RIGHT * XSDK_AUDIO_FRAME_SAMPLES + i] = stereo[2 * i + 1];
	}
	xsdk_audio_queue_frame();
}

// The frame's thread has the first core to itself but for what rarely runs; the rest take turns on the others.
void platform_thread_started(unsigned n) {
	static const uint8_t places[] = {2, 4, 3, 5};
	xsdk_thread_move(places[n % sizeof places]);
}

static void *play(void *unused) {
	(void)unused;
	net_init("cacert.pem");
	if (!gpu_init()) host_fail("no GPU");
	log_memory("after the GPU's set-up");
	wasm_run(WASM_MB);
	platform_exit(0);
}

// rounding.h's against Newlib's, bit for bit, and how long each takes.
static void check_rounding(void) {
	static double (*const slow[4])(double) = {nearbyint, trunc, floor, ceil};
	static const double edges[] = {0, 0.25, 0.5, 0.75, 1, 1.5, 2.5, 3.5, 1e-300, 8388607.5, 8388608, 2147483647.5, 2147483648.0, 4294967295.5,
		4503599627370495.5, 4503599627370496.0, 9007199254740993.0, 9.3e18, 1e300, INFINITY};
	unsigned wrong = 0, checked = 0;
	uint64_t seed = 88172645463325252ull;
	for (unsigned n = 0; n < 200000; n++) {
		seed ^= seed << 13, seed ^= seed >> 7, seed ^= seed << 17;
		double x;
		if (n < 2 * sizeof edges / sizeof *edges) x = n & 1 ? -edges[n / 2] : edges[n / 2];
		else if (n & 1) x = (double)(int64_t)seed / (double)(1ull << (seed >> 7 & 63));
		else memcpy(&x, &seed, sizeof x);
		if (x != x) continue;
		const double fast[4] = {fast_nearbyint(x), fast_trunc(x), fast_floor(x), fast_ceil(x)};
		for (int k = 0; k < 4; k++, checked++) {
			double want = slow[k](x);
			if (memcmp(&want, &fast[k], sizeof want) && wrong++ < 8) host_log("rounding %d of %a: %a, not %a", k, x, fast[k], want);
		}
	}
	host_log("rounding: %u wrong of %u", wrong, checked);
}

int main(void) {
	host_log("flashpoint-xenon, built " VERSION);
	log_memory("start");
	static const char *args[32] = {"flashpoint-xenon"};
	static char words[512];
	FILE *f = fopen("test.txt", "r");
	if (f) {
		testing = true;
		check_rounding();
		host_log("blending: %u wrong", check_blend());
		read_script();
		words[fread(words, 1, sizeof words - 1, f)] = 0;
		fclose(f);
		// Xenia runs what was at an address before, so there a game needs the room to itself.
		if (!strstr(words, "--play")) check_jit(0x9e3779b9);
		int n = 1;
		char *rest;
		for (char *w = strtok_r(words, " \r\n", &rest); w && n < 31; w = strtok_r(NULL, " \r\n", &rest)) args[n++] = w;
	}
	static const char *env[4] = {"HOME=/", "RUST_BACKTRACE=1"};
	if (testing) env[2] = "FPX_STEADY_POINTER=1"; // a script's
	wasi_init(".", args, env);
	// The main thread's stack is 1 MB, short for ActionScript's deepest calls in translated code.
	pthread_attr_t attributes;
	pthread_attr_init(&attributes);
	pthread_attr_setstacksize(&attributes, 8 << 20);
	pthread_t writer;
	later.started = !pthread_create(&writer, NULL, write_lines, NULL);
	pthread_t game;
	int error = pthread_create(&game, &attributes, play, NULL);
	if (error) host_fail("the game's thread: %s", strerror(error));
	pthread_join(game, NULL);
	return 0;
}

// A game's memory stays the game's after it, as the allocator only grows it: the launcher gives back what it frees
// (player/src/alloc.rs), so the next game's textures have it.
void platform_release(uint8_t *at, uint8_t *end) {
	if (!memory_base) return;
	void *base = at;
	uint32_t size = (uint32_t)(end - at);
	NTSTATUS status = NtFreeVirtualMemory(&base, &size, MEM_DECOMMIT, 0);
	if (!NT_SUCCESS(status)) host_log("game's memory: %u MB not given back: %08X", (unsigned)((end - at) >> 20), (unsigned)status);
}
bool platform_retake(uint8_t *at, uint8_t *end) {
	if (!memory_base) return true;
	uint32_t size = (uint32_t)(end - at);
	if (platform_free_mb(0) < LEFT_MB + (size >> 20)) {
		host_log("game's memory: no room to take back %u MB", (unsigned)(size >> 20));
		return false;
	}
	void *base = at;
	NTSTATUS status = NtAllocateVirtualMemory(&base, &size, MEM_COMMIT | MEM_LARGE_PAGES, PAGE_READWRITE, 0);
	if (!NT_SUCCESS(status)) host_log("game's memory: %u MB not taken back: %08X", (unsigned)(size >> 20), (unsigned)status);
	return NT_SUCCESS(status);
}

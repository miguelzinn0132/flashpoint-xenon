// A build with PROFILE=1 only: which of the game's functions the main thread is in, looked at a thousand times a second
// from another, and logged every ten seconds: for all frames, and by themselves for those that took over SLOW ms.
// tools/profile.py has them say it.
#include <pthread.h>
#include <time.h>

#include "host.h"
#include "profile_names.h"

enum { FUNCTIONS = sizeof profile_names / sizeof *profile_names, SHOWN = 40, SLOW = 25, IN_FRAME = 1024 };
static uint32_t counts[FUNCTIONS], slow[FUNCTIONS];

static void show(const char *what, uint32_t *of, uint32_t all, uint32_t frames, uint32_t ms) {
	host_log("%s of %u looks, %u frames, %u ms:", what, (unsigned)all, (unsigned)frames, (unsigned)ms);
	for (int n = 0; n < SHOWN && all; n++) {
		uint32_t most = 0;
		for (uint32_t f = 1; f < FUNCTIONS; f++) if (of[f] > of[most]) most = f;
		if (!of[most]) break;
		host_log("%s %5.1f%% %s", what, 100.0 * of[most] / all, profile_names[most] ? profile_names[most] : "?");
		of[most] = 0;
	}
	memset(of, 0, FUNCTIONS * sizeof *of);
}

static uint32_t ms_between(struct timespec a, struct timespec b) {
	return (uint32_t)((b.tv_sec - a.tv_sec) * 1000 + (b.tv_nsec - a.tv_nsec) / 1000000);
}

static void *watch(void *p) {
	const wasmModuleInstance *game = p;
	static uint32_t in_frame[IN_FRAME];
	platform_thread_started(1);
	uint32_t frame = gpu_frames(), looks = 0;
	struct timespec began;
	clock_gettime(CLOCK_MONOTONIC, &began);
	for (;;) {
		struct timespec from = began, now;
		uint32_t all = 0, frames = 0, slow_all = 0, slow_frames = 0, slow_ms = 0;
		do {
			nanosleep(&(struct timespec){.tv_nsec = 1000000}, NULL);
			uint32_t f = game->profiled;
			if (f < FUNCTIONS) {
				counts[f]++, all++;
				if (looks < IN_FRAME) in_frame[looks++] = f;
			}
			clock_gettime(CLOCK_MONOTONIC, &now);
			if (gpu_frames() == frame) continue;
			uint32_t took = ms_between(began, now);
			frame = gpu_frames(), frames++;
			if (took > SLOW) {
				for (uint32_t n = 0; n < looks; n++) slow[in_frame[n]]++;
				slow_all += looks, slow_frames++, slow_ms += took;
			}
			looks = 0, began = now;
		} while (now.tv_sec - from.tv_sec < 10);
		show("PROFILE", counts, all, frames, ms_between(from, now));
		show("SLOW", slow, slow_all, slow_frames, slow_ms);
	}
	return NULL;
}

void profile_start(const wasmModuleInstance *game) {
	pthread_t thread;
	if (pthread_create(&thread, NULL, watch, (void *)game)) host_log("PROFILE: no thread");
}

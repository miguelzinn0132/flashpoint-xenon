// The log's last part, kept in memory and written to crash.txt beside the program when it fails, for the launcher to
// offer to send at its next start (player/src/crash.rs). The log itself can't be read then: on the console xsdk opens
// it anew before main, and on the PC it's the terminal.
#include <pthread.h>
#include <stdbool.h>
#include <stdio.h>
#include <string.h>

#include "host.h"

enum { KEPT = 64 << 10 };
static char kept[KEPT];
static size_t next;
static bool wrapped;
static pthread_mutex_t lock = PTHREAD_MUTEX_INITIALIZER;

static void put(const char *text, size_t bytes) {
	for (; bytes; bytes--) {
		kept[next++] = *text++;
		if (next == KEPT) next = 0, wrapped = true;
	}
}
void crash_note(const char *line) {
	pthread_mutex_lock(&lock);
	put(line, strlen(line));
	put("\n", 1);
	pthread_mutex_unlock(&lock);
}
void crash_write(const char *reason) {
	// A failure while a line was being kept mustn't wait for itself.
	const bool locked = pthread_mutex_trylock(&lock) == 0;
	char path[600];
	snprintf(path, sizeof path, "%s/crash.txt", wasi_root());
	FILE *f = fopen(path, "wb");
	if (f) {
		fprintf(f, "reason: %s\n---\n", reason);
		if (wrapped) {
			// From the first whole line.
			const char *start = memchr(kept + next, '\n', KEPT - next);
			if (start) fwrite(start + 1, 1, (size_t)(kept + KEPT - start - 1), f);
		}
		fwrite(kept, 1, next, f);
		fclose(f);
	}
	if (locked) pthread_mutex_unlock(&lock);
}

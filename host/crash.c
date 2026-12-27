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
// The last line kept, and how many times more it came: a line said over and over (the game's memory not growing, in
// a report) is kept once, where it would push all else out.
static char last[512];
static unsigned repeats;
// The game being played, its "playing: " line from player/src/main.rs, kept apart for the same reason; empty in the
// launcher.
static char playing[512];

static void put(const char *text, size_t bytes) {
	for (; bytes; bytes--) {
		kept[next++] = *text++;
		if (next == KEPT) next = 0, wrapped = true;
	}
}
static void put_repeats(void) {
	if (!repeats) return;
	char note[64];
	put(note, (size_t)snprintf(note, sizeof note, "(the line before, %u more times)\n", repeats));
	repeats = 0;
}
void crash_note(const char *line) {
	pthread_mutex_lock(&lock);
	if (!strcmp(line, last)) {
		repeats++;
	} else {
		put_repeats();
		put(line, strlen(line));
		put("\n", 1);
		snprintf(last, sizeof last, "%s", line);
		if (strstr(line, "playing: ")) snprintf(playing, sizeof playing, "%s", line);
		if (strstr(line, "after the game: ")) playing[0] = 0;
	}
	pthread_mutex_unlock(&lock);
}
// Only the first failure ends the program. Another thread failing as it ends waits here for good: two exits at once
// locked the console up on a static screen (Bloons TD 5, out of memory on two threads), where one goes back to the
// dashboard. The thread failing again while it fails gets false, and ends at once.
static int failing;
static __thread bool failing_here;
bool crash_first(void) {
	if (!__atomic_exchange_n(&failing, 1, __ATOMIC_ACQ_REL)) return failing_here = true;
	if (failing_here) return false;
	static pthread_mutex_t waiting = PTHREAD_MUTEX_INITIALIZER;
	static pthread_cond_t never = PTHREAD_COND_INITIALIZER;
	pthread_mutex_lock(&waiting);
	for (;;) pthread_cond_wait(&never, &waiting);
}
void crash_write(const char *reason) {
	// A failure while a line was being kept mustn't wait for itself.
	const bool locked = pthread_mutex_trylock(&lock) == 0;
	char path[600];
	snprintf(path, sizeof path, "%s/crash.txt", wasi_root());
	FILE *f = fopen(path, "wb");
	if (f) {
		fprintf(f, "reason: %s\n---\n", reason);
		// First, as the part kept may have lost it; the launcher takes the last such line.
		if (playing[0]) fprintf(f, "%s\n", playing);
		if (wrapped) {
			// From the first whole line.
			const char *start = memchr(kept + next, '\n', KEPT - next);
			if (start) fwrite(start + 1, 1, (size_t)(kept + KEPT - start - 1), f);
		}
		fwrite(kept, 1, next, f);
		if (repeats) fprintf(f, "(the line before, %u more times)\n", repeats);
		fclose(f);
	}
	if (locked) pthread_mutex_unlock(&lock);
}

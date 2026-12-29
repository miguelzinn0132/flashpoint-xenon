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

// The swap's lines (xsdk_swap_on_line), kept apart: they're said from fault handlers, which may run on a thread
// holding `lock`, and the rest would push them out. The first SWAP_FIRST, and the last ones after.
enum { SWAP_LINES = 24, SWAP_FIRST = 8, SWAP_LINE = 200 };
static char swap_lines[SWAP_LINES][SWAP_LINE];
static unsigned swap_said;
void crash_swap_line(const char *line) {
	const unsigned n = __atomic_fetch_add(&swap_said, 1, __ATOMIC_ACQ_REL);
	const unsigned at = n < SWAP_FIRST ? n : SWAP_FIRST + (n - SWAP_FIRST) % (SWAP_LINES - SWAP_FIRST);
	snprintf(swap_lines[at], SWAP_LINE, "%s", line);
}
static void write_swap_lines(FILE *f) {
	const unsigned n = __atomic_load_n(&swap_said, __ATOMIC_ACQUIRE);
	if (!n) return;
	fprintf(f, "---\nthe swap's lines, %u in all:\n", n);
	for (unsigned i = 0; i < n && i < SWAP_FIRST; i++) fprintf(f, "%s\n", swap_lines[i]);
	if (n <= SWAP_FIRST) return;
	const unsigned later = n - SWAP_FIRST, ring = SWAP_LINES - SWAP_FIRST, shown = later < ring ? later : ring;
	if (later > ring) fprintf(f, "(%u more)\n", later - ring);
	for (unsigned i = later - shown; i < later; i++) fprintf(f, "%s\n", swap_lines[SWAP_FIRST + i % ring]);
}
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
bool crash_claim(void) {
	return !__atomic_exchange_n(&failing, 1, __ATOMIC_ACQ_REL);
}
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
		write_swap_lines(f);
		fclose(f);
	}
	if (locked) pthread_mutex_unlock(&lock);
}

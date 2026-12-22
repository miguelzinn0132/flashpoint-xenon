// Finds writes past a block's end or after its free, when configured with -DHEAP_CHECK=ON: the linker's --wrap puts these
// in place of malloc and its kin. Blocks end in a guard; freed ones are filled and kept a while, then looked at.
#include <malloc.h>
#include <pthread.h>
#include <stdint.h>
#include <stdlib.h>
#include <string.h>

#include "host.h"

void *__real_malloc(size_t);
void __real_free(void *);
void *__real_memalign(size_t, size_t);

typedef struct { uint32_t magic, size, by, freed_by, ahead, pad[3]; } Head;
enum { LIVE = 0x4C495645, FREED = 0x46524545, GUARD = 32, KEPT = 1024, BIGGEST_KEPT = 65536 };
static void *kept[KEPT];
static unsigned next_kept;
static pthread_mutex_t lock = PTHREAD_MUTEX_INITIALIZER;

static void report(const char *what, const Head *h, unsigned offset) {
	const uint32_t *w = (const uint32_t *)(h + 1) + offset / 4;
	host_log("HEAP: %s at %p + %u of %u, allocated by %08X, freed by %08X; now %08X %08X %08X %08X", what, (const void *)(h + 1), offset,
		(unsigned)h->size, (unsigned)h->by, (unsigned)h->freed_by, (unsigned)w[0], (unsigned)w[1], (unsigned)w[2], (unsigned)w[3]);
}
static bool check(const Head *h) {
	const uint8_t *p = (const uint8_t *)(h + 1);
	for (unsigned i = 0; i < GUARD; i++)
		if (p[h->size + i] != 0xFD) return report("a write past the end", h, (h->size + i) & ~3u), false;
	if (h->magic == FREED)
		for (unsigned i = 0; i < h->size; i++)
			if (p[i] != 0xDD) return report("a write after free", h, i & ~3u), false;
	return true;
}
static void *allocate(size_t align, size_t n, uint32_t by) {
	size_t ahead = align > sizeof(Head) ? align : sizeof(Head);
	uint8_t *raw = align > 16 ? __real_memalign(align, n + ahead + GUARD) : __real_malloc(n + ahead + GUARD);
	if (!raw) return NULL;
	Head *h = (Head *)(raw + ahead) - 1;
	*h = (Head){.magic = LIVE, .size = (uint32_t)n, .by = by, .ahead = (uint32_t)ahead};
	memset((uint8_t *)(h + 1) + n, 0xFD, GUARD);
	return h + 1;
}
#define CALLER ((uint32_t)(uintptr_t)__builtin_return_address(0))
void *__wrap_malloc(size_t n) { return allocate(16, n, CALLER); }
void *__wrap_memalign(size_t align, size_t n) { return allocate(align, n, CALLER); }
void *__wrap_calloc(size_t a, size_t b) {
	if (b && a > SIZE_MAX / b) return NULL;
	void *p = allocate(16, a * b, CALLER);
	return p ? memset(p, 0, a * b) : NULL;
}
static void release(void *p, uint32_t by) {
	if (!p) return;
	Head *h = (Head *)p - 1;
	if (h->magic == FREED) { report("freed twice", h, 0); return; }
	if (h->magic != LIVE) { __real_free(p); return; } // newlib's own
	check(h);
	h->magic = FREED, h->freed_by = by;
	memset(p, 0xDD, h->size);
	void *old = p;
	if (h->size <= BIGGEST_KEPT) {
		pthread_mutex_lock(&lock);
		unsigned n = next_kept++ % KEPT;
		old = kept[n], kept[n] = p;
		// Everything held is looked at often enough to say about when it changed.
		if (next_kept % 64 == 0)
			for (unsigned i = 0; i < KEPT; i++)
				if (kept[i] && !check((Head *)kept[i] - 1)) kept[i] = NULL;
		pthread_mutex_unlock(&lock);
	}
	if (old) {
		h = (Head *)old - 1;
		if (check(h)) h->magic = 0, __real_free((uint8_t *)old - h->ahead);
	}
}
void __wrap_free(void *p) { release(p, CALLER); }
void *__wrap_realloc(void *p, size_t n) {
	uint32_t by = CALLER;
	void *q = allocate(16, n, by);
	if (q && p) {
		const Head *h = (Head *)p - 1;
		memcpy(q, p, h->size < n ? h->size : n);
		release(p, by);
	}
	return q;
}

// The module's memory, its threads, and the waits its locks are built on.
#include <errno.h>
#include <pthread.h>
#include <sched.h>
#include <stdlib.h>
#include <time.h>

#include "host.h"

wasmMemory game_memory;
// game_memory.data, which never changes once it's set: to the translated code a constant (host/game_base.h).
unsigned char *game_base;
static GameInstance instance;

void trap(Trap t) { host_fail("the game trapped: %s", trapDescription(t)); }

static void *resolve(WasmName module, WasmName name) {
	(void)module, (void)name; // env.memory is the one import that isn't a function
	return &game_memory;
}

enum { THREAD_STACK_BYTES = 1 << 20 };
typedef struct {
	wasmModuleInstance *child;
	uint32_t id, argument;
} Start;

static void *thread_main(void *p) {
	Start s = *(Start *)p;
	free(p);
	platform_thread_started(s.id);
	export_wasi_thread_start((GameInstance *)s.child, s.id, s.argument);
	s.child->freeChild(s.child);
	return NULL;
}

U32 import_thread_spawn(wasmModuleInstance *i, U32 argument) {
	static uint32_t last_id;
	Start *s = malloc(sizeof *s);
	if (!s) return (U32)-6;
	*s = (Start){i->newChild(i), __atomic_add_fetch(&last_id, 1, __ATOMIC_RELAXED), argument};
	uint32_t id = s->id;
	pthread_attr_t attributes;
	pthread_attr_init(&attributes);
	pthread_attr_setstacksize(&attributes, THREAD_STACK_BYTES);
	pthread_attr_setdetachstate(&attributes, PTHREAD_CREATE_DETACHED);
	pthread_t thread;
	int error = pthread_create(&thread, &attributes, thread_main, s);
	pthread_attr_destroy(&attributes);
	if (error) {
		host_log("thread %u: pthread_create: %s", id, strerror(error));
		s->child->freeChild(s->child);
		free(s);
		return (U32)-6;
	}
	return id;
}

U32 import_sched_yield(wasmModuleInstance *i) {
	(void)i;
	sched_yield();
	return 0;
}

// Waiters hash by address into buckets, each with a lock of its own.
typedef struct Waiter {
	struct Waiter *next;
	uint32_t address;
	bool woken, ready;
	pthread_cond_t cond;
} Waiter;
enum { BUCKETS = 64 };
static struct {
	pthread_mutex_t lock;
	Waiter *first, **end;
} buckets[BUCKETS];
static __thread Waiter self;
#define BUCKET(address) (&buckets[((address) >> 2 ^ (address) >> 9) % BUCKETS])

U32 wasmMemoryAtomicWait(wasmMemory *m, WasmMemoryAddress address, U64 expect, I64 timeout, bool wait64) {
	__typeof__(&buckets[0]) b = BUCKET(address);
	if (!self.ready) {
		pthread_condattr_t monotonic;
		pthread_condattr_init(&monotonic);
		pthread_condattr_setclock(&monotonic, CLOCK_MONOTONIC);
		pthread_cond_init(&self.cond, &monotonic);
		pthread_condattr_destroy(&monotonic);
		self.ready = true;
	}
	struct timespec until;
	if (timeout >= 0) {
		clock_gettime(CLOCK_MONOTONIC, &until);
		uint64_t ns = (uint64_t)until.tv_nsec + (uint64_t)timeout % 1000000000;
		until.tv_sec += (time_t)(timeout / 1000000000 + ns / 1000000000);
		until.tv_nsec = (long)(ns % 1000000000);
	}
	pthread_mutex_lock(&b->lock);
	bool equal = wait64 ? LE64(__atomic_load_n((uint64_t *)(m->data + address), __ATOMIC_SEQ_CST)) == expect
		: LE32(__atomic_load_n((uint32_t *)(m->data + address), __ATOMIC_SEQ_CST)) == (uint32_t)expect;
	if (!equal) {
		pthread_mutex_unlock(&b->lock);
		return 1;
	}
	self.address = address;
	self.woken = false;
	self.next = NULL;
	if (!b->first) b->end = &b->first;
	*b->end = &self;
	b->end = &self.next;
	int error = 0;
	while (!self.woken && error != ETIMEDOUT)
		error = timeout < 0 ? pthread_cond_wait(&self.cond, &b->lock) : pthread_cond_timedwait(&self.cond, &b->lock, &until);
	bool woken = self.woken;
	if (!woken) {
		Waiter **p = &b->first;
		while (*p != &self) p = &(*p)->next;
		*p = self.next;
		if (!self.next) b->end = p;
	}
	pthread_mutex_unlock(&b->lock);
	return woken ? 0 : 2;
}

U32 wasmMemoryAtomicNotify(wasmMemory *m, WasmMemoryAddress address, U32 count) {
	(void)m;
	__typeof__(&buckets[0]) b = BUCKET(address);
	U32 woken = 0;
	pthread_mutex_lock(&b->lock);
	for (Waiter **p = &b->first; *p && woken < count;) {
		Waiter *w = *p;
		if (w->address != address) {
			p = &w->next;
			continue;
		}
		*p = w->next;
		if (!w->next) b->end = p;
		w->woken = true;
		pthread_cond_signal(&w->cond);
		woken++;
	}
	pthread_mutex_unlock(&b->lock);
	return woken;
}

// w2c2's memory.grow asks this (tools/build.sh gen), with the memory's lock held.
// Held while the game parks its free memory (player/src/alloc.rs), which tries for blocks larger than there may be.
static bool growth_held;
void game_memory_hold(bool held) { __atomic_store_n(&growth_held, held, __ATOMIC_RELEASE); }
int game_memory_grow(U64 bytes) { return !__atomic_load_n(&growth_held, __ATOMIC_ACQUIRE) && platform_memory_grow(bytes); }

void wasm_run(uint32_t memory_mb) {
	for (int i = 0; i < BUCKETS; i++) pthread_mutex_init(&buckets[i].lock, NULL);
	game_memory.data = platform_memory(memory_mb, (uint64_t)GAME_INITIAL_PAGES * WASM_PAGE_SIZE);
	if (!game_memory.data) host_fail("no %u MB for the game's memory", memory_mb);
	game_base = game_memory.data;
	game_memory.pages = GAME_INITIAL_PAGES;
	game_memory.size = (U64)GAME_INITIAL_PAGES * WASM_PAGE_SIZE;
	game_memory.maxPages = memory_mb * 16;
	game_memory.shared = true;
	pthread_mutex_init(&game_memory.mutex, NULL);
	game_instantiate(&instance, resolve);
#ifdef PROFILE
	profile_start((const wasmModuleInstance *)&instance);
#endif
	export__start(&instance);
}

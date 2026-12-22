#include "jit_simulated.h"

#include <math.h>
#include <stdio.h>
#include <stdlib.h>
#include <sys/mman.h>

// Where the code finds things: the stack, the pool (where it really is, below 2 GB), and the module's memory.
enum { STACK = 0x10000, STACK_BYTES = 0x4000, POOL_BYTES = 0x1000000, SHARED = CALLED * 4 + sizeof(JitCallers), STORE_TIME = 48 };
#define MODULE 0x80000000u
struct Simulated simulated;
static uint8_t *pool;

void xsdk_jit_pool(void **base, size_t *bytes) {
	if (!pool) {
		pool = mmap(NULL, POOL_BYTES, PROT_READ | PROT_WRITE, MAP_PRIVATE | MAP_ANONYMOUS | MAP_32BIT, -1, 0);
		if (pool == MAP_FAILED) host_fail("no pool for the recompiler's code");
	}
	*base = pool, *bytes = POOL_BYTES;
}

uint8_t jit_op_of[POOL_BYTES / 4];
static struct OfOp { uint64_t instructions, own, cells, fields, left; } of_op[256]; // own: stalls on the native stack
__attribute__((weak)) uint32_t gpu_frames(void) { return 0; }
void simulate_report(void) {
	static struct Simulated last;
	static uint32_t shown;
	const uint32_t frames = gpu_frames() - shown;
	if (frames) host_log("simulated for each of %u pictures: %llu instructions, %llu clocks waiting, %llu jumps, %llu runs", frames,
		(unsigned long long)(simulated.instructions - last.instructions) / frames, (unsigned long long)(simulated.stalls - last.stalls) / frames,
		(unsigned long long)(simulated.taken - last.taken) / frames, (unsigned long long)(simulated.runs - last.runs) / frames);
	last = simulated, shown += frames;
	static const char *const names[] = {
#define X(name) #name,
		JIT_OPS(X)
#undef X
	};
	for (uint32_t n = 0; frames && n < 256; n++) {
		const struct OfOp *o = &of_op[n];
		if (o->instructions / frames < 200 && !(n >= 128 && o->instructions / frames)) continue;
		host_log("  %s%s: %llu instructions; waits: %llu own, %llu cells, %llu fields; %llu times", n < 128 ? "" : "out of ", names[n & 127], (unsigned long long)o->instructions / frames,
			(unsigned long long)o->own / frames, (unsigned long long)o->cells / frames, (unsigned long long)o->fields / frames, (unsigned long long)o->left / frames);
	}
	memset(of_op, 0, sizeof of_op);
}

typedef struct {
	uint64_t r[32], ctr, lr;
	double f[32];
	bool cr[4];
	const uint32_t *pc;
	_Alignas(16) uint8_t stack[STACK_BYTES];
	struct { uint32_t at, bytes; uint64_t when; } stores[16];
	unsigned store;
	uint64_t clock; // one for each instruction, and what loads wait
	uint32_t cells;
	uint8_t op;
} Cpu;

static _Noreturn void wrong(const Cpu *c, const char *what, uint32_t v) {
	host_log("recompiler: %s %08x at %p", what, v, (void *)c->pc);
	for (const uint32_t *p = c->pc - 24; p < c->pc + 8; p++) if ((const uint8_t *)p >= pool) host_log("%s %08x", p == c->pc - 1 ? ">" : " ", *p);
	for (int n = 0; n < 32; n++) host_log("r%d %llx", n, (unsigned long long)c->r[n]);
	abort();
}
static uint8_t *memory(Cpu *c, uint32_t ea, uint32_t bytes, bool store) {
	uint8_t *p = NULL;
	if (ea >= MODULE) {
		if (ea - MODULE + (uint64_t)bytes <= game_memory.size) p = (uint8_t *)game_memory.data + (ea - MODULE);
	} else if (ea >= STACK && ea + bytes <= STACK + STACK_BYTES) p = c->stack + (ea - STACK);
	else if (ea >= (uint32_t)(uintptr_t)pool && ea + bytes <= (uint32_t)(uintptr_t)pool + (store ? SHARED : POOL_BYTES)) p = (uint8_t *)(uintptr_t)ea;
	if (!p) wrong(c, store ? "writes to" : "reads from", ea);
	if (store) {
		if (jit_writes && ea >= MODULE) jit_writes(ea - MODULE, bytes);
		c->stores[c->store].at = ea, c->stores[c->store].bytes = bytes, c->stores[c->store].when = c->clock;
		c->store = (c->store + 1) % 16;
	} else for (int n = 0; n < 16; n++) {
		if (!c->stores[n].bytes || ea >= c->stores[n].at + c->stores[n].bytes || c->stores[n].at >= ea + bytes || c->clock >= c->stores[n].when + STORE_TIME) continue;
		// It waits for the store to be done, and everything after it too.
		const uint64_t wait = c->stores[n].when + STORE_TIME - c->clock;
		c->clock += wait, simulated.stalls += wait;
		struct OfOp *o = &of_op[jit_op_of[c->pc - 1 - (const uint32_t *)pool]];
		if (ea < MODULE) o->own += wait;
		else if (ea - MODULE >= c->cells - MODULE && ea < c->cells + 8192) o->cells += wait;
		else o->fields += wait;
	}
	return p;
}
static uint64_t load(Cpu *c, uint32_t ea, uint32_t bytes, bool reversed) {
	const uint8_t *p = memory(c, ea, bytes, false);
	uint64_t v = 0;
	if (p >= pool && p < pool + SHARED) return *(uint32_t *)(void *)p; // written by this CPU
	for (uint32_t n = 0; n < bytes; n++) v = v << 8 | p[reversed ? bytes - 1 - n : n];
	return v;
}
static void store(Cpu *c, uint32_t ea, uint32_t bytes, bool reversed, uint64_t v) {
	uint8_t *p = memory(c, ea, bytes, true);
	if (p >= pool && p < pool + SHARED) { *(uint32_t *)(void *)p = (uint32_t)v; return; }
	for (uint32_t n = 0; n < bytes; n++) p[reversed ? n : bytes - 1 - n] = (uint8_t)(v >> 8 * n);
}
static uint64_t mask(uint32_t from, uint32_t to) { // big-endian bit numbers of 64
	const uint64_t a = ~0ull >> from, b = ~0ull << (63 - to);
	return from <= to ? a & b : a | b;
}
static uint64_t rotate(uint64_t v, uint32_t n) { return n ? v << n | v >> (64 - n) : v; }
static uint64_t rotate_word(uint64_t v, uint32_t n) { v &= 0xffffffff, v |= v << 32; return rotate(v, n); }
static void compare(Cpu *c, bool less, bool greater) { c->cr[0] = less, c->cr[1] = greater, c->cr[2] = !less && !greater, c->cr[3] = false; }
static double as_double(uint64_t v) { double d; memcpy(&d, &v, 8); return d; }
static uint64_t as_bits(double d) { uint64_t v; memcpy(&v, &d, 8); return v; }

uint64_t simulate(const uint32_t *enter, const uint32_t *code, uint32_t cells, uint32_t counter) {
	Cpu cpu;
	memset(&cpu, 0, sizeof cpu);
	Cpu *const c = &cpu;
	// Whatever was in registers before.
	for (int n = 0; n < 32; n++) c->r[n] = 0xdeadbeef00000000u + (uint32_t)n * 0x01010101, c->f[n] = -1234.5 - n;
	uint64_t kept[32];
	memcpy(kept, c->r, sizeof kept);
	c->r[1] = STACK + STACK_BYTES - 256, c->r[3] = (uint32_t)(uintptr_t)code, c->r[4] = MODULE + cells, c->r[5] = MODULE, c->r[6] = 0, c->r[7] = MODULE + counter;
	c->pc = enter, c->lr = 0, c->cells = MODULE + cells;
	simulated.runs++;
	for (uint64_t steps = 0;; steps++) {
		if (steps > 200000000) wrong(c, "never ends", 0);
		const uint32_t w = *c->pc++;
		simulated.instructions++, c->clock++;
		const uint8_t op = jit_op_of[c->pc - 1 - (const uint32_t *)pool];
		of_op[op].instructions++, of_op[op].left += op >= 128 && c->op < 128, c->op = op;
		const uint32_t t = w >> 21 & 31, a = w >> 16 & 31, b = w >> 11 & 31, xo = w >> 1 & 1023;
		const int64_t d = (int16_t)w;
		const uint64_t ra0 = a ? c->r[a] : 0;
		const uint32_t ea = (uint32_t)(ra0 + (uint64_t)d), ex = (uint32_t)(ra0 + c->r[b]);
		uint64_t *const r = c->r;
		double *const f = c->f;
		if ((w >> 26 == 31 || w >> 26 == 63) && w & 1) wrong(c, "sets flags", w);
		switch (w >> 26) {
		case 10: compare(c, (uint32_t)r[a] < (w & 0xffff), (uint32_t)r[a] > (w & 0xffff)); break;
		case 11: compare(c, (int32_t)r[a] < d, (int32_t)r[a] > d); break;
		case 14: r[t] = ra0 + (uint64_t)d; break;
		case 15: r[t] = ra0 + (uint64_t)(d * 65536); break;
		case 16: {
			if (t != 12 && t != 4) wrong(c, "unknown branch", w);
			if (c->cr[a & 3] == (t == 12)) c->pc += (int32_t)(int16_t)(w & 0xfffc) / 4 - 1, simulated.taken++;
			break;
		}
		case 18: {
			int32_t by = (int32_t)(w << 6) >> 6;
			if (w & 2 || !(by & ~3)) wrong(c, "unknown jump", w);
			if (w & 1) c->lr = (uint32_t)(uintptr_t)c->pc;
			c->pc += (by & ~3) / 4 - 1, simulated.taken++;
			break;
		}
		case 19:
			if (xo == 449) c->cr[t & 3] = c->cr[a & 3] | c->cr[b & 3];
			else if (w == 0x4e800420) c->pc = (const uint32_t *)(uintptr_t)(uint32_t)c->ctr;
			else if (w == 0x4e800421) {
				const bool aids = (uint32_t)c->ctr == (uint32_t)(uintptr_t)jit_aid, makes = aids || (uint32_t)c->ctr == (uint32_t)(uintptr_t)jit_new;
				if (!makes && (uint32_t)c->ctr != (uint32_t)(uintptr_t)jit_math) wrong(c, "unknown call", (uint32_t)c->ctr);
				const double x = makes ? 0 : jit_math((uint32_t)r[3], f[1]);
				const uint32_t p = aids ? jit_aid((uint32_t)r[3], (uint32_t)r[4], (uint32_t)r[5]) : makes ? jit_new((uint32_t)r[3]) : 0;
				for (int n = 0; n < 13; n++) if (n != 1 && n != 2) r[n] = 0xbadbadbadull + (uint64_t)n;
				for (int n = 0; n < 14; n++) f[n] = -4321.5;
				f[1] = x, c->lr = 1;
				if (makes) r[3] = p;
			} else if (w == 0x4e800020) {
				if (c->lr) {
					c->pc = (const uint32_t *)(uintptr_t)(uint32_t)c->lr;
					if ((const uint8_t *)c->pc < pool || (const uint8_t *)c->pc >= pool + POOL_BYTES) wrong(c, "returns elsewhere", (uint32_t)c->lr);
					break;
				}
				if (memcmp(kept + 13, r + 13, 19 * 8)) wrong(c, "registers changed", 0);
				for (int n = 14; n < 32; n++) if (f[n] != -1234.5 - n) wrong(c, "float registers changed", (uint32_t)n);
				if (r[1] != STACK + STACK_BYTES - 256) wrong(c, "stack is at", (uint32_t)r[1]);
				return r[3];
			} else wrong(c, "unknown instruction", w);
			break;
		case 20: {
			const uint64_t m = mask((w >> 6 & 31) + 32, (w >> 1 & 31) + 32);
			if ((w >> 6 & 31) > (w >> 1 & 31)) wrong(c, "mask of", w);
			r[a] = (rotate_word(r[t], b) & m) | (r[a] & ~m);
			break;
		}
		case 21: r[a] = rotate_word(r[t], b) & mask((w >> 6 & 31) + 32, (w >> 1 & 31) + 32); break;
		case 24: r[a] = r[t] | (w & 0xffff); break;
		case 26: r[a] = r[t] ^ (w & 0xffff); break;
		case 28: r[a] = r[t] & (w & 0xffff), compare(c, false, r[a] != 0); break;
		case 30: {
			const uint32_t n = b | (w >> 1 & 1) << 5, m = (w >> 6 & 31) | (w >> 5 & 1) << 5, kind = w >> 2 & 7;
			if (kind > 1) wrong(c, "unknown instruction", w);
			r[a] = rotate(r[t], n) & (kind ? mask(0, m) : mask(m, 63));
			break;
		}
		case 31:
			switch (xo) {
			case 0:
				if (t & 1) compare(c, (int64_t)r[a] < (int64_t)r[b], (int64_t)r[a] > (int64_t)r[b]);
				else compare(c, (int32_t)r[a] < (int32_t)r[b], (int32_t)r[a] > (int32_t)r[b]);
				break;
			case 32: compare(c, (uint32_t)r[a] < (uint32_t)r[b], (uint32_t)r[a] > (uint32_t)r[b]); break;
			case 534: r[t] = load(c, ex, 4, true); break;
			case 662: store(c, ex, 4, true, r[t]); break;
			case 151: store(c, ex, 4, false, r[t]); break;
			case 532: r[t] = load(c, ex, 8, true); break;
			case 660: store(c, ex, 8, true, r[t]); break;
			case 266: r[t] = r[a] + r[b]; break;
			case 40: r[t] = r[b] - r[a]; break;
			case 104: r[t] = -r[a]; break;
			case 235: r[t] = (uint64_t)((int64_t)(int32_t)r[a] * (int32_t)r[b]); break;
			case 233: r[t] = r[a] * r[b]; break;
			case 491:
				if (!(int32_t)r[b] || ((uint32_t)r[a] == 0x80000000 && (int32_t)r[b] == -1)) r[t] = 0x123456789abcdef;
				else r[t] = 0xabcdull << 32 | (uint32_t)((int32_t)r[a] / (int32_t)r[b]);
				break;
			case 986: r[a] = (uint64_t)(int64_t)(int32_t)r[t]; break;
			case 444: r[a] = r[t] | r[b]; break;
			case 28: r[a] = r[t] & r[b]; break;
			case 316: r[a] = r[t] ^ r[b]; break;
			case 124: r[a] = ~(r[t] | r[b]); break;
			case 24: r[a] = r[b] & 32 ? 0 : (uint32_t)r[t] << (r[b] & 31); break;
			case 536: r[a] = r[b] & 32 ? 0 : (uint32_t)r[t] >> (r[b] & 31); break;
			case 792: r[a] = (uint64_t)(int64_t)((int32_t)r[t] >> (r[b] & 32 ? 31 : r[b] & 31)); break;
			case 824: r[a] = (uint64_t)(int64_t)((int32_t)r[t] >> b); break;
			case 339: if (a != 8) wrong(c, "unknown register", a); r[t] = c->lr; break;
			case 467: if (a == 8) c->lr = r[t]; else if (a == 9) c->ctr = r[t]; else wrong(c, "unknown register", a); break;
			default: wrong(c, "unknown instruction", w);
			}
			break;
		case 32: r[t] = load(c, ea, 4, false); break;
		case 34: r[t] = load(c, ea, 1, false); break;
		case 36: store(c, ea, 4, false, r[t]); break;
		case 37: store(c, ea, 4, false, r[t]), r[a] = ra0 + (uint64_t)d; break;
		case 38: store(c, ea, 1, false, r[t]); break;
		case 50:
			// The pool's were written by this CPU.
			f[t] = as_double(ea >= STACK + STACK_BYTES && ea < MODULE ? *(const uint64_t *)memory(c, ea, 8, false) : load(c, ea, 8, false));
			break;
		case 54: store(c, ea, 8, false, as_bits(f[t])); break;
		case 58: case 62:
			if (w & 3) wrong(c, "unknown instruction", w);
			if (w >> 26 == 58) r[t] = load(c, ea, 8, false);
			else store(c, ea, 8, false, r[t]);
			break;
		case 63: {
			if ((w >> 1 & 31) == 25) { f[t] = f[a] * f[w >> 6 & 31]; break; }
			switch (xo) {
			case 0: c->cr[0] = f[a] < f[b], c->cr[1] = f[a] > f[b], c->cr[2] = f[a] == f[b], c->cr[3] = f[a] != f[a] || f[b] != f[b]; break;
			case 18: f[t] = f[a] / f[b]; break;
			case 20: f[t] = f[a] - f[b]; break;
			case 21: f[t] = f[a] + f[b]; break;
			case 22: f[t] = sqrt(f[b]); break;
			case 40: f[t] = as_double(as_bits(f[b]) ^ 1ull << 63); break;
			case 72: f[t] = f[b]; break;
			case 264: f[t] = fabs(f[b]); break;
			case 815: {
				const double x = f[b];
				f[t] = as_double(x != x || x <= -9223372036854775808.0 ? 1ull << 63 : x >= 9223372036854775808.0 ? ~0ull >> 1 : (uint64_t)(int64_t)x);
				break;
			}
			case 846: f[t] = (double)(int64_t)as_bits(f[b]); break;
			default: wrong(c, "unknown instruction", w);
			}
			break;
		}
		default: wrong(c, "unknown instruction", w);
		}
	}
}

// Memory before each write, to undo them.
static struct { uint32_t at, bytes; uint8_t was[64]; } *log_;
static uint32_t logged, log_room;
static void note(uint32_t at_, uint32_t bytes) {
	for (; bytes; at_ += 64) {
		const uint32_t n = bytes < 64 ? bytes : 64;
		if (logged == log_room) log_ = realloc(log_, (log_room = log_room * 2 + 256) * sizeof *log_);
		log_[logged].at = at_, log_[logged].bytes = n, memcpy(log_[logged++].was, at(at_), n), bytes -= n;
	}
}
static void undo(void) { while (logged) logged--, memcpy(at(log_[logged].at), log_[logged].was, log_[logged].bytes); }

void simulate_compared(const JitCode *code, uint32_t n, uint32_t entry, uint32_t locals, uint32_t top, uint32_t counter) {
	static const char *const names[] = {
#define X(name) #name,
		JIT_OPS(X)
#undef X
	};
	static unsigned reports;
	static uint8_t *after;
	static uint32_t *places, room;
	static uint8_t matter[ALL_CELLS + CELLS];
	jit_writes = note;
	const JitEnd left = jit_ppc_run(entry, locals, top, counter);
	const uint32_t depth = jit_callers.count;
	const JitEnd a = jit_go_on(code, locals, counter, left, 0);
	const JitCallers callers = jit_callers;
	jit_callers.count = 0;
	// What all that wrote, and all the cells.
	const uint32_t writes = logged;
	if (writes + ALL_CELLS > room) room = (writes + ALL_CELLS) * 2, places = realloc(places, room * 4), after = realloc(after, room * VALUE);
	// The cells of any method that it called are among those written.
	uint32_t count = 0;
	for (; count < code->cells; count++) places[count] = locals + count * VALUE;
	for (uint32_t k = 0; k < writes; k++) if (log_[k].at != counter && !(log_[k].at >= locals && log_[k].at < locals + code->cells * VALUE)) places[count++] = log_[k].at & ~(VALUE - 1u);
	for (uint32_t k = 0; k < count; k++) memcpy(after + k * VALUE, at(places[k]), VALUE);
	const uint32_t counted = rd32(counter);
	undo(), jit_again();
	const JitEnd b = jit_reference(code, n, locals, top, counter, 0);
	uint32_t cell = ~0u;
	const bool ends = a.resume == b.resume && a.top == b.top && callers.count == jit_callers.count && !memcmp(callers.from, jit_callers.from, callers.count * 4);
	const uint32_t cells = ends ? jit_mattering(code, b, jit_callers.count, matter) : 0;
	for (uint32_t k = 0; k < count && cell == ~0u && ends; k++) {
		const uint32_t c = (places[k] - locals) / VALUE;
		if (places[k] >= locals && c < ALL_CELLS && (c >= cells || !matter[c])) continue;
		if (!jit_same(after + k * VALUE, at(places[k]))) cell = k;
	}
	jit_callers.count = 0;
	const bool fine = ends && counted == rd32(counter) && cell == ~0u;
	if (!fine && reports++ < 12) {
		host_log("recompiler: %u ops from %u: ends at %x and should at %x, stack %u and %u, left at %x with %u callers, counts %u and %u", code->count, n, a.resume, b.resume, a.top, b.top, left.resume, depth, counted, rd32(counter));
		if (cell != ~0u) {
			const uint64_t *p = (const uint64_t *)(after + cell * VALUE), *q = at(places[cell]);
			host_log("%s %u is %016llx %016llx and should be %016llx %016llx", cell < code->cells ? "cell" : "place", cell < code->cells ? cell : places[cell], (unsigned long long)p[0], (unsigned long long)p[1], (unsigned long long)q[0], (unsigned long long)q[1]);
		}
		const uint32_t *w = jit_ppc_code(entry);
		for (uint32_t k = 0; k < 512; k += 8) host_log("code %08x: %08x %08x %08x %08x %08x %08x %08x %08x", (uint32_t)(uintptr_t)(w + k), w[k], w[k + 1], w[k + 2], w[k + 3], w[k + 4], w[k + 5], w[k + 6], w[k + 7]);
		for (uint32_t k = 0; k < code->count && k < 400; k++) if (k + 40 > n) host_log("  %u%s %s %x %x %x  height %u resume %x", k, code->starts[k] ? "*" : "", names[code->ops[k].op], code->ops[k].a, code->ops[k].b, code->ops[k].c, code->height[k], code->resume[k]);
	}
	undo();
	jit_writes = NULL;
}

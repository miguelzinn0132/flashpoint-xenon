// The recompiler's code for the console's CPU. It keeps track of values: what's known of each, which registers have it
// in which shape, and where in memory it is. A cell (jit.h) holds one, and only gets it in memory where the code may
// leave for the interpreter, or goes where another way comes in, and not even there if nothing reads it any more. What
// this saves the CPU is above all the trips from its integer registers to the floating-point ones and back, which there
// is no way for but by memory, at some 48 clocks each: the module's memory has its bytes the other way around.
#if defined _ARCH_PPC || defined JIT_SIMULATED
#include <stdlib.h>

#include "jit.h"
#ifdef _ARCH_PPC
#include <xsdk/jit.h>
__asm__(".section .jit,\"awx\",@nobits\n.balign 0x10000\n.skip 0x1000000\n.previous\n");
#else
#include "jit_simulated.h"
#endif

// The frame's cells and the module's memory, as the console's addresses. r0, r11 and r12 are for use within a step, and
// so are f0, f12 and f13.
enum { R_SP = 1, FRAME_CELLS = 4, MEMORY = 5, T0 = 0, T1 = 11, T2 = 12, F0 = 0, F1 = 12, F2 = 13 };
// Of the stack: two places for trips, the counter's address, the way back, how many callers there are, room for the
// registers that a function of the host's doesn't keep, and places for trips that are started ahead.
enum { TRIP = 16, TRIP_2 = 24, COUNTER_AT = 32, LINK_AT = 36, DEPTH_AT = 40, SPILL = 48, AHEAD = 184, STACK_FRAME = 320 };
// Those from 14 on have to be as they were in the end. That's seen to once, on the way in from the host and out to it.
static const uint8_t general[] = {8, 9, 10, 3, 7, 6, 26, 27, 28, 29, 30, 31, 25, 24, 23, 22, 21, 20, 19, 18, 17, 16, 15, 14};
static const uint8_t floats[] = {1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 14, 15, 16, 17, 18, 19, 20, 21, 22, 23, 24, 25};
enum { GENERAL = sizeof general, FLOATS = sizeof floats, GENERAL_LOST = 6, FLOATS_LOST = 11, KEPT_FROM = 14, FLOATS_KEPT = FLOATS - FLOATS_LOST };
enum { HOST_SAVED = 48, HOST_FRAME = HOST_SAVED + (32 - KEPT_FROM + FLOATS_KEPT) * 8 };

enum { ANY = 0xff, NO_KIND = 0xffffffffu };
typedef enum {
	NOWHERE,
	IN_CELL, // index
	IN_SLOT, // index, of an object's: an offset from r[base]
	IN_ELEMENT, // of an array: at r[base]
} Place;
typedef struct {
	uint8_t tag; // or ANY
	uint8_t place, base;
	bool constant; // payload x, y: a double's low and high, an object's kind and pointer, else in y
	// Registers, or 0: its int, bool or pointer; it as a number; its two halves as they are in memory; the address of its slots.
	uint8_t i, f, a, b, s;
	bool stored; // an object that the collector needn't be told of
	uint8_t trip; // 1 and up: where on the stack its bytes are already, on their way to a float register
	uint16_t refs, held; // held: how many of them only want to know which object it is
	uint32_t index;
	int32_t offset;
	uint32_t x, y;
	uint32_t kind, class, table; // an object's, or NO_KIND, 0 and 0
	uint32_t class_or_null, below; // it's that class, or `below` if that's not 0, or null
	uint32_t used; // the op that used it last
} Value;

enum { VALUES = 256, FIELDS = 24, LATERS = 1024, SNAPS = 6144, FIXES = 6144, SHAPES = 40, DOUBLES = 256,
	MOST_WORDS = 120000, TRIPS = 16 };
#ifndef REACH
enum { REACH = 5000 }; // a conditional branch gets 8191 words far, and what an op makes has to fit as well
#endif
typedef struct { uint16_t cell; Value v; } Snap;
// Something that's written away from where it's needed: a way out, or an int made a float where a number was expected.
// Or after a call that left for the interpreter. Or what the game does aside, which changes nothing that the code counts on.
typedef struct {
	enum { WAY_OUT, INT_TO_FLOAT, LEFT, ASIDE } what;
	uint32_t at[6], ats, resume, top;
	uint32_t snaps, snap_count; // the cells that aren't in memory, for a way out
	uint32_t back, out, out_at; // for the others: where to go on, and its own way out, with its place among the ways there
	uint8_t to, aid, gives; // for what's aside, `to` or `v` has the object, or the cells there are what it's about
	uint32_t class;
	uint32_t uses, float_uses; // which registers are, then
	Value v;
	uint8_t op; // that it's for
} Later;
// What a block that's only reached by jumps ahead can count on, whichever way got there.
typedef struct { uint32_t count; bool made; int carried; struct { uint16_t cell; Value v; } of[SHAPES]; } Shape;

static struct {
	uint32_t *base, *end, *p;
	uint64_t *doubles; // at the pool's end, growing down
	uint32_t double_count;
	uint32_t enter, start, leave, leave_too; // the way in from the host, that into a method, the way out, and that for the callers of what was left; indices from base
	struct { uint32_t called[CALLED]; JitCallers callers; } *shared; // at the pool's start: addresses, and the callers left
	int failed;
	uint32_t failed_at; // the op // the line that gave up, or 0
	uint32_t uses[32], float_uses[32];
	Value values[VALUES];
	uint16_t cell[CELLS]; // the value, or 0 where only memory has it
	bool dirty[CELLS]; // memory hasn't got it
	struct { uint16_t object, value; uint32_t slot; } fields[FIELDS];
	unsigned next_field, highest;
	struct { uint16_t value; uint32_t now; } trips[TRIPS]; // whose they are
	Later laters[LATERS];
	unsigned later_count;
	uint32_t later_words;
	Snap snaps[SNAPS];
	uint32_t snap_count;
	uint32_t version, last_out, last_version, last_ip; // to see whether a way out is the same as the one before
	struct { uint32_t at, target; } fixes[FIXES];
	unsigned fix_count;
	uint32_t ip, now, top;
	bool dead; // nothing gets here
	bool near; // the method's short enough for its conditional branches to get everywhere
	const JitCode *code;
	uint32_t *live;
	uint8_t *blocks;
	Shape **shapes;
	uint32_t frames[16], depth;
#ifdef JIT_SIMULATED
	uint8_t writing;
#endif
} j;
#ifdef _ARCH_PPC
typedef uint64_t Enter(const uint32_t *code, uint8_t *cells, uint8_t *memory, uint32_t depth, uint8_t *counter);
static Enter *enter_code;
#endif
// Gives up on the method, for the log by which line.
static void fail(int line) {
	if (!j.failed) j.failed = line, j.failed_at = j.ip;
}
#define FAIL fail(__LINE__)

// Instructions.
static void put(uint32_t w) {
#ifdef JIT_SIMULATED
	jit_op_of[j.p - j.base] = j.writing;
#endif
	if (j.p < j.end) *j.p++ = w;
	else FAIL;
}
static void d_form(uint32_t op, uint32_t t, uint32_t a, int32_t v) {
	if (v < -32768 || v > 65535) FAIL;
	put(op << 26 | t << 21 | a << 16 | ((uint32_t)v & 0xffff));
}
static void x_form(uint32_t xo, uint32_t t, uint32_t a, uint32_t b) { put(31u << 26 | t << 21 | a << 16 | b << 11 | xo << 1); }
static void f_form(uint32_t xo, uint32_t t, uint32_t a, uint32_t b) { put(63u << 26 | t << 21 | a << 16 | b << 11 | xo << 1); }
static void offset_ok(int32_t v) { if (v < -32768 || v > 32752 || v & 3) FAIL; }
static void ld(uint32_t t, int32_t v, uint32_t a) { offset_ok(v), d_form(58, t, a, v); }
static void std_(uint32_t t, int32_t v, uint32_t a) { offset_ok(v), d_form(62, t, a, v); }
static void lbz(uint32_t t, int32_t v, uint32_t a) { if (v > 32767) FAIL; d_form(34, t, a, v); }
static void stb(uint32_t t, int32_t v, uint32_t a) { if (v > 32767) FAIL; d_form(38, t, a, v); }
static void lwz(uint32_t t, int32_t v, uint32_t a) { if (v > 32767) FAIL; d_form(32, t, a, v); }
static void stw(uint32_t t, int32_t v, uint32_t a) { if (v > 32767) FAIL; d_form(36, t, a, v); }
static void lfd(uint32_t t, int32_t v) { d_form(50, t, R_SP, v); }
static void stfd(uint32_t t, int32_t v) { d_form(54, t, R_SP, v); }
// From r0 it would add to 0, which li is for.
static void addi(uint32_t t, uint32_t a, int32_t v) { if (v < -32768 || v > 32767) FAIL; d_form(14, t, a, v); }
// Whether values have their numbers as this CPU does (Ruffle's host_f64.rs): the console's. The PC's simulator has them
// as the module's memory has anything else, the other way around for this code.
#if __BYTE_ORDER__ == __ORDER_BIG_ENDIAN__
enum { NATIVE = 1 };
#else
enum { NATIVE = 0 };
#endif
static void li(uint32_t t, uint32_t v) {
	if ((int32_t)v >= -32768 && (int32_t)v <= 32767) return addi(t, 0, (int32_t)v);
	d_form(15, t, 0, (int32_t)(v >> 16));
	if (v & 0xffff) d_form(24, t, t, (int32_t)(v & 0xffff));
}
static void cmplwi(uint32_t a, uint32_t v) { d_form(10, 0, a, (int32_t)v); }
static void cmpwi(uint32_t a, int32_t v) { if (v < -32768 || v > 32767) FAIL; d_form(11, 0, a, v); }
static void cmplw(uint32_t a, uint32_t b) { x_form(32, 0, a, b); }
static void cmpw(uint32_t a, uint32_t b) { x_form(0, 0, a, b); }
static void cmpd(uint32_t a, uint32_t b) { x_form(0, 1, a, b); }
static void lwbrx(uint32_t t, uint32_t a, uint32_t b) { x_form(534, t, a, b); }
static void stwbrx(uint32_t t, uint32_t a, uint32_t b) { x_form(662, t, a, b); }
static void ldbrx(uint32_t t, uint32_t a, uint32_t b) { x_form(532, t, a, b); }
static void stdbrx(uint32_t t, uint32_t a, uint32_t b) { x_form(660, t, a, b); }
static void add(uint32_t t, uint32_t a, uint32_t b) { x_form(266, t, a, b); }
static void sub(uint32_t t, uint32_t a, uint32_t b) { x_form(40, t, b, a); }
static void extsw(uint32_t t, uint32_t s) { x_form(986, s, t, 0); }
static void logic(uint32_t xo, uint32_t t, uint32_t s, uint32_t b) { x_form(xo, s, t, b); }
static void or_(uint32_t t, uint32_t s, uint32_t b) { logic(444, t, s, b); }
static void mr(uint32_t t, uint32_t s) { if (t != s) or_(t, s, s); }
static void rlwinm(uint32_t t, uint32_t s, uint32_t n, uint32_t from, uint32_t to) { put(21u << 26 | s << 21 | t << 16 | n << 11 | from << 6 | to << 1); }
static void rlwimi(uint32_t t, uint32_t s, uint32_t n, uint32_t from, uint32_t to) { put(20u << 26 | s << 21 | t << 16 | n << 11 | from << 6 | to << 1); }
static void rotate64(uint32_t kind, uint32_t t, uint32_t s, uint32_t n, uint32_t m) {
	put(30u << 26 | s << 21 | t << 16 | (n & 31) << 11 | (m & 31) << 6 | (m >> 5) << 5 | kind << 2 | (n >> 5) << 1);
}
static void srdi(uint32_t t, uint32_t s, uint32_t n) { rotate64(0, t, s, (64 - n) & 63, n); }
static void sldi(uint32_t t, uint32_t s, uint32_t n) { rotate64(1, t, s, n, 63 - n); }
static void low_half(uint32_t t, uint32_t s) { rotate64(0, t, s, 0, 32); }
static void fcfid(uint32_t t, uint32_t s) { f_form(846, t, 0, s); }
static void fctidz(uint32_t t, uint32_t s) { f_form(815, t, 0, s); }
static void fcmpu(uint32_t a, uint32_t b) { f_form(0, 0, a, b); }
static void fmr(uint32_t t, uint32_t s) { if (t != s) f_form(72, t, 0, s); }
static void add_f(uint32_t t, uint32_t a, uint32_t b) { f_form(21, t, a, b); }
static void sub_f(uint32_t t, uint32_t a, uint32_t b) { f_form(20, t, a, b); }
static void div_f(uint32_t t, uint32_t a, uint32_t b) { f_form(18, t, a, b); }
static void mul_f(uint32_t t, uint32_t a, uint32_t b) { put(63u << 26 | t << 21 | a << 16 | b << 6 | 25 << 1); }
// The other way around; t isn't s.
static void swap_word(uint32_t t, uint32_t s) { rlwinm(t, s, 8, 0, 31), rlwimi(t, s, 24, 0, 7), rlwimi(t, s, 24, 16, 23); }

// Branches: on a bit of the condition register, 0 for less, 1 for greater, 2 for equal, 3 for neither.
enum { LESS, GREATER, EQUAL, ODD, ALWAYS };
static uint32_t here(void) { return (uint32_t)(j.p - j.base); }
static uint32_t jump(void) { put(18u << 26); return here() - 1; }
static uint32_t branch(bool when, uint32_t bit) {
	if (bit == ALWAYS) return jump();
	put(16u << 26 | (when ? 12u : 4u) << 21 | bit << 16);
	return here() - 1;
}
static void point(uint32_t from, uint32_t to) {
	if (j.failed) return;
	int32_t by = ((int32_t)to - (int32_t)from) * 4;
	uint32_t *w = j.base + from;
	if (*w >> 26 == 18) *w |= (uint32_t)by & 0x03fffffc;
	else if (by < -32768 || by > 32767) FAIL;
	else *w |= (uint32_t)by & 0xfffc;
}
static void land(uint32_t from) { point(from, here()); }

// Values and registers.
static uint32_t swapped(uint32_t v) { return __builtin_bswap32(v); }
static uint32_t cell_at(uint32_t n) { return n * VALUE; }
static bool local_cell(uint32_t n) {
	for (uint32_t d = j.depth; d--;) {
		const JitFrame *f = &j.code->frames[j.frames[d]];
		if (n >= f->base) return n < f->base + f->locals;
	}
	return false;
}
static bool live_at(uint32_t ip, uint32_t n) { return j.live[ip * LIVE_WORDS + n / 32] >> n % 32 & 1; }
static void place_none(Value *v) {
	if (v->place >= IN_SLOT) j.uses[v->base]--;
	v->place = NOWHERE, v->base = 0, j.version++;
}
static void drop_i(Value *v) { if (v->i) j.uses[v->i]--, v->i = 0, j.version++; }
static void drop_f(Value *v) { if (v->f) j.float_uses[v->f]--, v->f = 0, j.version++; }
static void drop_s(Value *v) { if (v->s) j.uses[v->s]--, v->s = 0, j.version++; }
static void drop_whole(Value *v) { if (v->a) j.uses[v->a]--, j.uses[v->b]--, v->a = v->b = 0, j.version++; }
static void drop_all(Value *v) { drop_i(v), drop_f(v), drop_s(v), drop_whole(v), place_none(v); }
static Value *fresh(void) {
	for (unsigned n = 1; n < VALUES; n++) {
		Value *v = &j.values[n];
		if (v->refs || v->used == j.now) continue;
		if (n >= j.highest) j.highest = n + 1;
		*v = (Value){.tag = ANY, .kind = NO_KIND, .used = j.now};
		return v;
	}
	FAIL;
	return &j.values[0];
}
static uint16_t id(const Value *v) { return (uint16_t)(v - j.values); }
static void let_go(uint16_t n) {
	Value *v = &j.values[n];
	if (!--v->refs && v->used != j.now) drop_all(v);
}
static Value *constant(uint32_t tag, uint32_t x, uint32_t y) {
	Value *v = fresh();
	v->tag = (uint8_t)tag, v->constant = true, v->x = x, v->y = y;
	if (tag == T_OBJECT) v->kind = x;
	return v;
}
// Whether it's all there without memory.
static bool complete(const Value *v) {
	if (v->constant || v->a) return true;
	switch (v->tag) {
	case T_UNDEFINED: case T_NULL: return true;
	case T_NUMBER: return v->f != 0;
	case T_INT: case T_BOOL: return v->i != 0;
	case T_OBJECT: return v->i && v->kind != NO_KIND;
	default: return false;
	}
}
static void address(const Value *v, uint32_t *base, int32_t *offset) {
	*base = v->place == IN_CELL ? FRAME_CELLS : v->base;
	*offset = v->place == IN_CELL ? (int32_t)cell_at(v->index) : v->offset;
	if (v->place == NOWHERE) FAIL, *base = FRAME_CELLS;
}
// Puts it in memory, at what's below 16 bytes from a 16-byte aligned place. Uses r0, r11, r12 and f0 at most, and leaves
// the condition register be.
static void store(const Value *v, uint32_t base, int32_t to) {
	uint32_t from;
	int32_t offset;
	if (to > 32700) { FAIL; return; }
	if (v->constant || v->tag <= T_NULL) {
		li(T0, v->tag), stb(T0, to, base);
		if (v->tag == T_BOOL) li(T0, v->y != 0), stb(T0, to + 1, base);
		if (v->tag == T_INT || v->tag == T_STRING) li(T0, swapped(v->y)), stw(T0, to + 4, base);
		if (v->tag != T_NUMBER && v->tag != T_OBJECT) return;
		const int32_t at_x = to + (v->tag == T_NUMBER ? 8 : 4);
		if (NATIVE && v->tag == T_NUMBER) li(T0, v->y), stw(T0, at_x, base), li(T0, v->x), stw(T0, at_x + 4, base);
		else li(T0, swapped(v->x)), stw(T0, at_x, base), li(T0, swapped(v->y)), stw(T0, at_x + 4, base);
		return;
	}
	if (v->a) { std_(v->a, to, base), std_(v->b, to + 8, base); return; }
	if ((v->tag == T_INT || v->tag == T_BOOL) && v->i) {
		li(T0, v->tag), stb(T0, to, base);
		if (v->tag == T_BOOL) stb(v->i, to + 1, base);
		else addi(T0, base, to + 4), stwbrx(v->i, 0, T0);
		return;
	}
	if (v->place != NOWHERE) {
		address(v, &from, &offset);
		ld(T0, offset, from), ld(T1, offset + 8, from), std_(T0, to, base), std_(T1, to + 8, base);
		return;
	}
	if (v->tag == T_NUMBER && v->f) {
		li(T0, T_NUMBER), stb(T0, to, base);
		if (NATIVE) d_form(54, v->f, base, to + 8);
		else stfd(v->f, TRIP), addi(T2, base, to + 8), ld(T1, TRIP, R_SP), stdbrx(T1, 0, T2);
		return;
	}
	if (v->tag == T_OBJECT && v->i && v->kind != NO_KIND) {
		li(T0, T_OBJECT), stb(T0, to, base), li(T0, swapped(v->kind)), stw(T0, to + 4, base);
		addi(T0, base, to + 8), stwbrx(v->i, 0, T0);
		return;
	}
#ifdef JIT_SIMULATED
	if (!j.failed) host_log("op %u can't store tag %u kind %x constant %u i%u f%u a%u s%u of cell at %d", j.ip, v->tag, v->kind, v->constant, v->i, v->f, v->a, v->s, to / VALUE);
#endif
	FAIL;
}
// Puts a cell in memory.
static void settle(uint32_t n) {
	if (!j.cell[n] || !j.dirty[n]) return;
	Value *v = &j.values[j.cell[n]];
	if (!(v->place == IN_CELL && v->index == n)) store(v, FRAME_CELLS, (int32_t)cell_at(n));
	j.dirty[n] = false, j.version++;
	// Better than an object's slot, which may change.
	place_none(v);
	v->place = IN_CELL, v->index = n;
}
static void forget_field(unsigned n) {
	if (!j.fields[n].value) return;
	const uint16_t v = j.fields[n].value, o = j.fields[n].object;
	j.fields[n].value = 0;
	j.values[o].held--;
	let_go(v), let_go(o);
}
// Makes a value do without its registers. False if there's nothing to be had, or it isn't wanted any more.
static bool strip(uint16_t n) {
	Value *v = &j.values[n];
	if (v->place >= IN_SLOT || (v->place == NOWHERE && !v->constant && v->tag > T_NULL)) {
		uint32_t c = 0;
		while (c < CELLS && j.cell[c] != n) c++;
		if (c == CELLS) {
			for (unsigned k = 0; k < FIELDS; k++) if (j.fields[k].value && (j.fields[k].value == n || j.fields[k].object == n)) forget_field(k);
			return true;
		}
		if (j.dirty[c]) settle(c);
		else place_none(v), v->place = IN_CELL, v->index = c;
	}
	drop_i(v), drop_f(v), drop_s(v), drop_whole(v);
	return true;
}
static bool in_cell(uint16_t n) {
	for (uint32_t c = 0; c < CELLS; c++) if (j.cell[c] == n) return true;
	return false;
}
// Has something do without a general register that it has little use for: the address of a number that's in a float
// register, or an object's when that of its slots is there too.
static bool spare_one(void) {
	unsigned best = 0;
	for (unsigned n = 1; n < j.highest; n++) {
		const Value *v = &j.values[n];
		if (!v->refs || v->used == j.now || (best && v->used >= j.values[best].used)) continue;
		if (v->f && v->tag == T_NUMBER ? v->place >= IN_SLOT && j.uses[v->base] == 1 && !in_cell((uint16_t)n) : v->i && v->s && v->place != NOWHERE) best = n;
	}
	if (!best) return false;
	Value *v = &j.values[best];
	if (v->f) place_none(v);
	else drop_i(v);
	return true;
}
static unsigned take(bool is_float) {
	const uint8_t *from = is_float ? floats : general;
	uint32_t *uses = is_float ? j.float_uses : j.uses;
	for (unsigned round = 0; round < VALUES; round++) {
		for (unsigned n = 0; n < (is_float ? FLOATS : GENERAL); n++) if (!uses[from[n]]) return j.version++, uses[from[n]] = 1, from[n];
		if (!is_float && spare_one()) continue;
		unsigned best = 0;
		for (unsigned n = 1; n < j.highest; n++) {
			const Value *v = &j.values[n];
			if (!v->refs || v->used == j.now || !(is_float ? v->f : v->i | v->a | v->s | (v->place >= IN_SLOT))) continue;
			if (!best || v->used < j.values[best].used) best = n;
		}
		if (!best) break;
		strip((uint16_t)best);
	}
	FAIL;
	return from[0];
}
static unsigned registers_left(void) {
	unsigned left = 0;
	for (unsigned n = 0; n < GENERAL; n++) left += !j.uses[general[n]];
	return left;
}
// How many this op can still have, with what isn't its own put out of them.
static unsigned registers_to_have(void) {
	uint32_t own = 0;
	for (unsigned n = 1; n < j.highest; n++) {
		const Value *v = &j.values[n];
		if (v->used == j.now) own |= 1u << v->i | 1u << v->a | 1u << v->b | 1u << v->s | (v->place >= IN_SLOT ? 1u << v->base : 0);
	}
	return GENERAL - (unsigned)__builtin_popcount(own & ~1u);
}
// Before an op, while nothing goes by which registers there are: does without what's in some of them twice, if few are left.
static void make_room(void) {
	unsigned left = registers_left();
	for (unsigned n = 1; n < j.highest && left < 6; n++) {
		Value *v = &j.values[n], parts = *v;
		parts.a = 0;
		if (v->refs && v->a && complete(&parts)) drop_whole(v), left += 2;
	}
	// And what a cell can have as well.
	for (uint32_t n = 0; n < CELLS && left < 6; n++) {
		Value *v = &j.values[j.cell[n]];
		if (!j.cell[n] || !v->a) continue;
		settle(n);
		if (v->place == IN_CELL) drop_whole(v), left += 2;
	}
	for (unsigned n = 1; n < j.highest && left < 4; n++) if (j.values[n].refs && j.values[n].s && j.values[n].i) drop_s(&j.values[n]), left++;
}
static unsigned general_register(void) { return take(false); }
static unsigned float_register(void) { return take(true); }

// Cells.
static Value *get(uint32_t n) {
	if (n >= CELLS) return FAIL, &j.values[0];
	if (!j.cell[n]) {
		Value *v = fresh();
		v->place = IN_CELL, v->index = n, v->refs = 1;
		j.cell[n] = id(v), j.dirty[n] = false;
	}
	Value *v = &j.values[j.cell[n]];
	v->used = j.now;
	return v;
}
static void whole_of(Value *v) {
	if (v->a) return;
	uint32_t base;
	int32_t offset;
	const unsigned a = general_register(), b = general_register();
	if (v->place != NOWHERE) address(v, &base, &offset), ld(a, offset, base), ld(b, offset + 8, base);
	else if (!complete(v)) FAIL;
	else {
		// From its parts, the way they'd be in memory.
		li(a, (uint32_t)v->tag << 24 | (v->constant && v->tag == T_BOOL && v->y ? 1 << 16 : 0));
		if (v->tag == T_BOOL && !v->constant) rlwinm(T0, v->i, 16, 8, 15), or_(a, a, T0);
		sldi(a, a, 32);
		if (v->tag == T_INT || (v->tag == T_STRING && v->constant) || v->tag == T_OBJECT) {
			if (v->tag == T_OBJECT || v->constant) li(T1, swapped(v->tag == T_OBJECT ? v->kind : v->y));
			else swap_word(T1, v->i);
			low_half(T1, T1), or_(a, a, T1);
		}
		li(b, 0);
		if (v->tag == T_OBJECT) {
			if (v->constant) li(b, swapped(v->y));
			else swap_word(b, v->i);
			sldi(b, b, 32);
		} else if (v->tag == T_NUMBER) {
			if (NATIVE && v->constant) li(b, v->y), sldi(b, b, 32), li(T0, v->x), low_half(T0, T0), or_(b, b, T0);
			else if (NATIVE) stfd(v->f, TRIP), ld(b, TRIP, R_SP);
			else {
				if (v->constant) li(T1, v->x), li(T2, v->y);
				else stfd(v->f, TRIP), ld(T1, TRIP, R_SP), srdi(T2, T1, 32);
				swap_word(b, T1), swap_word(T0, T2), sldi(b, b, 32), low_half(T0, T0), or_(b, b, T0);
			}
		}
	}
	v->a = (uint8_t)a, v->b = (uint8_t)b;
}
// Before the memory that it's in changes.
static void rescue(Value *v) {
	if (!complete(v)) {
		const uint32_t used = v->used;
		v->used = j.now;
		whole_of(v);
		v->used = used; // so that its registers can go to the next one, if it isn't the op's own
	}
	place_none(v);
}
static void clear_cell(uint32_t n) {
	const uint16_t was = j.cell[n];
	if (!was) return;
	j.cell[n] = 0, j.dirty[n] = false, j.version++;
	let_go(was);
}
static void set(uint32_t n, Value *v) {
	if (n >= CELLS) { FAIL; return; }
	if (j.cell[n] == id(v)) return;
	v->used = j.now;
	v->refs++;
	if (j.cell[n]) {
		Value *old = &j.values[j.cell[n]];
		if (old->refs > 1 && old->place == IN_CELL && old->index == n) rescue(old);
		clear_cell(n);
	}
	j.cell[n] = id(v), j.dirty[n] = true, j.version++;
}
static void push(Value *v) { set(j.top++, v); }
static Value *entry(uint32_t below) {
	if (j.top < below + 1) return FAIL, &j.values[0];
	return get(j.top - 1 - below);
}
// The value stays for the rest of the op.
static void drop(void) {
	if (!j.top) { FAIL; return; }
	j.top--;
	if (j.cell[j.top]) j.values[j.cell[j.top]].used = j.now;
	clear_cell(j.top);
}
static Value *pop(void) {
	Value *v = entry(0);
	drop();
	return v;
}
// After an op: values that aren't wanted go, and those whose memory is about to be another's are brought in.
static void sweep(void) {
	for (unsigned n = 1; n < j.highest; n++) {
		Value *v = &j.values[n];
		if (v->used != j.now) continue;
		if (!v->refs) drop_all(v);
		else if (v->place == IN_CELL && j.cell[v->index] != n) {
			if (v->refs == v->held) place_none(v);
			else rescue(v);
		}
	}
	while (j.highest > 1 && !j.values[j.highest - 1].refs) j.highest--;
}
static void forget_everything(void) {
	for (unsigned n = 0; n < FIELDS; n++) j.fields[n].value = 0;
	for (unsigned n = 0; n < j.highest; n++) j.values[n].refs = 0, j.values[n].used = 0;
	j.highest = 1;
	memset(j.cell, 0, sizeof j.cell), memset(j.dirty, 0, sizeof j.dirty);
	memset(j.uses, 0, sizeof j.uses), memset(j.float_uses, 0, sizeof j.float_uses);
	j.version++;
}

// The way out with things as they are now: before the op that's begun, which the interpreter is then to do.
static bool wanted(uint32_t n, uint32_t ip) { return j.cell[n] && j.dirty[n] && (!local_cell(n) || live_at(ip, n)); }
static uint32_t way_out(void) {
	if (j.last_ip == j.ip && j.last_version == j.version && j.laters[j.last_out].ats < 6) return j.last_out;
	if (j.later_count == LATERS || j.snap_count + 64 > SNAPS) return FAIL, 0;
	Later *l = &j.laters[j.later_count];
	*l = (Later){.what = WAY_OUT, .op = j.code->ops[j.ip].op, .resume = j.code->resume[j.ip], .top = j.top, .snaps = j.snap_count};
	for (uint32_t n = 0; n < j.code->cells && n < CELLS; n++) {
		if (!wanted(n, j.ip)) continue;
		if (l->snap_count == 64) return FAIL, 0;
		j.snaps[j.snap_count++] = (Snap){(uint16_t)n, j.values[j.cell[n]]}, l->snap_count++;
	}
	j.later_words += 4 + 9 * l->snap_count;
	j.last_version = j.version, j.last_ip = j.ip;
	return j.last_out = j.later_count++;
}
static void leave_if(bool when, uint32_t bit) {
	const uint32_t n = way_out();
	if (j.failed) return;
	Later *l = &j.laters[n];
	l->at[l->ats++] = branch(when, bit);
}
static void leave(void) { leave_if(true, ALWAYS), j.dead = true; }
// Calls one of the host's. Those that it doesn't leave as they were are free then. r3 has what it takes, or for jit_aid
// that's `aid`, with an object's address that r3 has or else that of a cell, and a count.
enum { NO_AID = 99 };
static void call_host(uint32_t function, uint32_t aid, uint32_t cell, uint32_t count) {
	stw(FRAME_CELLS, TRIP, R_SP), stw(MEMORY, TRIP + 4, R_SP);
	x_form(339, T0, 8, 0), stw(T0, LINK_AT, R_SP); // mflr
	if (aid != NO_AID) {
		if (aid == AID_TELL || aid == AID_IS) mr(4, 3);
		else sub(4, FRAME_CELLS, MEMORY), addi(4, 4, (int32_t)cell_at(cell));
		li(3, aid), li(5, count);
	}
	li(T1, function);
	x_form(467, T1, 9, 0), put(0x4e800421); // mtctr, bctrl
	lwz(T0, LINK_AT, R_SP), x_form(467, T0, 8, 0);
	lwz(FRAME_CELLS, TRIP, R_SP), lwz(MEMORY, TRIP + 4, R_SP);
}
static void aside(const Later *l) {
	for (uint32_t k = 0; k < l->ats; k++) land(l->at[k]);
	for (uint32_t k = 0; k < l->snap_count; k++) {
		const Snap *s = &j.snaps[l->snaps + k];
		if (!(s->v.place == IN_CELL && s->v.index == s->cell)) store(&s->v, FRAME_CELLS, (int32_t)cell_at(s->cell));
	}
	// Loaded or stored, the first that are free to use, and all of the others.
#define REGISTERS(general_op, float_op) \
	for (uint32_t n = 0, at_ = SPILL; n < GENERAL_LOST; n++, at_ += 8) if (l->uses >> general[n] & 1) general_op(general[n], (int32_t)at_, R_SP); \
	for (uint32_t n = 0, at_ = SPILL + GENERAL_LOST * 8; n < FLOATS_LOST; n++, at_ += 8) if (l->float_uses >> floats[n] & 1) float_op(floats[n], (int32_t)at_)
	REGISTERS(std_, stfd);
	if (l->aid == AID_TELL) mr(3, l->to);
	if (l->aid == AID_IS) {
		uint32_t base;
		int32_t offset;
		if (l->v.i) mr(3, l->v.i);
		else if (l->v.a) srdi(T0, l->v.b, 32), swap_word(3, T0);
		else address(&l->v, &base, &offset), addi(T0, base, offset + 8), lwbrx(3, 0, T0);
	}
	call_host((uint32_t)(uintptr_t)jit_aid, l->aid, l->top - 3, l->aid == AID_IS ? l->class : 3);
	if (l->gives) mr(l->gives, 3);
	else if (l->aid != AID_TELL) cmplwi(3, 0);
	REGISTERS(ld, lfd);
#undef REGISTERS
	if (l->aid != AID_TELL && !l->gives) j.laters[l->out].at[l->out_at] = branch(true, EQUAL);
	point(jump(), l->back);
}
// Something aside, that branches are to go to, and which goes on where that's put in `back`.
static Later *new_aside(uint32_t aid, unsigned gives) {
	const bool leaves = aid != AID_TELL && !gives;
	const uint32_t out = leaves ? way_out() : 0;
	if (j.failed || j.later_count == LATERS || j.snap_count + 8 > SNAPS) return FAIL, &j.laters[0];
	Later *l = &j.laters[j.later_count++];
	*l = (Later){.what = ASIDE, .op = j.code->ops[j.ip].op, .top = j.top, .aid = (uint8_t)aid, .gives = (uint8_t)gives, .snaps = j.snap_count, .out = out};
	if (leaves) l->out_at = j.laters[out].ats++;
	if (aid == AID_SET) {
		for (uint32_t n = j.top - 3; n < j.top; n++) if (j.cell[n] && j.dirty[n]) j.snaps[j.snap_count++] = (Snap){(uint16_t)n, j.values[j.cell[n]]}, l->snap_count++;
	}
	for (unsigned n = 0; n < 32; n++) l->uses |= (uint32_t)(j.uses[n] != 0) << n, l->float_uses |= (uint32_t)(j.float_uses[n] != 0) << n;
	if (gives) l->uses &= ~(1u << gives);
	j.later_words += 60;
	return l;
}
static void write_laters(void) {
	// The conversions first, which add to the ways out.
	for (unsigned n = 0; n < j.later_count && !j.failed; n++) {
		Later *l = &j.laters[n];
		if (l->what == ASIDE) aside(l);
		if (l->what != INT_TO_FLOAT) continue;
		uint32_t base;
		int32_t offset;
		land(l->at[0]);
		cmplwi(T0, T_INT);
		j.laters[l->out].at[l->out_at] = branch(false, EQUAL);
		if (l->v.a) swap_word(T1, l->v.a);
		else address(&l->v, &base, &offset), addi(T1, base, offset + 4), lwbrx(T1, 0, T1);
		extsw(T1, T1), std_(T1, TRIP, R_SP), lfd(l->to, TRIP), fcfid(l->to, l->to);
		point(jump(), l->back);
	}
	for (unsigned n = 0; n < j.later_count && !j.failed; n++) {
		Later *l = &j.laters[n];
		if (l->what == INT_TO_FLOAT || l->what == ASIDE || !l->ats) continue;
#ifdef JIT_SIMULATED
		j.writing = 128 | l->op;
#endif
		if (l->what == LEFT) {
			land(l->at[0]), li(T2, l->resume), point(jump(), j.leave_too);
			continue;
		}
		for (uint32_t k = 0; k < l->ats; k++) land(l->at[k]);
		for (uint32_t k = 0; k < l->snap_count; k++) {
			const Snap *s = &j.snaps[l->snaps + k];
			if (!(s->v.place == IN_CELL && s->v.index == s->cell)) store(&s->v, FRAME_CELLS, (int32_t)cell_at(s->cell));
		}
		li(3, l->resume), li(FRAME_CELLS, l->top);
		point(jump(), j.leave);
	}
	j.later_count = j.later_words = j.snap_count = 0, j.last_ip = ~0u;
}
// Whether they have to be written now, for the first to be within its branch's reach.
static bool laters_due(void) {
	return j.later_count > LATERS - 40 || j.snap_count > SNAPS - 1200 || (j.later_count && j.laters[0].ats && here() - j.laters[0].at[0] + j.later_words > REACH);
}

// What's known of values, and finding out.
static void tag_of(uint32_t t, const Value *v) {
	uint32_t base;
	int32_t offset;
	if (v->tag != ANY) return li(t, v->tag);
	if (v->a) return srdi(t, v->a, 56);
	address(v, &base, &offset), lbz(t, offset, base);
}
static bool need(Value *v, uint32_t tag) {
	if (v->tag == tag) return true;
	if (v->tag != ANY) return leave(), false;
	tag_of(T0, v), cmplwi(T0, tag), leave_if(false, EQUAL);
	v->tag = (uint8_t)tag;
	return true;
}
// Its int, bool or pointer, of a value whose tag is known.
static unsigned int_of(Value *v) {
	uint32_t base;
	int32_t offset;
	if (v->i) return v->i;
	const unsigned r = general_register();
	v->i = (uint8_t)r;
	if (v->constant) li(r, v->tag == T_BOOL ? v->y != 0 : v->y);
	else if (v->a) {
		if (v->tag == T_OBJECT) srdi(T0, v->b, 32), swap_word(r, T0);
		else if (v->tag == T_BOOL) rotate64(0, r, v->a, 16, 56);
		else swap_word(r, v->a);
	} else {
		address(v, &base, &offset);
		if (v->tag == T_BOOL) lbz(r, offset + 1, base);
		else addi(T0, base, offset + (v->tag == T_OBJECT ? 8 : 4)), lwbrx(r, 0, T0);
	}
	return r;
}
static void kind_of(uint32_t t, const Value *v) {
	uint32_t base;
	int32_t offset;
	if (v->kind != NO_KIND) return li(t, v->kind);
	if (v->a) return swap_word(t, v->a);
	address(v, &base, &offset), addi(T0, base, offset + 4), lwbrx(t, 0, T0);
}
static bool need_kind(Value *v, uint32_t kind) {
	if (!need(v, T_OBJECT)) return false;
	if (v->kind == kind) return true;
	if (v->kind != NO_KIND) return leave(), false;
	kind_of(T1, v), cmplwi(T1, kind), leave_if(false, EQUAL);
	v->kind = kind;
	return true;
}
static void object_word(uint32_t t, uint32_t object, uint32_t offset) { addi(T0, object, (int32_t)offset), lwbrx(t, MEMORY, T0); }
static void compare_word(uint32_t r, uint32_t v) {
	if (v < 0x10000) cmplwi(r, v);
	else li(T0, v), cmplw(r, T0);
}
static unsigned slots_of(Value *v) {
	if (v->s) return v->s;
	const unsigned o = int_of(v), s = general_register();
	object_word(s, o, jit_layout.slots), add(s, s, MEMORY);
	return v->s = (uint8_t)s;
}
static uint32_t double_at(uint64_t bits) {
	for (uint32_t n = 0; n < j.double_count && n < 64; n++) if (j.doubles[n] == bits) return (uint32_t)(uintptr_t)(j.doubles + n);
	if ((uint32_t *)j.doubles - j.p < 100) return FAIL, 0;
	*--j.doubles = bits, j.double_count++, j.end = (uint32_t *)j.doubles;
	return (uint32_t)(uintptr_t)j.doubles;
}
static void load_double(uint32_t f, double d) {
	uint64_t bits;
	memcpy(&bits, &d, 8);
	const uint32_t p = double_at(bits);
	d_form(15, T1, 0, (int32_t)((p + 0x8000) >> 16)), d_form(50, f, T1, (int16_t)p);
}
static double constant_number(const Value *v) {
	double d = (int32_t)v->y;
	uint64_t bits = (uint64_t)v->y << 32 | v->x;
	if (v->tag == T_NUMBER) memcpy(&d, &bits, 8);
	return d;
}
// A number's 8 bytes on their way to a float register; gives where it's to be had.
static int32_t start_trip(const Value *v, int32_t by) {
	if (v->trip) return AHEAD + (v->trip - 1) * 8;
	uint32_t base;
	int32_t offset;
	if (NATIVE && v->place != NOWHERE) address(v, &base, &offset), ld(T1, offset + 8, base);
	else if (NATIVE) return std_(v->b, by, R_SP), by;
	else if (v->place != NOWHERE) address(v, &base, &offset), addi(T0, base, offset + 8), ldbrx(T1, 0, T0);
	else {
		srdi(T0, v->b, 32), swap_word(T1, T0), swap_word(T2, v->b);
		sldi(T2, T2, 32), low_half(T1, T1), or_(T1, T1, T2);
	}
	std_(T1, by, R_SP);
	return by;
}
// Loads a number into a float register: from where the value is, as this CPU has it, or by way of the stack.
static void load_number(uint32_t f, const Value *v, int32_t by) {
	uint32_t base;
	int32_t offset;
	if (NATIVE && !v->trip && v->place != NOWHERE) address(v, &base, &offset), d_form(50, f, base, offset + 8);
	else lfd(f, start_trip(v, by));
}
// The value as a number in a float register, whatever it was: a number, or an int if `ints`; the code leaves for
// anything else. `seen` is what kinds it had. Ints aren't known to be that after.
static unsigned number_of(Value *v, uint32_t seen, bool ints) {
	if (v->f && (ints || v->tag == T_NUMBER)) return v->f;
	if (v->constant && (v->tag == T_INT || v->tag == T_NUMBER)) {
		const unsigned f = float_register();
		load_double(f, constant_number(v));
		return v->f = (uint8_t)f;
	}
	if (v->tag == T_INT) {
		const unsigned i = int_of(v), f = float_register();
		extsw(T0, i), std_(T0, TRIP, R_SP), lfd(f, TRIP), fcfid(f, f);
		return v->f = (uint8_t)f;
	}
	if (v->tag != T_NUMBER) {
		if (v->tag != ANY) return leave(), F0;
		if (ints && (seen & 1 << T_INT || !seen) && !v->f) {
			const unsigned f = float_register();
			const uint32_t out = way_out();
			tag_of(T0, v), cmplwi(T0, T_NUMBER);
			if (j.failed || j.later_count == LATERS) return FAIL, f;
			const uint32_t at = branch(false, EQUAL);
			Later *l = &j.laters[j.later_count++];
			*l = (Later){.what = INT_TO_FLOAT, .at = {at}, .ats = 1, .out = out, .out_at = j.laters[out].ats++, .to = (uint8_t)f, .v = *v};
			j.later_words += 12;
			load_number(f, v, TRIP);
			l->back = here();
			return v->f = (uint8_t)f;
		}
		if (!need(v, T_NUMBER)) return F0;
		if (v->f) return v->f;
	}
	const unsigned f = float_register();
	load_number(f, v, TRIP);
	return v->f = (uint8_t)f;
}
// Both of an op's operands: the two trips then overlap.
static void numbers_of(Value *x, Value *y, uint32_t seen, bool ints_x, bool ints_y) {
	const bool both = x != y && !x->f && !y->f && !x->constant && !y->constant && x->tag != T_INT && y->tag != T_INT &&
		(x->tag == ANY || x->tag == T_NUMBER) && (y->tag == ANY || y->tag == T_NUMBER) &&
		!(ints_x && x->tag == ANY && (!(seen >> 8 & 0xff) || seen >> 8 & 1 << T_INT)) && !(ints_y && y->tag == ANY && (!(seen & 0xff) || seen & 1 << T_INT));
	if (both) {
		if (!need(x, T_NUMBER) || !need(y, T_NUMBER)) return;
		const unsigned f = float_register(), g = float_register();
		if (NATIVE) load_number(f, x, TRIP), load_number(g, y, TRIP_2);
		else {
			const int32_t from = start_trip(x, TRIP), and_from = start_trip(y, TRIP_2);
			lfd(f, from), lfd(g, and_from);
		}
		x->f = (uint8_t)f, y->f = (uint8_t)g;
		return;
	}
	number_of(x, seen >> 8 & 0xff, ints_x);
	if (!j.dead) number_of(y, seen & 0xff, ints_y);
}
static Value *new_number(unsigned f) {
	Value *v = fresh();
	v->tag = T_NUMBER, v->f = (uint8_t)f;
	return v;
}
static Value *new_int(unsigned r, uint32_t tag) {
	Value *v = fresh();
	v->tag = (uint8_t)tag, v->i = (uint8_t)r;
	return v;
}
// An int, or a number that's made one the way int() does.
static unsigned integer_of(Value *v, uint32_t seen, Value **result) {
	if (v->tag == ANY && seen & 1 << T_NUMBER && !(seen & 1 << T_INT)) { if (!need(v, T_NUMBER)) return T1; }
	else if (v->tag != T_NUMBER && !need(v, T_INT)) return T1;
	if (v->constant) {
		uint32_t n;
		if (!jit_whole(constant_number(v), &n)) return leave(), T1;
		*result = constant(T_INT, 0, n);
		return int_of(*result);
	}
	if (v->tag == T_INT) return *result = v, int_of(v);
	const unsigned f = number_of(v, 0, false), r = general_register();
	fctidz(F0, f), stfd(F0, TRIP), ld(r, TRIP, R_SP);
	// What doesn't fit comes out as the largest or the smallest there is, so its upper half plus 1 is that far off too.
	srdi(T1, r, 32), d_form(15, T1, T1, (int16_t)0x8000), addi(T1, T1, 1), cmplwi(T1, 1), leave_if(false, GREATER);
	return *result = new_int(r, T_INT), r;
}

// Slots. Those of any object at the same place in it may be this one's.
static void move_away(Value *v) {
	if (v->refs == v->held && v->used != j.now) place_none(v);
	else rescue(v);
}
static void change_slot(uint32_t slot) {
	for (unsigned n = 0; n < FIELDS; n++) if (j.fields[n].value && j.fields[n].slot == slot) forget_field(n);
	for (unsigned n = 1; n < j.highest; n++) {
		Value *v = &j.values[n];
		if ((v->refs || v->used == j.now) && v->place == IN_SLOT && v->index == slot) move_away(v);
	}
}
static void remember_field(Value *o, uint32_t slot, Value *v) {
	forget_field(j.next_field);
	o->refs++, o->held++, v->refs++;
	j.fields[j.next_field].object = id(o), j.fields[j.next_field].slot = slot, j.fields[j.next_field].value = id(v);
	j.next_field = (j.next_field + 1) % FIELDS;
}
static Value *in_slot(unsigned base, int32_t offset, uint32_t slot) {
	Value *v = fresh();
	v->place = IN_SLOT, v->base = (uint8_t)base, v->offset = offset, v->index = slot;
	j.uses[base]++;
	if (offset > 32700) FAIL;
	return v;
}
static Value *load_slot(Value *o, uint32_t slot) {
	if (!need(o, T_OBJECT)) return o;
	for (unsigned n = 0; n < FIELDS; n++) {
		if (!j.fields[n].value || j.fields[n].object != id(o) || j.fields[n].slot != slot) continue;
		Value *v = &j.values[j.fields[n].value];
		v->used = j.now;
		return v;
	}
	Value *v = in_slot(slots_of(o), (int32_t)(slot * VALUE), slot);
	remember_field(o, slot, v);
	return v;
}
// Leaves if the object is one the collector is done with, and it hasn't seen what's now put in there.
static bool allow(Value *o, Value *v, uint32_t seen) {
	if (o->stored || v->tag < T_STRING) return true;
	const unsigned p = int_of(o);
	uint32_t plain = 0;
	if (v->tag == ANY) {
		if (seen && !(seen >> T_STRING)) return tag_of(T0, v), cmplwi(T0, T_STRING), leave_if(false, LESS), true;
		tag_of(T0, v), cmplwi(T0, T_STRING), plain = branch(true, LESS);
	}
	Later *l = new_aside(AID_TELL, 0);
	object_word(T1, p, jit_layout.header);
	rlwinm(T0, T1, 0, 30, 31), cmplwi(T0, 3), l->at[l->ats++] = branch(true, EQUAL);
	l->to = (uint8_t)p, l->back = here();
	if (plain) land(plain);
	else o->stored = true;
	return true;
}
static void store_slot(Value *o, uint32_t slot, Value *v, uint32_t seen) {
	if (!need(o, T_OBJECT)) return;
	allow(o, v, seen);
	const unsigned s = slots_of(o);
	change_slot(slot);
	store(v, s, (int32_t)(slot * VALUE));
	remember_field(o, slot, v);
	// Better than a place on the stack that's soon another's.
	if (v->place == NOWHERE || (v->place == IN_CELL && !local_cell(v->index))) {
		place_none(v);
		v->place = IN_SLOT, v->base = (uint8_t)s, v->offset = (int32_t)(slot * VALUE), v->index = slot, j.uses[s]++;
	}
}
// Everything that's still in an object's, before any of them may change.
static void change_slots(void) {
	for (unsigned n = 0; n < FIELDS; n++) forget_field(n);
	for (unsigned n = 1; n < j.highest; n++) {
		Value *v = &j.values[n];
		if ((v->refs || v->used == j.now) && v->place == IN_SLOT) move_away(v);
	}
}
// Everything that's still in an array's memory, before a value of one changes.
static void change_elements(void) {
	for (unsigned n = 1; n < j.highest; n++) {
		Value *v = &j.values[n];
		if ((v->refs || v->used == j.now) && v->place == IN_ELEMENT) move_away(v);
	}
}
// The address of an array's or a vector's value.
static bool element_of(Value *o, Value *index, bool vector, unsigned *at) {
	if (!need(index, T_INT) || !need_kind(o, vector ? jit_layout.vector : jit_layout.array)) return false;
	const unsigned p = int_of(o), n = int_of(index), e = general_register();
	if (!vector) object_word(T1, p, jit_layout.array_sparse), cmplwi(T1, 0), leave_if(false, EQUAL);
	object_word(T1, p, vector ? jit_layout.vector_count : jit_layout.array_count), cmplw(n, T1), leave_if(false, LESS);
	object_word(T1, p, vector ? jit_layout.vector_at : jit_layout.array_at);
	rlwinm(T0, n, 4, 0, 27), add(T1, T1, T0), add(e, T1, MEMORY);
	if (!vector) lbz(T0, 0, e), cmplwi(T0, jit_layout.array_hole), leave_if(true, EQUAL);
	*at = e;
	return true;
}

// Going somewhere else.
static bool is_eligible(uint32_t n) { return j.shapes[n] != NULL; }
static bool known_same(const Value *a, const Value *b) { return a->tag == b->tag; }
// Whether a block may be given the value on top in registers: a number, an int or a bool, or as it is in memory.
static bool carries(const Shape *s) { return s && (!s->made || s->carried >= 0); }
static void settle_for(uint32_t target, uint32_t top, bool but_last) {
	for (uint32_t n = 0; n < j.code->cells && n < CELLS; n++) {
		if (!j.cell[n] || !j.dirty[n]) continue;
		const bool local = local_cell(n);
		if (local ? !live_at(target, n) : n >= top) continue;
		if (but_last && !local && n + 1 == top) continue;
		settle(n);
	}
}
// Before an op that may go to `target`, once it has taken `less` values: has the one that's then on top as the block wants it.
static void prepare(uint32_t target, uint32_t less) {
	if (j.dead || target >= j.code->count) return;
	const uint32_t top = j.top - less;
	Shape *s = j.shapes[target];
	if (!s || !top || local_cell(top - 1)) return;
	const uint32_t n = top - 1;
	if (!s->made) {
		if (!j.cell[n] || !j.dirty[n]) return;
		Value *v = get(n);
		if (v->tag == T_NUMBER) number_of(v, 0, false);
		else if (v->tag == T_INT || v->tag == T_BOOL) int_of(v);
		else whole_of(v);
		return;
	}
	if (s->carried < 0) return;
	const Value *want = &s->of[s->carried].v;
	Value *v = get(n);
	if (want->tag != ANY) {
		if (!need(v, want->tag)) return;
		if (want->tag == T_NUMBER) number_of(v, 0, false);
		else int_of(v);
	} else {
		whole_of(v);
	}
}
// Adds what's known here to what the block at `target` may count on. The value on top goes in the same registers from
// everywhere; that takes instructions, which are to be on the way there only.
static void arrive(uint32_t target) {
	Shape *s = j.shapes[target];
	if (!s->made) {
		s->made = true, s->count = 0, s->carried = -1;
		for (uint32_t n = 0; n < j.code->cells && n < CELLS && s->count < SHAPES; n++) {
			if (!j.cell[n]) continue;
			const Value *v = &j.values[j.cell[n]];
			const bool local = local_cell(n);
			if (local ? !live_at(target, n) : n >= j.top) continue;
			const bool carried = !local && n + 1 == j.top && j.dirty[n];
			if (!carried && v->constant) continue;
			if (carried) s->carried = (int)s->count;
			s->of[s->count].cell = (uint16_t)n, s->of[s->count++].v = *v;
		}
		if (s->carried >= 0) {
			// Only one shape of it.
			Value *v = &s->of[s->carried].v;
			if (v->tag == T_NUMBER) v->i = v->a = v->b = 0;
			else if (v->tag == T_INT || v->tag == T_BOOL) v->f = v->a = v->b = 0;
			else v->i = v->f = 0, v->tag = ANY;
			v->s = 0, v->constant = false;
		} else if (j.top && !local_cell(j.top - 1) && j.cell[j.top - 1] && j.dirty[j.top - 1]) FAIL;
		return;
	}
	uint32_t kept = 0;
	const Value *top = NULL;
	if (s->carried >= 0) {
		const Value *want = &s->of[s->carried].v;
		const Value *v = &j.values[j.cell[j.top - 1]];
		top = want;
		if (want->tag == T_NUMBER) fmr(want->f, v->f);
		else if (want->tag != ANY) mr(want->i, v->i);
		else if (want->a == v->b && want->b == v->a) mr(T0, v->a), mr(want->b, v->b), mr(want->a, T0);
		else if (want->a == v->b) mr(want->b, v->b), mr(want->a, v->a);
		else mr(want->a, v->a), mr(want->b, v->b);
	} else if (j.top && !local_cell(j.top - 1) && j.dirty[j.top - 1] && j.cell[j.top - 1]) FAIL;
	for (uint32_t n = 0; n < s->count; n++) {
		Value *v = &s->of[n].v;
		if (!j.cell[s->of[n].cell]) continue;
		const Value *w = &j.values[j.cell[s->of[n].cell]];
		if (v->kind != w->kind) v->kind = NO_KIND;
		if (v->class != w->class) v->class = 0;
		if (v->table != w->table) v->table = 0;
		if (v->class_or_null != w->class_or_null || v->below != w->below) v->class_or_null = 0;
		v->stored &= w->stored;
		if (s->carried == (int)n) { if (kept != n) s->of[kept] = s->of[n]; s->carried = (int)kept++; top = &s->of[kept - 1].v; continue; }
#define TAKEN(r) (top && (r) && ((r) == top->i || (r) == top->a || (r) == top->b))
		if (!known_same(v, w)) v->tag = ANY, v->i = v->f = 0;
		if (v->i != w->i || TAKEN(v->i)) v->i = 0;
		if (v->f != w->f || (top && v->f && v->f == top->f)) v->f = 0;
		if (v->a != w->a || v->b != w->b || TAKEN(v->a) || TAKEN(v->b)) v->a = v->b = 0;
		if (v->s != w->s || TAKEN(v->s)) v->s = 0;
#undef TAKEN
		if (kept != n) s->of[kept] = s->of[n];
		kept++;
	}
	s->count = kept;
}
// At the start of a block that has one.
static void begin_from(const Shape *s) {
	for (uint32_t n = 0; n < s->count; n++) {
		Value *v = fresh();
		const Value *from = &s->of[n].v;
		*v = *from;
		v->used = j.now, v->refs = 1, v->held = 0, v->constant = false, v->trip = 0, v->place = NOWHERE, v->base = 0, v->index = 0, v->offset = 0;
		const uint32_t c = s->of[n].cell;
		if (s->carried != (int)n) v->place = IN_CELL, v->index = c;
		j.cell[c] = id(v), j.dirty[c] = s->carried == (int)n;
		if (v->i) j.uses[v->i]++;
		if (v->a) j.uses[v->a]++, j.uses[v->b]++;
		if (v->s) j.uses[v->s]++;
		if (v->f) j.float_uses[v->f]++;
	}
	j.version++;
}
static void fix(uint32_t at, uint32_t target) {
	if (j.fix_count == FIXES) { FAIL; return; }
	j.fixes[j.fix_count].at = at, j.fixes[j.fix_count++].target = target;
}
static bool skipped; // whether the op after was done with the one before
static void check_time(uint32_t target, uint32_t from) {
	if (target > from || j.dead) return;
	lwz(T2, COUNTER_AT, R_SP), lwbrx(T0, 0, T2), cmplwi(T0, TIMEOUT_ACTIONS - 1), leave_if(false, LESS);
}
static void count_time(void) { lwz(T2, COUNTER_AT, R_SP), lwbrx(T1, 0, T2), addi(T1, T1, 1), stwbrx(T1, 0, T2); }
// Goes to an op, when a bit of the condition register is as said.
static void go(uint32_t target, uint32_t bit, bool when) {
	if (j.dead) return;
	if (target >= j.code->count) { FAIL; return; }
	const bool eligible = is_eligible(target);
	settle_for(target, j.top, carries(j.shapes[target]));
	// Counted whether it's taken or not, as in jit.c.
	if (target <= j.ip + skipped) count_time();
	if (eligible) {
		Shape *s = j.shapes[target];
		// Whether there's something to do on the way.
		bool moves = false;
		if (s->made && s->carried >= 0) {
			const Value *want = &s->of[s->carried].v, *v = &j.values[j.cell[j.top - 1]];
			moves = want->tag == T_NUMBER ? want->f != v->f : want->tag != ANY ? want->i != v->i : want->a != v->a || want->b != v->b;
		}
		if (moves && bit != ALWAYS) {
			const uint32_t past = branch(!when, bit);
			arrive(target);
			fix(jump(), target);
			land(past);
			return;
		}
		arrive(target);
	}
	if (bit == ALWAYS || j.near) fix(branch(when, bit), target);
	else {
		const uint32_t past = branch(!when, bit);
		fix(jump(), target), land(past);
	}
	if (bit == ALWAYS) j.dead = true;
}
// Before an op that decides on something: what the branch after it wants, if it's done with it.
static bool with_branch(const JitOp *next, bool next_starts) {
	return !next_starts && (next->op == J_IF_TRUE || next->op == J_IF_FALSE);
}
static void prepare_branch(const JitOp *next, bool next_starts, uint32_t less) {
	if (with_branch(next, next_starts)) check_time(next->a, j.ip + 1), prepare(next->a, less);
}
// A comparison's result, for which its operands go: straight into the branch after it, if there's one.
static void condition(uint32_t bit, bool when, const JitOp *next, bool next_starts, uint32_t operands) {
	if (j.dead) return;
	if (with_branch(next, next_starts)) {
		while (operands--) drop();
		skipped = true;
		go(next->a, bit, (next->op == J_IF_TRUE) == when);
		return;
	}
	const unsigned r = general_register(); // which doesn't touch the condition register
	while (operands--) drop();
	li(r, 1);
	const uint32_t yes = branch(when, bit);
	li(r, 0);
	land(yes);
	push(new_int(r, T_BOOL));
}
// Whether it's true, as a bit of the condition register that's set if it isn't.
static void truth_of(Value *v, uint32_t seen) {
	if (v->tag == ANY && seen && !(seen & (seen - 1))) {
		uint32_t tag = 0;
		while (!(seen >> tag & 1)) tag++;
		if (tag != T_NUMBER && tag != T_STRING && !need(v, tag)) return;
	}
	if (v->tag == T_BOOL || v->tag == T_INT) cmplwi(int_of(v), 0);
	else if (v->tag <= T_NULL) cmplw(T0, T0);
	else if (v->tag == T_OBJECT) cmplwi(R_SP, 0);
	else if (v->tag != ANY) leave();
	else {
		uint32_t base;
		int32_t offset;
		if (!v->a && v->place == NOWHERE) { FAIL; return; }
		tag_of(T1, v);
		li(T0, 0), cmplwi(T1, T_NULL);
		const uint32_t nothing = branch(false, GREATER);
		li(T0, 1), cmplwi(T1, T_OBJECT);
		const uint32_t object = branch(true, EQUAL);
		cmplwi(T1, T_BOOL);
		const uint32_t other = branch(false, EQUAL);
		if (v->a) rotate64(0, T0, v->a, 16, 56);
		else address(v, &base, &offset), lbz(T0, offset + 1, base);
		const uint32_t done = jump();
		land(other);
		cmplwi(T1, T_INT), leave_if(false, EQUAL);
		if (v->a) mr(T0, v->a);
		else address(v, &base, &offset), lwz(T0, offset + 4, base);
		land(nothing), land(object), land(done);
		cmplwi(T0, 0);
	}
}
static void compare(const JitOp *o, const JitOp *next, bool next_starts) {
	Value *x = entry(1), *y = entry(0);
	const bool equal = o->op == J_EQ || o->op == J_STRICT_EQ;
	uint32_t p = o->c >> 8 & 0xff, q = o->c & 0xff;
	const uint32_t numeric = 1 << T_INT | 1 << T_NUMBER, nothing = 1 << T_UNDEFINED | 1 << T_NULL;
	prepare_branch(next, next_starts, 2);
	if (x->tag != ANY) p = 1u << x->tag;
	if (y->tag != ANY) q = 1u << y->tag;
	if (equal && ((x->tag <= T_NULL) || (y->tag <= T_NULL))) {
		const bool first = x->tag <= T_NULL;
		Value *v = first ? y : x;
		if (o->op == J_STRICT_EQ) {
			tag_of(T1, v), cmplwi(T1, first ? x->tag : y->tag);
			return condition(EQUAL, true, next, next_starts, 2);
		}
		if (v->tag == T_OBJECT && v->kind == NO_KIND) kind_of(T1, v), li(T0, jit_layout.odd), logic(536, T0, T0, T1), rlwinm(T0, T0, 0, 31, 31), cmplwi(T0, 0), leave_if(false, EQUAL);
		else if (v->tag == T_OBJECT) { if (v->kind < 32 && jit_layout.odd >> v->kind & 1) return leave(); }
		tag_of(T2, v);
		if (v->tag == ANY) {
			cmplwi(T2, T_OBJECT);
			const uint32_t plain = branch(false, EQUAL);
			kind_of(T1, v), li(T0, jit_layout.odd), logic(536, T0, T0, T1), rlwinm(T0, T0, 0, 31, 31), cmplwi(T0, 0), leave_if(false, EQUAL);
			land(plain);
		}
		cmplwi(T2, T_NULL);
		return condition(GREATER, false, next, next_starts, 2);
	}
	// One kind each was seen, or is known: it's taken to be that. Equality of what's not numbers goes by two of a kind.
	if (equal && (p == q) && (p == 1 << T_BOOL || p == 1 << T_OBJECT)) {
		const uint32_t tag = p == 1 << T_BOOL ? T_BOOL : T_OBJECT;
		if (!need(x, tag) || !need(y, tag)) return;
		if (tag == T_OBJECT) {
			Value *of[] = {x, y};
			for (int n = 0; n < 2; n++) {
				if (of[n]->kind != NO_KIND) { if (of[n]->kind < 32 && jit_layout.odd >> of[n]->kind & 1) return leave(); }
				else kind_of(T1, of[n]), li(T0, jit_layout.odd), logic(536, T0, T0, T1), rlwinm(T0, T0, 0, 31, 31), cmplwi(T0, 0), leave_if(false, EQUAL);
			}
		}
		const unsigned a = int_of(x), b = int_of(y);
		cmplw(a, b);
		return condition(EQUAL, true, next, next_starts, 2);
	}
	if (equal && ((p | q) & nothing)) {
		// An object or nothing against the like: strictly, only the same will do.
		const bool strict = o->op == J_STRICT_EQ;
		if (((p | q) & ~(nothing | 1u << T_OBJECT)) || !p || !q) return leave();
		whole_of(x), whole_of(y);
		// Both 0 for undefined and 1 for null, or if it isn't strict 0 for either.
		tag_of(T1, x), tag_of(T2, y);
		cmplwi(T1, T_OBJECT);
		const uint32_t plain_x = branch(false, EQUAL);
		kind_of(T1, x), li(T0, jit_layout.odd), logic(536, T0, T0, T1), rlwinm(T0, T0, 0, 31, 31), cmplwi(T0, 0), leave_if(false, EQUAL);
		li(T1, T_OBJECT);
		land(plain_x);
		cmplwi(T2, T_OBJECT);
		const uint32_t plain_y = branch(false, EQUAL);
		// T2 is in use, but what kind_of() needs isn't it.
		kind_of(T1, y), li(T0, jit_layout.odd), logic(536, T0, T0, T1), rlwinm(T0, T0, 0, 31, 31), cmplwi(T0, 0), leave_if(false, EQUAL);
		tag_of(T1, x);
		land(plain_y);
		// Anything that's neither is the interpreter's.
		uint32_t fine[2], n = 0;
		cmplwi(T1, T_NULL), fine[n++] = branch(false, GREATER), cmplwi(T1, T_OBJECT), leave_if(false, EQUAL), land(fine[0]);
		cmplwi(T2, T_NULL), fine[1] = branch(false, GREATER), cmplwi(T2, T_OBJECT), leave_if(false, EQUAL), land(fine[1]);
		if (!strict) {
			// Undefined is as good as null.
			cmplwi(T1, 0), fine[0] = branch(false, EQUAL), li(T1, T_NULL), land(fine[0]);
			cmplwi(T2, 0), fine[1] = branch(false, EQUAL), li(T2, T_NULL), land(fine[1]);
		}
		cmplw(T1, T2);
		const uint32_t differ = branch(false, EQUAL);
		cmplwi(T1, T_OBJECT);
		const uint32_t object = branch(true, EQUAL);
		cmplw(T0, T0);
		const uint32_t done = jump();
		land(object);
		srdi(T0, x->b, 32), srdi(T1, y->b, 32), cmplw(T0, T1);
		land(differ), land(done);
		return condition(EQUAL, true, next, next_starts, 2);
	}
	if ((p | q) & ~numeric) return leave();
	if (p == 1 << T_INT && q == 1 << T_INT) {
		if (!need(x, T_INT) || !need(y, T_INT)) return;
		if (y->constant && (int32_t)y->y >= -32768 && (int32_t)y->y <= 32767) cmpwi(int_of(x), (int32_t)y->y);
		else {
			const unsigned a = int_of(x), b = int_of(y);
			cmpw(a, b);
		}
	} else {
		numbers_of(x, y, p << 8 | q, true, true);
		if (j.dead) return;
		fcmpu(x->f, y->f);
	}
	uint32_t bit = o->op == J_LT ? LESS : o->op == J_GT ? GREATER : EQUAL;
	// With a number that isn't one, neither is true, so "not greater" won't do.
	if (o->op == J_LE || o->op == J_GE) {
		put(19u << 26 | ODD << 21 | (o->op == J_LE ? LESS : GREATER) << 16 | EQUAL << 11 | 449 << 1);
		bit = ODD;
	}
	condition(bit, true, next, next_starts, 2);
}
// Starts the trip of a number that's soon needed, if there's a place for it.
static void send_ahead(Value *v) {
	if (v->f || v->constant || v->trip || (v->tag != ANY && v->tag != T_NUMBER) || (v->place == NOWHERE && !v->a)) return;
	// One that's in memory is loaded from there when it's needed.
	if (NATIVE && v->place != NOWHERE) return;
	for (unsigned n = 0; n < TRIPS; n++) {
		Value *of = &j.values[j.trips[n].value];
		if (of->trip == n + 1 && of->refs && !of->f && j.now - j.trips[n].now < 40) continue;
		if (of->trip == n + 1) of->trip = 0;
		start_trip(v, AHEAD + (int32_t)n * 8);
		v->trip = (uint8_t)(n + 1), j.trips[n].value = id(v), j.trips[n].now = j.now;
		return;
	}
}
// Before a wait for numbers: starts the trips of those that the ops after this one calculate with, so that all wait at
// once. This op takes so many values, and gives one or none.
static void look_ahead(uint32_t taken, bool gives) {
	enum { FAR = 40, HIGH = 8, CHANGES = 12, WHOLE = ~0u };
	const JitCode *code = j.code;
	if (j.top < taken) return;
	// What's on the stack by then, above the cells below `from`: a value there is now, or a slot of one, or a slot of an
	// object in a slot of one, or nothing known.
	struct { Value *v; uint32_t slot, in; } stack[HIGH];
	uint32_t from = j.top - taken, high = 0, locals[CHANGES], local_count = 0, slots[CHANGES], slot_count = 0;
	if (gives) stack[0].v = NULL, high = 1;
	for (uint32_t ip = j.ip + 1; ip < code->count && ip < j.ip + FAR && !j.blocks[ip]; ip++) {
		const JitOp *o = &code->ops[ip];
		uint32_t needs = 0, takes = 0; // `needs`: a bit for each that it takes, from the top, that's always been a number
		Value *puts = NULL;
		uint32_t slot = WHOLE, in = WHOLE;
		bool changed = false;
		switch (o->op) {
		case J_KILL: continue;
		case J_CONST: case J_DOUBLE: break;
		case J_GET_LOCAL: case J_LOCAL_SLOT: case J_LOCAL_SLOT_SLOT:
			for (uint32_t n = 0; n < local_count; n++) changed |= locals[n] == o->a;
			if (changed || o->a >= CELLS || !(j.cell[o->a] || o->op == J_GET_LOCAL)) break;
			puts = get(o->a);
			if (o->op != J_GET_LOCAL) slot = o->b;
			if (o->op == J_LOCAL_SLOT_SLOT) in = o->c;
			for (uint32_t n = 0; n < slot_count; n++) if (slots[n] == slot || slots[n] == in) puts = NULL;
			if (puts && slot != WHOLE && puts->tag != T_OBJECT) puts = NULL;
			break;
		case J_ADD: case J_SUB: case J_MUL: case J_DIV: case J_LT: case J_LE: case J_GT: case J_GE:
			needs = ((o->c >> 8 & 0xff) == 1 << T_NUMBER) << 1 | ((o->c & 0xff) == 1 << T_NUMBER), takes = 2;
			break;
		case J_NEG: case J_MATH: case J_TO_DOUBLE: needs = (o->c & 0xff) == 1 << T_NUMBER, takes = 1; break;
		case J_SET_LOCAL: case J_STORE_LOCAL:
			if (local_count == CHANGES) return;
			locals[local_count++] = o->a, takes = 1;
			break;
		case J_SET_SLOT: case J_SET_SLOT_LOCAL:
			if (slot_count == CHANGES) return;
			slots[slot_count++] = o->op == J_SET_SLOT ? o->a : o->b, takes = o->op == J_SET_SLOT ? 2 : 1;
			break;
		default: return;
		}
		for (uint32_t n = 0; n < takes; n++) {
			Value *v = NULL;
			uint32_t of = WHOLE, in_that = WHOLE;
			if (high) high--, v = stack[high].v, of = stack[high].slot, in_that = stack[high].in;
			else if (!from--) return;
			else if (j.cell[from]) v = &j.values[j.cell[from]];
			if (!(needs >> n & 1) || !v) continue;
			// Objects take registers, and nothing that this op is about may lose its own for them.
			if (registers_to_have() < (of == WHOLE ? 6 : in_that == WHOLE ? 8 : 10)) return;
			if (of != WHOLE) v = load_slot(v, of);
			if (in_that != WHOLE) {
				if (v->tag != T_OBJECT && v->tag != ANY) continue;
				v = load_slot(v, in_that);
			}
			send_ahead(v);
			if (j.failed) return;
		}
		if (o->op == J_SET_LOCAL || o->op == J_SET_SLOT || o->op == J_SET_SLOT_LOCAL) continue;
		if (high == HIGH) return;
		stack[high].v = puts, stack[high].slot = slot, stack[high++].in = in;
	}
}
static void arithmetic(const JitOp *o) {
	Value *x = entry(1), *y = entry(0);
	uint32_t p = x->tag != ANY ? 1u << x->tag : o->c >> 8 & 0xff, q = y->tag != ANY ? 1u << y->tag : o->c & 0xff;
	const uint32_t is_int = 1 << T_INT, is_number = 1 << T_NUMBER;
	if ((p | q) & ~(is_int | is_number)) return leave();
	const bool whole = o->op != J_DIV && o->op != J_MOD;
	if ((p == is_int && q == is_int && whole) || o->op == J_MOD) {
		if (!need(x, T_INT) || !need(y, T_INT)) return;
		const unsigned a = int_of(x), b = int_of(y), r = o->op == J_MOD ? 0 : general_register();
		if (o->op == J_MOD) {
			// Of positive ones only: a negative one can come out as -0.
			const unsigned f = float_register();
			cmpwi(a, 0), leave_if(true, LESS), cmpwi(b, 0), leave_if(false, GREATER);
			x_form(491, T0, a, b), x_form(235, T0, T0, b), sub(T0, a, T0);
			extsw(T0, T0), std_(T0, TRIP, R_SP), lfd(f, TRIP), fcfid(f, f);
			drop(), drop(), push(new_number(f));
			return;
		}
		extsw(T1, a), extsw(T2, b);
		if (o->op == J_ADD) add(T1, T1, T2);
		else if (o->op == J_SUB) sub(T1, T1, T2);
		else x_form(233, T1, T1, T2);
		extsw(T2, T1), cmpd(T1, T2), leave_if(false, EQUAL);
		mr(r, T1);
		drop(), drop(), push(new_int(r, T_INT));
		return;
	}
	// Two ints would give an int. Where each may be either, that's seen to as it runs: the interpreter takes two ints, and
	// one int with a number is made a number too (a physics engine's sums, of numbers some of which are whole).
	const bool either = whole && x->tag == ANY && y->tag == ANY && p & is_int && q & is_int && p != is_int && q != is_int && x != y;
	// Else one has to be known to be a number, the one that never was anything else if there is one.
	const bool strict_x = !either && whole && x->tag != T_NUMBER && y->tag != T_NUMBER && x->tag != T_INT && (y->tag == T_INT || p == is_number || q != is_number);
	const bool strict_y = !either && whole && x->tag != T_NUMBER && y->tag != T_NUMBER && !strict_x;
	// Whether both are ints, for the result to be one too.
	Value *ints = NULL;
	if (either) {
		const unsigned g = general_register();
		ints = new_int(g, T_INT);
		li(g, 0), tag_of(T0, x), cmplwi(T0, T_INT);
		const uint32_t past = branch(false, EQUAL);
		tag_of(T0, y), cmplwi(T0, T_INT);
		const uint32_t past_too = branch(false, EQUAL);
		li(g, 1);
		land(past), land(past_too);
		if (j.dead || j.failed) return;
	}
	if (!(x->f || x->constant) || !(y->f || y->constant)) look_ahead(2, true);
	numbers_of(x, y, p << 8 | q, !strict_x, !strict_y);
	if (j.dead) return;
	const unsigned r = float_register();
	if (o->op == J_MUL) mul_f(r, x->f, y->f);
	else if (o->op == J_DIV) {
		// What's whole becomes an int, which the interpreter sees to.
		div_f(r, x->f, y->f), fctidz(F0, r), fcfid(F0, F0), fcmpu(F0, r), leave_if(true, EQUAL);
	} else if (o->op == J_ADD) add_f(r, x->f, y->f);
	else sub_f(r, x->f, y->f);
	drop(), drop(), push(new_number(r));
	if (!ints) return;
	// In its cell, as a number unless both were ints and it's one that an int holds, as the interpreter has it.
	const uint32_t c = j.top - 1;
	Value *v = entry(0);
	settle(c);
	if (j.failed) return;
	cmplwi(ints->i, 0);
	const uint32_t number = branch(true, EQUAL);
	fctidz(F0, r), stfd(F0, TRIP), ld(T1, TRIP, R_SP), extsw(T2, T1), cmpd(T1, T2);
	const uint32_t too_big = branch(false, EQUAL);
	std_(T1, TRIP, R_SP), lfd(F0, TRIP), fcfid(F0, F0), fcmpu(F0, r);
	const uint32_t not_whole = branch(false, EQUAL);
	li(T0, T_INT), stb(T0, (int32_t)cell_at(c), FRAME_CELLS);
	addi(T0, FRAME_CELLS, (int32_t)cell_at(c) + 4), stwbrx(T1, 0, T0);
	land(number), land(too_big), land(not_whole);
	// Its kind is then only in memory.
	drop_f(v), v->tag = ANY;
}
// Values that only some registers have, before a function of the host's changes them.
static void settle_registers(void) {
	for (unsigned n = 1; n < j.highest; n++) {
		Value *v = &j.values[n];
		if (!v->refs) continue;
		const bool kept = (!v->i || v->i >= KEPT_FROM) && (!v->a || (v->a >= KEPT_FROM && v->b >= KEPT_FROM)) && (!v->s || v->s >= KEPT_FROM) &&
			(!v->f || v->f >= KEPT_FROM) && !(v->place >= IN_SLOT && v->base < KEPT_FROM);
		if (!kept) strip((uint16_t)n);
	}
}
static void call(const JitOp *o) {
	const uint32_t cell = j.top - 1 - o->b;
	if (j.top < o->b + 1) { FAIL; return; }
	// Everything goes in memory, for the interpreter if it's left there.
	for (uint32_t n = 0; n < j.top; n++) if (wanted(n, j.ip)) settle(n);
	if (o->c > o->b + 1) li(T0, 0);
	for (uint32_t n = o->b + 1; n < o->c; n++) std_(T0, (int32_t)cell_at(cell + n), FRAME_CELLS);
	// Of what's in registers and objects only what's known of it stays.
	for (unsigned n = 0; n < FIELDS; n++) forget_field(n);
	for (uint32_t n = 0; n < CELLS; n++) if (j.cell[n] && (n >= cell || j.dirty[n])) clear_cell(n);
	for (unsigned n = 1; n < j.highest; n++) {
		Value *v = &j.values[n];
		if (!v->refs) continue;
		uint32_t c = 0;
		while (c < cell && j.cell[c] != n) c++;
		if (c == cell) { FAIL; return; }
		drop_all(v), v->place = IN_CELL, v->index = c;
	}
	j.top = cell, j.version++;
	x_form(339, T0, 8, 0), stw(T0, LINK_AT, R_SP), stw(FRAME_CELLS, TRIP, R_SP); // mflr
	li(T1, (uint32_t)(uintptr_t)&j.shared->called[o->a]), lwz(3, 0, T1);
	lwz(6, DEPTH_AT, R_SP), addi(6, 6, 1), lwz(7, COUNTER_AT, R_SP);
	addi(FRAME_CELLS, FRAME_CELLS, (int32_t)cell_at(cell));
	const uint32_t from = jump();
	point(from, j.start), j.base[from] |= 1; // bl
	lwz(T0, LINK_AT, R_SP), x_form(467, T0, 8, 0), lwz(FRAME_CELLS, TRIP, R_SP);
	srdi(T0, 3, 32), cmpwi(T0, -1);
	if (j.later_count == LATERS) { FAIL; return; }
	Later *l = &j.laters[j.later_count++];
	*l = (Later){.what = LEFT, .op = J_CALL, .resume = j.code->resume[j.ip], .ats = 1};
	l->at[0] = branch(false, EQUAL), j.later_words += 4;
	get(j.top++); // which has what it gives
}
static void maths(const JitOp *o) {
	Value *v = entry(0);
	if (!v->f && !v->constant) look_ahead(1, true);
	number_of(v, o->c & 0xff, true);
	if (j.dead) return;
	const unsigned f = v->f;
	if (o->a >= M_CALLED) {
		drop();
		settle_registers();
		fmr(1, f), li(3, o->a);
		call_host((uint32_t)(uintptr_t)jit_math, NO_AID, 0, 0);
		const unsigned r = float_register();
		fmr(r, 1);
		push(new_number(r));
		return;
	}
	const unsigned r = float_register();
	switch (o->a) {
	case M_SQRT: f_form(22, r, 0, f); break;
	case M_ABS: f_form(264, r, 0, f); break;
	default: {
		// As in xenon/rounding.h: from 2^52 on they're whole already, and 0 keeps its sign.
		const unsigned from = o->a == M_ROUND ? float_register() : f;
		if (o->a == M_ROUND) load_double(F1, 0.5), add_f(from, f, F1);
		fmr(r, from);
		f_form(264, F1, 0, from), load_double(F2, 4503599627370496.0), fcmpu(F1, F2);
		const uint32_t large = branch(false, LESS);
		fctidz(r, from), fcfid(r, r), fcmpu(r, from);
		const uint32_t fine = branch(false, o->a == M_CEIL ? LESS : GREATER);
		load_double(F1, 1.0);
		if (o->a == M_CEIL) add_f(r, r, F1);
		else sub_f(r, r, F1);
		land(fine);
		load_double(F1, 0), fcmpu(r, F1);
		const uint32_t some = branch(false, EQUAL);
		mul_f(r, from, F1);
		land(some), land(large);
		if (o->a == M_ROUND) j.float_uses[from]--;
	}
	}
	drop(), push(new_number(r));
}
// Makes a value what a variable of a type wants; false if the code can't go on. NULL if it's a new one's that's needed.
static Value *converted(Value *v, uint32_t to, uint32_t class, uint32_t other, uint32_t seen) {
	Value *w = v;
	switch (to) {
	case J_TO_INT: integer_of(v, seen, &w); break;
	case J_TO_UINT: {
		const unsigned r = integer_of(v, seen, &w);
		if (!j.dead) cmpwi(r, 0), leave_if(true, LESS);
		break;
	}
	case J_TO_DOUBLE:
		if (v->tag == T_NUMBER) break;
		if (v->tag == T_INT && v->constant) {
			const double d = constant_number(v);
			uint64_t bits;
			memcpy(&bits, &d, 8);
			return constant(T_NUMBER, (uint32_t)bits, (uint32_t)(bits >> 32));
		}
		if (v->tag == ANY && seen && !(seen & 1 << T_INT)) { need(v, T_NUMBER); break; }
		number_of(v, seen, true);
		// The same registers, as another value: this one is a number for sure.
		if (!j.dead) j.float_uses[v->f]++, w = new_number(v->f);
		break;
	case J_TO_BOOL: {
		if (v->tag == T_BOOL) break;
		truth_of(v, seen);
		if (j.dead) break;
		const unsigned r = general_register();
		li(r, 0);
		const uint32_t no = branch(true, EQUAL);
		li(r, 1), land(no);
		w = new_int(r, T_BOOL);
		break;
	}
	case J_TO_CLASS: {
		const uint32_t nothing = 1 << T_NULL, undefined = 1 << T_UNDEFINED;
		if (v->tag == T_NULL || (!class && v->tag != ANY && v->tag > T_NULL) || (class == A_STRING && v->tag == T_STRING)) break;
		if (v->tag == T_UNDEFINED) return constant(T_NULL, 0, 0);
		if (v->tag != ANY && v->tag != T_OBJECT) { leave(); break; }
		if (class && (v->class == class || (other && v->class == other) || (v->class_or_null == class && (!v->below || v->below == other)))) break;
		if (v->tag == ANY && seen & undefined && !(seen & ~undefined)) { need(v, T_UNDEFINED); return j.dead ? v : constant(T_NULL, 0, 0); }
		if (!class) { tag_of(T0, v), cmplwi(T0, T_UNDEFINED), leave_if(true, EQUAL); break; }
		if (class == A_STRING) {
			if (v->tag == ANY && seen && !(seen & ~(1u << T_STRING))) { need(v, T_STRING); break; }
			if (v->tag != ANY) { leave(); break; }
			tag_of(T0, v), cmplwi(T0, T_NULL);
			const uint32_t null = branch(true, EQUAL);
			cmplwi(T0, T_STRING), leave_if(false, EQUAL), land(null);
			break;
		}
		if (v->tag == ANY && !(seen & nothing) && seen & 1 << T_OBJECT) { if (!need(v, T_OBJECT)) break; }
		uint32_t is_null = 0, right = 0;
		uint32_t base;
		int32_t offset;
		if (v->tag == T_OBJECT) int_of(v);
		// Of a class that's below it, for all that's known.
		const uint32_t out = way_out();
		Later *l = new_aside(AID_IS, 0);
		l->class = class, l->v = *v;
		if (v->tag == T_OBJECT) mr(T1, v->i);
		else {
			tag_of(T0, v), cmplwi(T0, T_NULL), is_null = branch(true, EQUAL), cmplwi(T0, T_OBJECT);
			if (j.laters[out].ats == 6) { FAIL; break; }
			j.laters[out].at[j.laters[out].ats++] = branch(false, EQUAL);
			if (v->a) srdi(T0, v->b, 32), swap_word(T1, T0);
			else address(v, &base, &offset), addi(T0, base, offset + 8), lwbrx(T1, 0, T0);
		}
		object_word(T1, T1, jit_layout.class);
		if (other) li(T0, other), cmplw(T1, T0), right = branch(true, EQUAL);
		li(T0, class), cmplw(T1, T0), l->at[l->ats++] = branch(false, EQUAL), l->back = here();
		if (right) land(right);
		if (is_null) land(is_null);
		v->class_or_null = class, v->below = other;
		break;
	}
	}
	return w;
}
static void bits(const JitOp *o) {
	Value *x = entry(1), *y = entry(0), *a = x, *b = y;
	const unsigned p = integer_of(x, o->c >> 8 & 0xff, &a);
	if (j.dead) return;
	if (b->constant && b->tag == T_INT && o->op != J_MUL_I) {
		// With what's known the instruction can have it in it.
		const uint32_t n = b->y;
		const unsigned r = general_register();
		switch (o->op) {
		case J_ADD_I: if (n + 32768 > 65535) li(T0, n), add(r, p, T0); else addi(r, p, (int32_t)n); break;
		case J_SUB_I: if (-n + 32768 > 65535) li(T0, n), sub(r, p, T0); else addi(r, p, (int32_t)-n); break;
		case J_AND: if (n > 65535) li(T0, n), logic(28, r, p, T0); else put(28u << 26 | p << 21 | r << 16 | n); break; // andi.
		case J_OR: if (n > 65535) li(T0, n), or_(r, p, T0); else put(24u << 26 | p << 21 | r << 16 | n); break;
		case J_XOR: if (n > 65535) li(T0, n), logic(316, r, p, T0); else put(26u << 26 | p << 21 | r << 16 | n); break;
		case J_SHL: rlwinm(r, p, n & 31, 0, 31 - (n & 31)); break;
		case J_SHR: x_form(824, p, r, n & 31); break;
		case J_USHR:
			rlwinm(r, p, (32 - (n & 31)) & 31, n & 31, 31);
			if (!(n & 31)) cmpwi(r, 0), leave_if(true, LESS);
			break;
		}
		drop(), drop(), push(new_int(r, T_INT));
		return;
	}
	const unsigned q = integer_of(y, o->c & 0xff, &b);
	if (j.dead) return;
	const unsigned r = general_register();
	if (o->op >= J_SHL && o->op <= J_USHR) rlwinm(T0, q, 0, 27, 31);
	switch (o->op) {
	case J_ADD_I: add(r, p, q); break;
	case J_SUB_I: sub(r, p, q); break;
	case J_MUL_I: x_form(235, r, p, q); break;
	case J_AND: logic(28, r, p, q); break;
	case J_OR: or_(r, p, q); break;
	case J_XOR: logic(316, r, p, q); break;
	case J_SHL: logic(24, r, p, T0); break;
	case J_SHR: logic(792, r, p, T0); break;
	case J_USHR: logic(536, r, p, T0), cmpwi(r, 0), leave_if(true, LESS); break;
	}
	drop(), drop(), push(new_int(r, T_INT));
}

static void one(const JitOp *o, bool next_starts) {
	const JitOp *next = o + 1;
	Value *x, *y;
	unsigned r;
	switch (o->op) {
	case J_EXIT: leave(); break;
	case J_GET_LOCALS: push(get(o->a)), push(get(o->b)); break;
	case J_GET_LOCAL: push(get(o->a)); break;
	case J_SET_LOCAL: x = pop(), set(o->a, x); break;
	case J_STORE_LOCAL: set(o->a, entry(0)); break;
	case J_KILL: set(o->a, constant(T_UNDEFINED, 0, 0)); break;
	case J_POP: drop(); break;
	case J_DUP: push(entry(0)); break;
	case J_NIP: y = pop(), drop(), push(y); break;
	case J_SWAP: y = pop(), x = pop(), push(y), push(x); break;
	case J_CONST: push(constant(o->a, 0, o->b)); break;
	case J_DOUBLE: push(constant(T_NUMBER, o->a, o->b)); break;
	case J_OBJECT: push(constant(T_OBJECT, o->a, o->b)); break;
	case J_CELL: {
		r = general_register();
		li(T0, o->a), add(r, MEMORY, T0);
		push(in_slot(r, 0, o->b));
		j.uses[r]--;
		break;
	}
	case J_GET_SLOT:
		x = load_slot(entry(0), o->a);
		if (!j.dead) drop(), push(x);
		break;
	case J_LOCAL_SLOT: case J_LOCAL_SLOT_SLOT:
		x = load_slot(get(o->a), o->b);
		if (o->op == J_LOCAL_SLOT_SLOT && !j.dead) x = load_slot(x, o->c);
		if (!j.dead) push(x);
		break;
	case J_SET_SLOT:
		store_slot(entry(1), o->a, entry(0), o->c & 0xff);
		if (!j.dead) drop(), drop();
		break;
	case J_SET_SLOT_LOCAL:
		store_slot(entry(0), o->b, get(o->a), 0);
		if (!j.dead) drop();
		break;
	case J_SET_SLOT_INT:
		if (!need(entry(1), T_OBJECT)) break;
		integer_of(entry(0), o->c & 0xff, &y);
		if (!j.dead) store_slot(entry(1), o->a, y, 0);
		if (!j.dead) drop(), drop();
		break;
	case J_JUMP: check_time(o->a, j.ip), prepare(o->a, 0), go(o->a, ALWAYS, true); break;
	case J_POP_JUMP:
		check_time(o->a, j.ip), prepare(o->a, 1);
		if (!j.dead) drop(), go(o->a, ALWAYS, true);
		break;
	case J_IF_TRUE: case J_IF_FALSE:
		check_time(o->a, j.ip), prepare(o->a, 1);
		if (!j.dead) truth_of(entry(0), o->c & 0xff);
		if (!j.dead) drop(), go(o->a, EQUAL, o->op == J_IF_FALSE);
		break;
	case J_IF_LOCAL_TRUE: case J_IF_LOCAL_FALSE:
		check_time(o->b, j.ip), prepare(o->b, 0);
		if (!j.dead) truth_of(get(o->a), o->c & 0xff);
		if (!j.dead) go(o->b, EQUAL, o->op == J_IF_LOCAL_FALSE);
		break;
	case J_SWITCH: {
		x = entry(0);
		if (!need(x, T_INT)) break;
		r = int_of(x);
		check_time(0, 1);
		drop();
		for (uint32_t n = 0; n <= o->a; n++) settle_for(n < o->a ? o[1 + n].a : o->b, j.top, false);
		count_time();
		compare_word(r, o->a);
		fix(branch(true, LESS), ~0u), fix(jump(), o->b);
		land(j.fixes[j.fix_count - 2].at), j.fixes[j.fix_count - 2].target = ~0u;
		{
			// Into a row of jumps that's just after.
			const uint32_t table = (uint32_t)(uintptr_t)(j.p + 6);
			d_form(15, T1, 0, (int32_t)(table >> 16)), d_form(24, T1, T1, (int32_t)(table & 0xffff));
			rlwinm(T0, r, 2, 0, 29), add(T1, T1, T0);
			x_form(467, T1, 9, 0), put(0x4e800420);
			for (uint32_t n = 0; n < o->a; n++) fix(jump(), o[1 + n].a);
		}
		j.dead = true;
		break;
	}
	case J_NOT: case J_TO_BOOL:
		x = entry(0);
		if (o->op == J_TO_BOOL && x->tag == T_BOOL) break;
		prepare_branch(next, next_starts, 1);
		if (!j.dead) truth_of(x, o->c & 0xff);
		condition(EQUAL, o->op == J_NOT, next, next_starts, 1);
		break;
	case J_TO_INT: case J_TO_UINT: case J_TO_DOUBLE: case J_TO_CLASS:
		x = entry(0), y = converted(x, o->op, o->a, o->b, o->c & 0xff);
		if (!j.dead && y != x) drop(), push(y);
		break;
	case J_ARGUMENT: case J_ARGUMENT_CLASS: {
		const uint32_t cell = j.top - 1 - (o->a & 255);
		x = get(cell), y = o->op == J_ARGUMENT ? converted(x, o->b, 0, 0, o->a >> 8) : converted(x, J_TO_CLASS, o->b, o->c, o->a >> 8);
		if (!j.dead && y != x) set(cell, y);
		break;
	}
	case J_RECEIVER:
		x = entry(o->b);
		if (!need(x, T_OBJECT) || !o->a || x->table == o->a) break;
		object_word(T1, int_of(x), jit_layout.table);
		li(T0, o->a), cmplw(T1, T0), leave_if(false, EQUAL);
		x->table = o->a;
		break;
	case J_ENTER: {
		const JitFrame *f = &j.code->frames[o->a];
		uint16_t of[32];
		if (o->b >= 32 || f->base + f->locals >= CELLS || j.depth == 16) { FAIL; break; }
		for (uint32_t n = 0; n <= o->b; n++) x = entry(o->b - n), of[n] = id(x), x->refs++;
		for (uint32_t n = o->c; n <= o->b; n++) drop();
		if (j.top != f->height) FAIL;
		j.frames[j.depth++] = o->a;
		for (uint32_t n = 0; n < f->locals; n++) set(f->base + n, n <= o->b ? &j.values[of[n]] : constant(T_UNDEFINED, 0, 0));
		for (uint32_t n = 0; n <= o->b; n++) j.values[of[n]].refs--;
		j.top = f->base + f->locals;
		break;
	}
	case J_LEAVE: {
		const JitFrame *f = &j.code->frames[o->a];
		x = entry(0), x->refs++;
		const uint32_t from = f->base, to = j.top;
		for (uint32_t n = from; n < to; n++) clear_cell(n);
		if (j.depth < 2) { FAIL; break; }
		j.depth--;
		j.top = f->height;
		if (!o->b) push(x);
		x->refs--;
		break;
	}
	case J_NEW: {
		y = load_slot(entry(o->c), o->a);
		if (j.dead || !need(y, T_OBJECT)) break;
		if (!y->constant) compare_word(int_of(y), o->b), leave_if(false, EQUAL);
		else if (y->y != o->b) { leave(); break; }
		settle_registers();
		li(3, o->b), call_host((uint32_t)(uintptr_t)jit_new, NO_AID, 0, 0);
		r = general_register(), mr(r, 3);
		x = new_int(r, T_OBJECT);
		// The collector hasn't seen it.
		x->kind = jit_layout.plain, x->stored = true;
		set(j.top - 1 - o->c, x);
		break;
	}
	case J_READY:
		li(T1, (uint32_t)(uintptr_t)&j.shared->called[o->a]), lwz(T1, 0, T1), cmplwi(T1, 0), leave_if(true, EQUAL);
		lwz(T1, DEPTH_AT, R_SP), cmplwi(T1, DEEPEST), leave_if(true, EQUAL);
		addi(T1, FRAME_CELLS, (int32_t)cell_at(j.top - 1 - o->b)), li(T2, jit_layout.cells_end), add(T2, T2, MEMORY);
		cmplw(T1, T2), leave_if(true, GREATER);
		break;
	case J_CALL: call(o); break;
	case J_UNDER:
		push(entry(0));
		for (uint32_t n = 1; n <= o->a; n++) set(j.top - 1 - n, get(j.top - 2 - n));
		break;
	case J_IF_TABLE:
		if (o->c <= j.ip) { FAIL; break; }
		prepare(o->c, 0);
		x = entry(o->b);
		if (j.dead || !need(x, T_OBJECT)) break;
		object_word(T1, int_of(x), jit_layout.table), compare_word(T1, o->a);
		go(o->c, EQUAL, false);
		x->table = o->a;
		break;
	case J_HOLDS:
		y = load_slot(entry(o->c), o->a);
		if (j.dead || !need(y, T_OBJECT)) break;
		if (!y->constant) compare_word(int_of(y), o->b), leave_if(false, EQUAL);
		else if (y->y != o->b) leave();
		break;
	case J_ARRAY: case J_LONG_ARRAY: {
		const uint32_t count = o->op == J_ARRAY ? o->a : 1;
		if (o->op == J_LONG_ARRAY && !need(entry(0), T_INT)) break;
		if (j.top < count) { FAIL; break; }
		for (uint32_t n = j.top - count; n < j.top; n++) settle(n);
		settle_registers();
		call_host((uint32_t)(uintptr_t)jit_aid, o->op == J_ARRAY ? AID_ARRAY : AID_LONG_ARRAY, j.top - count, count);
		cmplwi(3, 0), leave_if(true, EQUAL);
		r = general_register(), mr(r, 3);
		for (uint32_t n = 0; n < count; n++) drop();
		x = new_int(r, T_OBJECT);
		x->kind = jit_layout.array, x->stored = true;
		push(x);
		break;
	}
	case J_ASK: {
		const uint32_t count = o->b & 0xff, top = j.top;
		if (top < count || top >= CELLS) { FAIL; break; }
		for (uint32_t n = top - count; n < top; n++) settle(n);
		change_elements();
		if (o->b >> 8 & 2) change_slots();
		settle_registers();
		call_host((uint32_t)(uintptr_t)jit_aid, AID_ASK | o->b << 8, top - count, o->a);
		cmplwi(3, 0), leave_if(true, EQUAL);
		for (uint32_t n = 0; n < count; n++) drop();
		if (!o->c) break;
		const unsigned a = general_register(), b = general_register();
		x = fresh();
		ld(a, (int32_t)cell_at(top), FRAME_CELLS), ld(b, (int32_t)cell_at(top) + 8, FRAME_CELLS);
		x->a = (uint8_t)a, x->b = (uint8_t)b;
		push(x);
		break;
	}
	case J_LENGTH: {
		x = entry(0);
		if (!need_kind(x, o->a ? jit_layout.vector : jit_layout.array)) break;
		const unsigned p = int_of(x);
		if (!o->a) object_word(T1, p, jit_layout.array_sparse), cmplwi(T1, 0), leave_if(false, EQUAL);
		// A vector with none of its values there may have them packed (core/src/avm2/vector.rs), its length elsewhere.
		if (o->a) object_word(T1, p, jit_layout.vector_count), cmplwi(T1, 0), leave_if(true, EQUAL);
		r = general_register();
		object_word(r, p, o->a ? jit_layout.vector_count : jit_layout.array_count);
		drop(), push(new_int(r, T_INT));
		break;
	}
	case J_FINITE:
		prepare_branch(next, next_starts, 1);
		x = entry(0);
		number_of(x, o->c & 0xff, true);
		if (j.dead) break;
		if (!o->a) sub_f(F0, x->f, x->f), fcmpu(F0, F0);
		else fcmpu(x->f, x->f);
		condition(ODD, o->a, next, next_starts, 1);
		break;
	case J_RETURN:
		x = entry(0);
		if (!(x->place == IN_CELL && x->index == 0)) store(x, FRAME_CELLS, 0);
		li(3, RETURNED), li(FRAME_CELLS, 1), point(jump(), j.leave);
		j.dead = true;
		break;
	case J_INC: case J_DEC:
		x = entry(0);
		if (!need(x, T_INT)) break;
		int_of(x), r = general_register();
		addi(r, x->i, o->op == J_INC ? 1 : -1);
		li(T0, o->op == J_INC ? 0x80000000 : 0x7fffffff), cmplw(r, T0), leave_if(true, EQUAL);
		drop(), push(new_int(r, T_INT));
		break;
	case J_INC_I: case J_DEC_I: case J_NEG_I: case J_BIT_NOT: {
		const unsigned a = integer_of(entry(0), o->c & 0xff, &x);
		if (j.dead) break;
		r = general_register();
		if (o->op == J_NEG_I) x_form(104, r, a, 0);
		else if (o->op == J_BIT_NOT) logic(124, r, a, a);
		else addi(r, a, o->op == J_INC_I ? 1 : -1);
		drop(), push(new_int(r, T_INT));
		break;
	}
	case J_INC_LOCAL_I: case J_DEC_LOCAL_I:
		x = get(o->a);
		if (!need(x, T_INT)) break;
		int_of(x), r = general_register();
		addi(r, x->i, o->op == J_INC_LOCAL_I ? 1 : -1);
		set(o->a, new_int(r, T_INT));
		break;
	case J_ADD_I: case J_SUB_I: case J_MUL_I: case J_AND: case J_OR: case J_XOR: case J_SHL: case J_SHR: case J_USHR: bits(o); break;
	case J_ADD: case J_SUB: case J_MUL: case J_DIV: case J_MOD: arithmetic(o); break;
	case J_NEG:
		x = entry(0);
		if (!x->f && !x->constant) look_ahead(1, true);
		number_of(x, o->c & 0xff, true);
		if (j.dead) break;
		x = entry(0), r = float_register();
		f_form(40, r, 0, x->f);
		drop(), push(new_number(r));
		break;
	case J_MATH: maths(o); break;
	case J_LT: case J_LE: case J_GT: case J_GE: case J_EQ: case J_STRICT_EQ: compare(o, next, next_starts); break;
	case J_AS_CLASS: case J_IS_CLASS: {
		x = entry(1), y = entry(0);
		if (!o->a || !need_kind(y, jit_layout.class_object)) { if (!j.dead) leave(); break; }
		if (y->constant ? rd32(y->y + jit_layout.class_of) != o->a : false) { leave(); break; }
		if (!y->constant) object_word(T1, int_of(y), jit_layout.class_of), li(T0, o->a), cmplw(T1, T0), leave_if(false, EQUAL);
		if (o->op == J_IS_CLASS) {
			if (!need(x, T_OBJECT)) break;
			const unsigned p = int_of(x);
			r = general_register();
			Later *l = new_aside(AID_IS, r);
			l->class = o->a, l->v = *x;
			object_word(T1, p, jit_layout.class), li(r, 1);
			uint32_t right = 0;
			if (o->b) li(T0, o->b), cmplw(T1, T0), right = branch(true, EQUAL);
			li(T0, o->a), cmplw(T1, T0), l->at[l->ats++] = branch(false, EQUAL), l->back = here();
			if (right) land(right);
			drop(), drop(), push(new_int(r, T_BOOL));
			break;
		}
		Value *w = converted(x, J_TO_CLASS, o->a, o->b, o->c >> 8 & 0xff);
		if (j.dead) break;
		drop(), drop(), push(w);
		break;
	}
	case J_GET_INDEX: {
		unsigned e;
		if (!element_of(entry(1), entry(0), o->a, &e)) break;
		Value *v = fresh();
		v->place = IN_ELEMENT, v->base = (uint8_t)e;
		drop(), drop(), push(v);
		break;
	}
	case J_SET_INDEX: {
		x = entry(2), y = entry(0);
		if (o->a) { leave(); break; }
		if (!need(entry(1), T_INT) || !need_kind(x, jit_layout.array)) break;
		change_elements();
		// From here to where it's stored no other register gets used, for what's done aside comes back there.
		const unsigned p = int_of(x), n = int_of(entry(1)), e = general_register();
		const uint32_t version = j.version;
		Later *l = new_aside(AID_SET, 0);
		object_word(T1, p, jit_layout.array_sparse), cmplwi(T1, 0), l->at[l->ats++] = branch(false, EQUAL);
		object_word(T1, p, jit_layout.array_count), cmplw(n, T1), l->at[l->ats++] = branch(false, LESS);
		object_word(T1, p, jit_layout.array_at);
		rlwinm(T0, n, 4, 0, 27), add(T1, T1, T0), add(e, T1, MEMORY);
		lbz(T0, 0, e), cmplwi(T0, jit_layout.array_hole), l->at[l->ats++] = branch(true, EQUAL);
		if (!x->stored && y->tag >= T_STRING) {
			tag_of(T0, y), cmplwi(T0, T_STRING);
			const uint32_t plain = branch(true, LESS);
			object_word(T1, p, jit_layout.header);
			rlwinm(T0, T1, 0, 30, 31), cmplwi(T0, 3), l->at[l->ats++] = branch(true, EQUAL);
			land(plain);
		}
		store(y, e, 0);
		if (j.version != version) FAIL;
		l->back = here();
		j.uses[e]--;
		drop(), drop(), drop();
		break;
	}
	default: FAIL;
	}
}

static void begin(void) {
	forget_everything();
	memset(j.values, 0, sizeof j.values);
	j.later_count = j.later_words = j.snap_count = j.fix_count = 0, j.last_ip = ~0u;
	j.failed = false, j.dead = false;
	j.now = 1;
}
void jit_ppc_reset(void) {
	void *pool;
	size_t bytes;
	xsdk_jit_pool(&pool, &bytes);
	j.base = j.p = pool, j.end = j.base + bytes / 4;
	if (!bytes) return;
	j.doubles = (uint64_t *)j.end, j.double_count = 0;
	begin();
	// In: the code, then what stays in r4 and r5, as a C function has its arguments, how many callers there are, and the
	// counter.
	memset(j.shared = pool, 0, sizeof *j.shared);
	j.p += (sizeof *j.shared + 255) / 128 * 32;
	j.start = here();
	put(37u << 26 | R_SP << 21 | R_SP << 16 | (uint16_t)-STACK_FRAME);
	stw(6, DEPTH_AT, R_SP), stw(7, COUNTER_AT, R_SP);
	put(0x7c6903a6), put(0x4e800420); // mtctr 3; bctr
	// From the host, for whom the registers are to be as they were. Those that call another method have nothing in them.
#define KEEP(general_op, float_op) \
	for (uint32_t r = KEPT_FROM; r < 32; r++) general_op(r, (int32_t)(HOST_SAVED + (r - KEPT_FROM) * 8), R_SP); \
	for (uint32_t n = 0; n < FLOATS_KEPT; n++) float_op(floats[FLOATS_LOST + n], (int32_t)(HOST_SAVED + (32 - KEPT_FROM + n) * 8))
	j.enter = here();
	put(37u << 26 | R_SP << 21 | R_SP << 16 | (uint16_t)-HOST_FRAME);
	x_form(339, T0, 8, 0), stw(T0, LINK_AT, R_SP); // mflr
	KEEP(std_, stfd);
	const uint32_t to = jump();
	point(to, j.start), j.base[to] |= 1; // bl
	KEEP(ld, lfd);
#undef KEEP
	lwz(T0, LINK_AT, R_SP), x_form(467, T0, 8, 0); // mtlr
	addi(R_SP, R_SP, HOST_FRAME), put(0x4e800020);
	// Out: what the interpreter is to do is in r3, and goes in its high half, with the stack's height in the low one. The
	// compiler has 64-bit values in single registers.
	j.leave = here();
	low_half(T0, FRAME_CELLS), sldi(3, 3, 32), or_(3, 3, T0);
	const uint32_t out = here();
	addi(R_SP, R_SP, STACK_FRAME), put(0x4e800020);
	// Once a method that was called has: adds the call to the callers, and leaves r3 as it is.
	j.leave_too = here();
	li(T1, (uint32_t)(uintptr_t)&j.shared->callers);
	lwz(8, 0, T1), addi(8, 8, 1), stw(8, 0, T1), rlwinm(8, 8, 2, 0, 29), x_form(151, T2, T1, 8);
	point(jump(), out);
	xsdk_code_flush(j.base, (size_t)(j.p - j.base) * 4);
#ifdef _ARCH_PPC
	*(void **)&enter_code = j.base + j.enter;
#endif
}
uint32_t jit_ppc_used(void) {
#ifdef JIT_SIMULATED
	if (simulated.runs) simulate_report();
#endif
	return (uint32_t)(j.p - j.base) * 4;
}

const uint32_t *jit_ppc_code(uint32_t entry) { return j.base + entry - 1; }
void jit_ppc_called(uint32_t n, uint32_t entry) { j.shared->called[n] = entry ? (uint32_t)(uintptr_t)jit_ppc_code(entry) : 0; }

// Which blocks are only ever reached by jumps ahead and from the op before: what they get in registers is known by then.
static void find_shapes(void) {
	const JitCode *c = j.code;
	for (uint32_t n = 0; n < c->count; n++) {
		if (!(j.blocks[n] & 1) || !n || c->starts[n] || c->ops[n - 1].op == J_EXIT || !c->height[n]) continue;
		if ((j.shapes[n] = malloc(sizeof(Shape)))) j.shapes[n]->made = false, j.shapes[n]->count = 0;
	}
	for (uint32_t n = 0, target; n < c->count; n++) {
		if (!jit_jumps(&c->ops[n], &target) || target >= c->count) continue;
		if (target <= n || c->ops[n].op == J_SWITCH || c->ops[n].op == J_CASE) free(j.shapes[target]), j.shapes[target] = NULL;
	}
	// And so the interpreter can't come in there.
	for (uint32_t n = 0; n < c->count; n++) if (j.shapes[n]) j.blocks[n] &= ~2;
}
static bool compile(const JitCode *code, uint32_t *at) {
	begin();
	j.code = code, j.top = code->height[0], j.frames[0] = 0, j.depth = 1;
	find_shapes();
	uint32_t *const start = j.p;
	j.dead = true;
	for (j.ip = 0; j.ip < code->count && !j.failed; j.ip++) {
		const uint32_t n = j.ip;
		const JitOp *o = &code->ops[n];
		j.now++;
		if (j.blocks[n]) {
			Shape *s = j.shapes[n];
			if (!j.dead) {
				// Falls into it.
				skipped = false;
				prepare(n, 0);
				if (!j.dead) settle_for(n, j.top, carries(s));
				if (!j.dead && s) arrive(n);
			}
			const bool falls = !j.dead;
			sweep(), forget_everything();
			if (laters_due()) {
				const uint32_t over = falls ? jump() : 0;
				write_laters();
				if (falls) land(over);
			}
			j.now++;
			j.top = code->height[n];
			// The frames that this is in, by where the op's own is.
			while (j.depth > 1 && !(code->resume[n] >> FRAME_OF)) j.depth--;
			if (code->resume[n] >> FRAME_OF) {
				uint32_t f = code->resume[n] >> FRAME_OF, chain[16], count = 0;
				for (; f && count < 15; f = code->frames[f].outer) chain[count++] = f;
				for (j.depth = 1; count;) j.frames[j.depth++] = chain[--count];
			}
			j.dead = !code->height[n] || (s && !s->made);
			if (!j.dead && s) begin_from(s), j.now++; // the first op may do without what it doesn't use
			else if (!j.dead && code->receiver && live_at(n, 0)) get(0)->tag = T_OBJECT;
		} else if (laters_due()) {
			const uint32_t over = j.dead ? 0 : jump();
			write_laters();
			if (over) land(over);
		}
		at[n] = here();
#ifdef JIT_SIMULATED
		j.writing = o->op;
#endif
		if (j.dead || o->op == J_CASE) continue;
		if (j.top != code->height[n]) { FAIL; break; }
		skipped = false;
		make_room();
		one(o, n + 1 == code->count || j.blocks[n + 1]);
		if (skipped && n + 1 < code->count) at[++j.ip] = here();
		skipped = false;
		sweep();
		if (j.p - start > MOST_WORDS) FAIL;
	}
	write_laters();
	for (unsigned n = 0; n < j.fix_count && !j.failed; n++) if (j.fixes[n].target < code->count) point(j.fixes[n].at, at[j.fixes[n].target]);
	for (uint32_t n = 0; n < code->count; n++) free(j.shapes[n]), j.shapes[n] = NULL;
	return !j.failed;
}
bool jit_ppc_compile(const JitCode *code, uint32_t *entries) {
	if (!j.base || j.p >= j.end) return false; // put() sees to a method that there's no room for
	const uint32_t count = code->count;
	j.blocks = malloc(count);
	uint32_t *at = malloc(count * sizeof *at);
	j.live = malloc(count * LIVE_WORDS * sizeof *j.live), j.shapes = calloc(count, sizeof *j.shapes);
	bool done = j.blocks && at && j.live && j.shapes && code->cells < CELLS;
	if (done) {
		jit_blocks(code, j.blocks), jit_live(code, j.live);
		uint32_t *const start = j.p;
		uint64_t *const doubles = j.doubles;
		const uint32_t double_count = j.double_count;
		j.near = count < 300;
		done = compile(code, at);
		static int reports = 20;
		if (!done && j.near) {
			// Its branches may have been too short.
			j.p = start, j.near = false;
			done = compile(code, at);
		}
		if (!done && reports) reports--, host_log("recompiler: a method of %u ops refused at line %d, op %u of kind %u", count, j.failed, j.failed_at, code->ops[j.failed_at].op);
		if (done) {
			for (uint32_t n = 0; n < count; n++) entries[n] = j.blocks[n] & 2 ? at[n] + 1 : 0;
			xsdk_code_flush(start, (size_t)(j.p - start) * 4);
		} else j.p = start, j.doubles = doubles, j.double_count = double_count, j.end = (uint32_t *)doubles;
	}
	free(j.blocks), free(at), free(j.live), free(j.shapes);
	return done;
}
JitEnd jit_ppc_run(uint32_t entry, uint32_t locals, uint32_t top, uint32_t counter) {
	(void)top;
#ifdef _ARCH_PPC
	const uint64_t e = enter_code(j.base + entry - 1, at(locals), game_memory.data, 0, at(counter));
#else
	const uint64_t e = simulate(j.base + j.enter, j.base + entry - 1, locals, counter);
#endif
	jit_callers = j.shared->callers, j.shared->callers.count = 0;
	return (JitEnd){(uint32_t)(e >> 32), (uint32_t)e};
}
#endif

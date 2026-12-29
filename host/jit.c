// The recompiler's imports, and what its ops do, written plainly: the PC build runs this, and check_jit holds the
// console's generated code to it.
#include <stdlib.h>
#include <time.h>

#include "host.h"
#include "jit.h"
#ifdef JIT_SIMULATED
#include "jit_simulated.h"
#endif

JitLayout jit_layout;

#ifdef JIT_SIMULATED
void (*jit_writes)(uint32_t at, uint32_t bytes);
#define WRITES(p, bytes) (jit_writes ? jit_writes(p, bytes) : (void)0)
#else
#define WRITES(p, bytes) ((void)0)
#endif
static uint32_t tag(uint32_t v) { return *(uint8_t *)at(v); }
static void copy(uint32_t to, uint32_t from) { WRITES(to, VALUE), memmove(at(to), at(from), VALUE); }
static double number(uint32_t v) {
	if (tag(v) == T_INT) return (int32_t)rd32(v + 4);
	return rd_number(v + 8);
}
static bool numeric(uint32_t v) { return tag(v) == T_INT || tag(v) == T_NUMBER; }
static void put(uint32_t v, uint32_t t, uint32_t payload) {
	WRITES(v, VALUE);
	*(uint8_t *)at(v) = (uint8_t)t;
	if (t == T_BOOL) ((uint8_t *)at(v))[1] = payload != 0;
	if (t == T_INT || t == T_STRING) wr32(v + 4, payload);
}
static void put_number(uint32_t v, double d) {
	WRITES(v, VALUE);
	*(uint8_t *)at(v) = T_NUMBER;
	wr_number(v + 8, d);
}
// Whether it's true, or -1 for what's left to the interpreter.
static int truth(uint32_t v) {
	switch (tag(v)) {
	case T_UNDEFINED: case T_NULL: return 0;
	case T_BOOL: return ((uint8_t *)at(v))[1] != 0;
	case T_INT: return rd32(v + 4) != 0;
	case T_OBJECT: return 1;
	default: return -1;
	}
}
// The address of an object's slot, or 0.
static uint32_t slot_of(uint32_t v, uint32_t slot) {
	if (tag(v) != T_OBJECT) return 0;
	uint32_t o = rd32(v + 8);
	if (slot >= rd32(o + jit_layout.slot_count)) return 0;
	return rd32(o + jit_layout.slots) + slot * VALUE;
}
// A value that the collector follows may not go into an object it's done with, unless it's told.
static void tell(uint32_t object, uint32_t v) {
	if (tag(v) >= T_STRING && (rd32(rd32(object + 8) + jit_layout.header) & 3) == 3) jit_aid(AID_TELL, rd32(object + 8), 0);
}
// Whether == compares it by more than which object it is.
static bool is_odd(uint32_t v) { return tag(v) == T_OBJECT && rd32(v + 4) < 32 && jit_layout.odd >> rd32(v + 4) & 1; }
bool jit_whole(double d, uint32_t *n) {
	// All that comes near the ends is left out, which is where the console's CPU puts what's past them.
	if (!(d > -9223372036854775808.0 && d < 9223372036854775808.0)) return false;
	const int64_t v = (int64_t)d;
	return *n = (uint32_t)v, v >> 32 != 0x7fffffff && v >> 32 != -0x80000000ll;
}
static bool whole(uint32_t v, uint32_t *n) {
	if (tag(v) == T_INT) return *n = rd32(v + 4), true;
	return tag(v) == T_NUMBER && jit_whole(number(v), n);
}
// The address of an array's or vector's value, or 0.
static uint32_t element(uint32_t object, uint32_t index, bool vector) {
	if (tag(object) != T_OBJECT || tag(index) != T_INT) return 0;
	const uint32_t o = rd32(object + 8), n = rd32(index + 4), kind = rd32(object + 4);
	if (vector) {
		if (kind != jit_layout.vector || n >= rd32(o + jit_layout.vector_count)) return 0;
		return rd32(o + jit_layout.vector_at) + n * VALUE;
	}
	if (kind != jit_layout.array || rd32(o + jit_layout.array_sparse) || n >= rd32(o + jit_layout.array_count)) return 0;
	const uint32_t e = rd32(o + jit_layout.array_at) + n * VALUE;
	return tag(e) == jit_layout.array_hole ? 0 : e;
}
// Makes a value of a class, or null; `other` is a class below it.
static bool to_class(uint32_t v, uint32_t class, uint32_t other) {
	if (tag(v) <= T_NULL) return put(v, T_NULL, 0), true;
	if (!class) return true;
	if (class == A_STRING) return tag(v) == T_STRING;
	if (tag(v) != T_OBJECT) return false;
	const uint32_t c = rd32(rd32(v + 8) + jit_layout.class);
	return c == class || (other && c == other) || jit_aid(AID_IS, rd32(v + 8), class);
}
static bool convert(uint32_t v, uint32_t op, uint32_t class, uint32_t other) {
	uint32_t n;
	int t;
	switch (op) {
	case J_TO_INT: return whole(v, &n) && (put(v, T_INT, n), true);
	case J_TO_UINT: return whole(v, &n) && n >> 31 == 0 && (put(v, T_INT, n), true);
	case J_TO_DOUBLE: return numeric(v) && (tag(v) == T_NUMBER || (put_number(v, number(v)), true));
	case J_TO_BOOL: return (t = truth(v)) >= 0 && (put(v, T_BOOL, (uint32_t)t), true);
	case J_TO_CLASS: return to_class(v, class, other);
	default: return true;
	}
}
double fmod(double, double);
double sqrt(double);
double floor(double);
double ceil(double);

uint32_t jit_called[CALLED];
JitCallers jit_callers;
JitEnd jit_reference(const JitCode *code, uint32_t ip, uint32_t locals, uint32_t top, uint32_t counter, uint32_t depth) {
#define LOCAL(n) (locals + (n) * VALUE)
#define LEAVE return (JitEnd){code->resume[ip], (s - locals) / VALUE}
	uint32_t s = LOCAL(top);
	WRITES(counter, 4);
	for (;; ip++) {
		const JitOp o = code->ops[ip];
		const uint32_t w = s - 3 * VALUE, x = s - 2 * VALUE, y = s - VALUE;
		uint32_t target = o.a, v, n, w1;
		int t;
		switch (o.op) {
		default: LEAVE;
		case J_GET_LOCAL: copy(s, LOCAL(o.a)), s += VALUE; break;
		case J_GET_LOCALS: copy(s, LOCAL(o.a)), copy(s + VALUE, LOCAL(o.b)), s += 2 * VALUE; break;
		case J_SET_LOCAL: copy(LOCAL(o.a), y), s -= VALUE; break;
		case J_STORE_LOCAL: copy(LOCAL(o.a), y); break;
		case J_KILL: put(LOCAL(o.a), T_UNDEFINED, 0); break;
		case J_POP: s -= VALUE; break;
		case J_DUP: copy(s, y), s += VALUE; break;
		case J_NIP: copy(x, y), s -= VALUE; break;
		case J_SWAP: {
			uint8_t keep[VALUE];
			WRITES(y, VALUE), memcpy(keep, at(x), VALUE), copy(x, y), memcpy(at(y), keep, VALUE);
			break;
		}
		case J_CONST: put(s, o.a, o.b), s += VALUE; break;
		case J_DOUBLE: {
			const uint64_t bits = (uint64_t)o.b << 32 | o.a;
			double d;
			memcpy(&d, &bits, 8);
			put_number(s, d), s += VALUE;
			break;
		}
		case J_OBJECT: put(s, T_OBJECT, 0), wr32(s + 4, o.a), wr32(s + 8, o.b), s += VALUE; break;
		case J_CELL: copy(s, o.a), s += VALUE; break;
		case J_GET_SLOT:
			if (!(v = slot_of(y, o.a))) LEAVE;
			copy(y, v);
			break;
		case J_LOCAL_SLOT: case J_LOCAL_SLOT_SLOT:
			if (!(v = slot_of(LOCAL(o.a), o.b))) LEAVE;
			if (o.op == J_LOCAL_SLOT_SLOT && !(v = slot_of(v, o.c))) LEAVE;
			copy(s, v), s += VALUE;
			break;
		case J_SET_SLOT:
			if (!(v = slot_of(x, o.a))) LEAVE;
			tell(x, y), copy(v, y), s -= 2 * VALUE;
			break;
		case J_SET_SLOT_LOCAL:
			if (!(v = slot_of(y, o.b))) LEAVE;
			tell(y, LOCAL(o.a)), copy(v, LOCAL(o.a)), s -= VALUE;
			break;
		case J_SET_SLOT_INT:
			if (!(v = slot_of(x, o.a)) || !whole(y, &n)) LEAVE;
			put(v, T_INT, n), s -= 2 * VALUE;
			break;
		case J_IF_LOCAL_TRUE: case J_IF_LOCAL_FALSE: target = o.b; // fall through
		case J_JUMP: case J_IF_TRUE: case J_IF_FALSE: case J_POP_JUMP: {
			if (target <= ip && rd32(counter) >= TIMEOUT_ACTIONS - 1) LEAVE;
			const bool local = o.op == J_IF_LOCAL_TRUE || o.op == J_IF_LOCAL_FALSE;
			t = 1;
			if (o.op != J_JUMP && o.op != J_POP_JUMP) {
				if ((t = truth(local ? LOCAL(o.a) : y)) < 0) LEAVE;
				if (o.op == J_IF_FALSE || o.op == J_IF_LOCAL_FALSE) t = !t;
			}
			if (target <= ip) wr32(counter, rd32(counter) + 1);
			if (o.op != J_JUMP && !local) s -= VALUE;
			if (t) ip = target - 1;
			break;
		}
		case J_SWITCH:
			if (rd32(counter) >= TIMEOUT_ACTIONS - 1 || tag(y) != T_INT) LEAVE;
			wr32(counter, rd32(counter) + 1);
			n = rd32(y + 4), s -= VALUE;
			ip = (n < o.a ? code->ops[ip + 1 + n].a : o.b) - 1;
			break;
		case J_NOT:
			if ((t = truth(y)) < 0) LEAVE;
			put(y, T_BOOL, !t);
			break;
		case J_TO_BOOL: case J_TO_INT: case J_TO_UINT: case J_TO_DOUBLE: case J_TO_CLASS:
			if (!convert(y, o.op, o.a, o.b)) LEAVE;
			break;
		case J_INC: case J_DEC:
			if (tag(y) != T_INT) LEAVE;
			n = rd32(y + 4);
			if (n == (o.op == J_INC ? 0x7fffffff : 0x80000000)) LEAVE;
			put(y, T_INT, o.op == J_INC ? n + 1 : n - 1);
			break;
		case J_INC_I: case J_DEC_I: case J_NEG_I: case J_BIT_NOT:
			if (!whole(y, &n)) LEAVE;
			put(y, T_INT, o.op == J_NEG_I ? -n : o.op == J_BIT_NOT ? ~n : o.op == J_INC_I ? n + 1 : n - 1);
			break;
		case J_INC_LOCAL_I: case J_DEC_LOCAL_I:
			if (tag(LOCAL(o.a)) != T_INT) LEAVE;
			put(LOCAL(o.a), T_INT, rd32(LOCAL(o.a) + 4) + (o.op == J_INC_LOCAL_I ? 1 : -1u));
			break;
		case J_ADD_I: case J_SUB_I: case J_MUL_I: case J_AND: case J_OR: case J_XOR: case J_SHL: case J_SHR: case J_USHR: {
			uint32_t a, b, r = 0;
			if (!whole(x, &a) || !whole(y, &b)) LEAVE;
			switch (o.op) {
			case J_ADD_I: r = a + b; break;
			case J_SUB_I: r = a - b; break;
			case J_MUL_I: r = a * b; break;
			case J_AND: r = a & b; break;
			case J_OR: r = a | b; break;
			case J_XOR: r = a ^ b; break;
			case J_SHL: r = a << (b & 31); break;
			case J_SHR: r = (uint32_t)((int32_t)a >> (b & 31)); break;
			case J_USHR: r = a >> (b & 31); if (r >> 31) LEAVE; break;
			}
			put(x, T_INT, r), s -= VALUE;
			break;
		}
		case J_ADD: case J_SUB: case J_MUL: {
			if (!numeric(x) || !numeric(y)) LEAVE;
			if (tag(x) == T_INT && tag(y) == T_INT) {
				int64_t a = (int32_t)rd32(x + 4), b = (int32_t)rd32(y + 4);
				int64_t r = o.op == J_ADD ? a + b : o.op == J_SUB ? a - b : a * b;
				if (r != (int32_t)r) LEAVE;
				put(x, T_INT, (uint32_t)r);
			} else {
				double a = number(x), b = number(y);
				put_number(x, o.op == J_ADD ? a + b : o.op == J_SUB ? a - b : a * b);
			}
			s -= VALUE;
			break;
		}
		case J_DIV: {
			if (!numeric(x) || !numeric(y)) LEAVE;
			const double d = number(x) / number(y);
			// What's whole is made an int, all but -0.
			if (d > -2147483649.0 && d < 2147483648.0 && d == (int32_t)d && !(d == 0 && __builtin_signbit(d))) put(x, T_INT, (uint32_t)(int32_t)d);
			else put_number(x, d);
			s -= VALUE;
			break;
		}
		case J_MOD:
			if (!numeric(x) || !numeric(y)) LEAVE;
			put_number(x, fmod(number(x), number(y))), s -= VALUE;
			break;
		case J_NEG:
			if (!numeric(y)) LEAVE;
			put_number(y, -number(y));
			break;
		case J_MATH: {
			if (!numeric(y)) LEAVE;
			const double d = number(y);
			put_number(y, o.a == M_SQRT ? sqrt(d) : o.a == M_ABS ? __builtin_fabs(d) : o.a == M_FLOOR ? floor(d) : o.a == M_CEIL ? ceil(d) : o.a == M_ROUND ? floor(d + 0.5) : jit_math(o.a, d));
			break;
		}
		case J_LT: case J_LE: case J_GT: case J_GE: {
			if (!numeric(x) || !numeric(y)) LEAVE;
			double a = number(x), b = number(y);
			put(x, T_BOOL, o.op == J_LT ? a < b : o.op == J_LE ? a <= b : o.op == J_GT ? a > b : a >= b), s -= VALUE;
			break;
		}
		case J_EQ: case J_STRICT_EQ: {
			const uint32_t p = tag(x), q = tag(y);
			if (numeric(x) && numeric(y)) t = number(x) == number(y);
			else if (p == T_BOOL && q == T_BOOL) t = truth(x) == truth(y);
			else if (p <= T_NULL || q <= T_NULL) {
				if (o.op == J_EQ && (is_odd(x) || is_odd(y))) LEAVE;
				t = o.op == J_EQ ? p <= T_NULL && q <= T_NULL : p == q;
			} else if (p == T_OBJECT && q == T_OBJECT) {
				if (is_odd(x) || is_odd(y)) LEAVE;
				t = rd32(x + 8) == rd32(y + 8);
			} else LEAVE;
			put(x, T_BOOL, (uint32_t)t), s -= VALUE;
			break;
		}
		case J_AS_CLASS: case J_IS_CLASS: {
			if (tag(y) != T_OBJECT || rd32(y + 4) != jit_layout.class_object) LEAVE;
			const uint32_t class = rd32(rd32(y + 8) + jit_layout.class_of);
			if (tag(x) <= T_NULL) {
				if (o.op == J_AS_CLASS) put(x, T_NULL, 0);
				else put(x, T_BOOL, false);
			} else {
				if (tag(x) != T_OBJECT) LEAVE;
				v = rd32(rd32(x + 8) + jit_layout.class);
				t = v == class || (o.b && v == o.b) || jit_aid(AID_IS, rd32(x + 8), class);
				if (o.op == J_IS_CLASS) put(x, T_BOOL, (uint32_t)t);
				else if (!t) LEAVE;
			}
			s -= VALUE;
			break;
		}
		case J_GET_INDEX:
			if (!(v = element(x, y, o.a))) LEAVE;
			copy(x, v), s -= VALUE;
			break;
		case J_SET_INDEX:
			if (o.a || tag(x) != T_INT || tag(w) != T_OBJECT || rd32(w + 4) != jit_layout.array) LEAVE;
			if ((v = element(w, x, false))) tell(w, y), copy(v, y);
			else if (!jit_aid(AID_SET, w, 3)) LEAVE;
			s -= 3 * VALUE;
			break;
		case J_RETURN:
			copy(locals, y);
			return (JitEnd){RETURNED, 1};
		case J_READY:
			if (depth == DEEPEST || !jit_called[o.a] || s - (o.b + 1) * VALUE > jit_layout.cells_end) LEAVE;
			break;
		case J_CALL: {
			v = s - (o.b + 1) * VALUE;
			for (n = o.b + 1; n < o.c; n++) put(v + n * VALUE, T_UNDEFINED, 0);
			const JitCode *called = jit_code_of(jit_called[o.a], &n);
			const JitEnd e = jit_reference(called, n, v, o.c, counter, depth + 1);
			if (e.resume != RETURNED) return jit_callers.from[jit_callers.count++] = code->resume[ip], e;
			s = v + VALUE;
			break;
		}
		case J_UNDER:
			for (n = 0; n <= o.a; n++) copy(s - n * VALUE, y - n * VALUE);
			s += VALUE;
			break;
		case J_RECEIVER:
			v = s - (o.b + 1) * VALUE;
			if (tag(v) != T_OBJECT || (o.a && rd32(rd32(v + 8) + jit_layout.table) != o.a)) LEAVE;
			break;
		case J_ARGUMENT:
			if (!convert(s - ((o.a & 255) + 1) * VALUE, o.b, 0, 0)) LEAVE;
			break;
		case J_ARGUMENT_CLASS:
			if (!to_class(s - ((o.a & 255) + 1) * VALUE, o.b, o.c)) LEAVE;
			break;
		case J_NEW:
			w1 = s - (o.c + 1) * VALUE;
			if (!(v = slot_of(w1, o.a)) || tag(v) != T_OBJECT || rd32(v + 8) != o.b) LEAVE;
			v = jit_new(o.b);
			put(w1, T_OBJECT, 0), wr32(w1 + 4, jit_layout.plain), wr32(w1 + 8, v);
			break;
		case J_IF_TABLE:
			v = s - (o.b + 1) * VALUE;
			if (tag(v) != T_OBJECT) LEAVE;
			if (rd32(rd32(v + 8) + jit_layout.table) != o.a) ip = o.c - 1;
			break;
		case J_HOLDS:
			if (!(v = slot_of(s - (o.c + 1) * VALUE, o.a)) || tag(v) != T_OBJECT || rd32(v + 8) != o.b) LEAVE;
			break;
		case J_ARRAY: case J_LONG_ARRAY:
			n = o.op == J_ARRAY ? o.a : 1;
			if ((o.op == J_LONG_ARRAY && tag(y) != T_INT) || !(v = jit_aid(o.op == J_ARRAY ? AID_ARRAY : AID_LONG_ARRAY, s - n * VALUE, n))) LEAVE;
			s -= n * VALUE;
			put(s, T_OBJECT, 0), wr32(s + 4, jit_layout.array), wr32(s + 8, v), s += VALUE;
			break;
		case J_ASK:
			v = s - (o.b & 0xff) * VALUE;
			WRITES(s, VALUE);
			if (!jit_aid(AID_ASK | o.b << 8, v, o.a)) LEAVE;
			if (o.c) copy(v, s);
			s = v + o.c * VALUE;
			break;
		case J_LENGTH:
			if (tag(y) != T_OBJECT || rd32(y + 4) != (o.a ? jit_layout.vector : jit_layout.array)) LEAVE;
			v = rd32(y + 8);
			if (!o.a && rd32(v + jit_layout.array_sparse)) LEAVE;
			// A vector with none of its values there may have them packed (core/src/avm2/vector.rs), its length elsewhere.
			if (o.a && !rd32(v + jit_layout.vector_count)) LEAVE;
			put(y, T_INT, rd32(v + (o.a ? jit_layout.vector_count : jit_layout.array_count)));
			break;
		case J_FINITE:
			if (!numeric(y)) LEAVE;
			put(y, T_BOOL, o.a ? __builtin_isnan(number(y)) : __builtin_isfinite(number(y)));
			break;
		case J_ENTER: {
			const JitFrame *f = &code->frames[o.a];
			WRITES(LOCAL(f->base), (o.b + 1) * VALUE);
			memmove(at(LOCAL(f->base)), at(s - (o.b + 1) * VALUE), (o.b + 1) * VALUE);
			for (n = o.b + 1; n < f->locals; n++) put(LOCAL(f->base + n), T_UNDEFINED, 0);
			s = LOCAL(f->base + f->locals);
			break;
		}
		case J_LEAVE:
			s = LOCAL(code->frames[o.a].height);
			if (!o.b) copy(s, y), s += VALUE;
			break;
		}
	}
}

bool jit_jumps(const JitOp *o, uint32_t *target) {
	*target = o->op == J_IF_LOCAL_TRUE || o->op == J_IF_LOCAL_FALSE || o->op == J_SWITCH ? o->b : o->op == J_IF_TABLE ? o->c : o->a;
	return (o->op >= J_JUMP && o->op <= J_POP_JUMP) || o->op == J_SWITCH || o->op == J_CASE || o->op == J_IF_TABLE;
}
void jit_blocks(const JitCode *code, uint8_t *out) {
	const JitOp *ops = code->ops;
	const uint32_t count = code->count;
	uint32_t target;
	for (uint32_t i = 0; i < count; i++) out[i] = code->starts[i] != 0 || i == 0 || ops[i - 1].op == J_EXIT;
	for (uint32_t i = 0; i < count; i++) if (jit_jumps(&ops[i], &target) && target < count) out[target] = 1;
	// A couple of ops don't make up for the way in and out, and in a method within another there's no way in.
	for (uint32_t i = 0, run = 0; i < count; i++) {
		if (!out[i] || !code->height[i] || code->resume[i] >> FRAME_OF) continue;
		for (run = 0; i + run < count && run < 3 && ops[i + run].op != J_EXIT; run++) if (jit_jumps(&ops[i + run], &target) || ops[i + run].op == J_RETURN) run = 2;
		if (run >= 3) out[i] |= 2;
	}
}

static void reads(const JitOp *o, uint32_t *live, const JitCode *code) {
#define SET(n) (live[(n) / 32] |= 1u << (n) % 32)
	switch (o->op) {
	case J_GET_LOCALS: SET(o->b); // fall through
	case J_GET_LOCAL: case J_LOCAL_SLOT: case J_LOCAL_SLOT_SLOT: case J_SET_SLOT_LOCAL: case J_IF_LOCAL_TRUE: case J_IF_LOCAL_FALSE:
	case J_INC_LOCAL_I: case J_DEC_LOCAL_I: SET(o->a); break;
	case J_EXIT: {
		const JitFrame *f = &code->frames[code->resume[o - code->ops] >> FRAME_OF];
		if (o->a) for (uint32_t n = 0; n < f->locals; n++) SET(f->base + n);
		break;
	}
	}
}
void jit_live(const JitCode *code, uint32_t *live) {
	const uint32_t count = code->count;
	bool caught = false;
	for (uint32_t i = 0; i < count; i++) caught |= (code->starts[i] & CATCH) != 0;
	memset(live, caught ? 0xff : 0, count * LIVE_WORDS * sizeof *live);
	if (caught) return;
	for (bool changed = true; changed;) {
		changed = false;
		for (uint32_t i = count; i--;) {
			const JitOp *o = &code->ops[i];
			uint32_t now[LIVE_WORDS] = {0}, target;
#define AFTER(n) for (unsigned k = 0; k < LIVE_WORDS; k++) now[k] |= live[(n) * LIVE_WORDS + k]
			if (o->op == J_SWITCH) for (uint32_t c = 0; c < o->a; c++) AFTER(code->ops[i + 1 + c].a);
			if (jit_jumps(o, &target) && target < count) AFTER(target);
			// Who knows where the interpreter goes on.
			if (o->op == J_EXIT) for (uint32_t n = 0; n < count; n++) if (code->starts[n]) AFTER(n);
			if (o->op != J_JUMP && o->op != J_POP_JUMP && o->op != J_RETURN && o->op != J_SWITCH && i + 1 < count) AFTER(i + 1);
			if (o->op == J_SET_LOCAL || o->op == J_STORE_LOCAL || o->op == J_KILL) now[o->a / 32] &= ~(1u << o->a % 32);
			if (o->op == J_ENTER) for (uint32_t n = 0, c; n < code->frames[o->a].locals; n++) c = code->frames[o->a].base + n, now[c / 32] &= ~(1u << c % 32);
			reads(o, now, code);
			if (memcmp(now, live + i * LIVE_WORDS, sizeof now)) memcpy(live + i * LIVE_WORDS, now, sizeof now), changed = true;
		}
	}
}

bool jit_same(const uint8_t *a, const uint8_t *b) {
	if (a[0] != b[0]) return false;
	if (a[0] == T_BOOL) return !a[1] == !b[1];
	if (a[0] == T_INT || a[0] == T_STRING) return !memcmp(a + 4, b + 4, 4);
	if (a[0] == T_OBJECT) return !memcmp(a + 4, b + 4, 8);
	if (a[0] == T_NUMBER) {
		uint64_t x, y;
		double q, r;
		memcpy(&x, a + 8, 8), memcpy(&y, b + 8, 8);
		memcpy(&q, &x, 8), memcpy(&r, &y, 8);
		return x == y || (q != q && r != r);
	}
	return true;
}
bool jit_matters(const JitCode *code, const uint32_t *live, uint32_t n, uint32_t top, uint32_t cell) {
	uint32_t end = top;
	for (uint32_t f = code->resume[n] >> FRAME_OF;; f = code->frames[f].outer) {
		const JitFrame *in = &code->frames[f];
		if (cell >= in->base) return cell < in->base + in->locals ? live[n * LIVE_WORDS + cell / 32] >> cell % 32 & 1 : cell < end;
		if (!f) return false;
		end = in->height;
	}
}

static wasmModuleInstance *game;
static uint32_t maths[MATHS - M_CALLED]; // the game's functions, by their place in its table
double jit_math(uint32_t which, double x) {
	if (!game) return which == M_SIN ? x / 3 : x * 3; // for check_jit
	return ((F64 (*)(void *, F64))((GameInstance *)game)->t0.data[maths[which - M_CALLED]].func)(game, x);
}

static uint32_t maker, callers, assistant;
uint32_t (*jit_assist)(uint32_t which, uint32_t at, uint32_t count);
uint32_t (*jit_make)(uint32_t class);
#ifdef JIT_SIMULATED
// What was made since the first of the runs that are compared, for the others.
static struct { uint32_t *of, count, room, next; bool kept; } made;
void jit_again(void) { made.next = 0; }
#endif
static uint32_t note_made(uint32_t p) {
#ifdef JIT_SIMULATED
	if (made.kept) {
		if (made.count == made.room) made.of = realloc(made.of, (made.room = made.room * 2 + 64) * sizeof *made.of);
		made.of[made.count++] = p, made.next = made.count;
	}
#endif
	return p;
}
uint32_t jit_new(uint32_t class) {
	if (!game) return jit_make(class);
#ifdef JIT_SIMULATED
	if (made.next < made.count) return made.of[made.next++];
#endif
	return note_made(((U32 (*)(void *, U32))((GameInstance *)game)->t0.data[maker].func)(game, class));
}
uint32_t jit_aid(uint32_t which, uint32_t at_, uint32_t count) {
	if (!game) return jit_assist(which, at_, count);
#ifdef JIT_SIMULATED
	const uint32_t what = which & 0xff, result = at_ + (which >> 8 & 0xff) * VALUE;
	// What an array has more of can't be undone, for the runs that are compared.
	if (made.kept && (what == AID_SET || (what == AID_ASK && which >> 16))) return 0;
	const bool makes = what == AID_ARRAY || what == AID_LONG_ARRAY || what == AID_ASK;
	if (what == AID_ASK) WRITES(result, VALUE);
	if (made.next < made.count && makes) {
		const uint32_t was = made.of[made.next++];
		if (what == AID_ASK && was) for (uint32_t n = 0; n < 4; n++) wr32(result + n * 4, made.of[made.next++]);
		return was;
	}
#endif
	const uint32_t p = ((U32 (*)(void *, U32, U32, U32))((GameInstance *)game)->t0.data[assistant].func)(game, which, at_, count);
#ifdef JIT_SIMULATED
	if (makes) note_made(p);
	if (what == AID_ASK && p) for (uint32_t n = 0; n < 4; n++) note_made(rd32(result + n * 4));
#endif
	return p;
}

// Whether the console's code is what runs: there, and on the PC in jit_simulated.c, if that's asked for.
static bool generated;
#ifndef _ARCH_PPC
static bool compared; // both are run each time
#endif
#ifndef _ARCH_PPC
typedef struct { uint32_t code, op, made; } Entry;
static struct { JitCode *codes; uint32_t code_count, code_room; Entry *entries; uint32_t used, room; } all;
#endif
const JitCode *(*jit_find)(uint32_t entry, uint32_t *op);
const JitCode *jit_code_of(uint32_t entry, uint32_t *op) {
#ifndef _ARCH_PPC
	if (game) return *op = all.entries[entry - 1].op, &all.codes[all.entries[entry - 1].code];
#endif
	return jit_find(entry, op);
}
// The op that has this `resume`, of those that make a call, or of the others, with the stack so high.
static uint32_t find_op(const JitCode *code, uint32_t resume, bool call, uint32_t top) {
	for (uint32_t n = 0; n < code->count; n++) if (code->resume[n] == resume && (call ? code->ops[n].op == J_CALL : code->height[n] == top)) return n;
	host_log("recompiler: left for %x with the stack at %u, which is nowhere", resume, top);
	return 0;
}
JitEnd jit_go_on(const JitCode *code, uint32_t locals, uint32_t counter, JitEnd left, uint32_t depth) {
	uint32_t start;
	if (!jit_callers.count) {
		if (left.resume == RETURNED) return left;
		return jit_reference(code, find_op(code, left.resume, false, left.top), locals, left.top, counter, depth);
	}
	const uint32_t from = jit_callers.from[--jit_callers.count], n = find_op(code, from, true, 0);
	const uint32_t base = code->height[n] - code->ops[n].b - 1;
	const JitCode *called = jit_code_of(jit_called[code->ops[n].a], &start);
	const JitEnd e = jit_go_on(called, locals + base * VALUE, counter, left, depth + 1);
	if (e.resume != RETURNED) return jit_callers.from[jit_callers.count++] = from, e;
	return jit_reference(code, n + 1, locals, base + 1, counter, depth);
}
uint32_t jit_mattering(const JitCode *code, JitEnd end, uint32_t callers, uint8_t *out) {
	uint32_t start;
	if (!callers && end.resume == RETURNED) return out[0] = 1;
	uint32_t *live = malloc(code->count * LIVE_WORDS * sizeof *live);
	jit_live(code, live);
	const uint32_t n = callers ? find_op(code, jit_callers.from[callers - 1], true, 0) : find_op(code, end.resume, false, end.top);
	const uint32_t top = callers ? code->height[n] - code->ops[n].b - 1 : end.top, count = callers ? top : code->cells;
	for (uint32_t c = 0; c < count; c++) out[c] = jit_matters(code, live, n, top, c);
	free(live);
	return callers ? count + jit_mattering(jit_code_of(jit_called[code->ops[n].a], &start), end, callers - 1, out + count) : count;
}
static uint32_t *words(uint32_t p, uint32_t count) {
	uint32_t *w = malloc((count + 1) * sizeof *w);
	if (w) for (uint32_t n = 0; n < count; n++) w[n] = rd32(p + 4 * n);
	return w;
}
static uint64_t jit_now_us(void) {
	struct timespec t;
	clock_gettime(CLOCK_MONOTONIC, &t);
	return (uint64_t)t.tv_sec * 1000000 + (uint64_t)t.tv_nsec / 1000;
}
// What compiling took, logged once 10 s have gone with some: Superfighters ran at 6 to 15 fps while the recompiler took
// on a hundred methods (2026-12-29), and whether the time went there wasn't known.
static struct { uint64_t since, us; uint32_t methods; } compiling;
static void jit_compile_timed(uint64_t began) {
	const uint64_t now = jit_now_us();
	if (!compiling.since) compiling.since = began;
	compiling.us += now - began, compiling.methods++;
	if (now - compiling.since >= 10000000) {
		host_log("recompiler: %u methods compiled in %u ms of the last %u s", (unsigned)compiling.methods,
			(unsigned)(compiling.us / 1000), (unsigned)((now - compiling.since) / 1000000));
		compiling.since = 0, compiling.us = 0, compiling.methods = 0;
	}
}
// `asked` is the address of a JitCode's fields but for the pointers being the game's.
U32 import_jit_compile(wasmModuleInstance *i, U32 asked, U32 entries_at) {
	(void)i;
	const uint64_t began = jit_now_us();
	const uint32_t count = rd32(asked + 16), frames = rd32(asked + 24);
	JitCode code = {.count = count, .frame_count = frames, .cells = rd32(asked + 28), .receiver = rd32(asked + 32)};
	uint32_t *ops = words(rd32(asked), count * 4), *starts = words(rd32(asked + 4), count), *resume = words(rd32(asked + 8), count),
		*height = words(rd32(asked + 12), count), *inner = words(rd32(asked + 20), frames * 4), *entries = calloc(count + 1, sizeof *entries);
	code.ops = (JitOp *)ops, code.starts = starts, code.resume = resume, code.height = height, code.frames = (JitFrame *)inner;
	bool done = count && ops && starts && resume && height && inner && entries;
	if (done && generated) done = jit_ppc_compile(&code, entries);
#ifndef _ARCH_PPC
	if (done && (!generated || compared)) {
		uint8_t *blocks = malloc(count);
		jit_blocks(&code, blocks);
		if (generated) for (uint32_t n = 0; n < count; n++) blocks[n] = entries[n] ? 2 : 0;
		if (all.code_count == all.code_room) all.codes = realloc(all.codes, (all.code_room = all.code_room * 2 + 64) * sizeof *all.codes);
		if (all.used + count > all.room) all.entries = realloc(all.entries, (all.room = (all.used + count) * 2) * sizeof *all.entries);
		for (uint32_t n = 0; n < count; n++) {
			if (!(blocks[n] & 2)) continue;
			all.entries[all.used] = (Entry){all.code_count, n, entries[n]};
			entries[n] = ++all.used;
		}
		all.codes[all.code_count++] = code;
		for (uint32_t n = 0; n < count; n++) wr32(entries_at + 4 * n, entries[n]);
		return free(blocks), free(entries), true;
	}
#endif
	if (done) for (uint32_t n = 0; n < count; n++) wr32(entries_at + 4 * n, entries[n]);
	free(ops), free(starts), free(resume), free(height), free(inner), free(entries);
	jit_compile_timed(began);
	return done;
}
// What the interpreter is to do in the high half, and the stack's height, locals included, in the low one.
U64 import_jit_run(wasmModuleInstance *i, U32 entry, U32 locals, U32 height, U32 counter) {
	(void)i;
	JitEnd e;
#ifndef _ARCH_PPC
	if (!generated || compared) {
		const Entry *at_entry = &all.entries[entry - 1];
		const JitCode *code = &all.codes[at_entry->code];
#ifdef JIT_SIMULATED
		if (compared) made.kept = true, made.count = made.next = 0, simulate_compared(code, at_entry->op, at_entry->made, locals, height, counter), made.next = 0;
#endif
		e = jit_reference(code, at_entry->op, locals, height, counter, 0);
#ifdef JIT_SIMULATED
		made.kept = false, made.count = made.next = 0;
#endif
	} else
#endif
		e = jit_ppc_run(entry, locals, height, counter);
	if (jit_callers.count) {
		// For the game.
		wr32(callers, jit_callers.count);
		for (uint32_t n = 0; n < jit_callers.count; n++) wr32(callers + 4 + 4 * n, jit_callers.from[n]);
		jit_callers.count = 0;
	}
	return (U64)e.resume << 32 | e.top;
}
// Forgets all code, which nothing may be running or run again, and takes where things are from now on, and the game's
// functions: those for maths, the one that makes objects, where the callers go of a method that's left, and
// the one for what else there is.
void import_jit_reset(wasmModuleInstance *i, U32 layout, U32 functions) {
	game = i;
	for (uint32_t n = 0; n < sizeof jit_layout / 4; n++) ((uint32_t *)&jit_layout)[n] = rd32(layout + 4 * n);
	for (uint32_t n = 0; n < MATHS - M_CALLED; n++) maths[n] = rd32(functions + 4 * n);
	maker = rd32(functions + 4 * (MATHS - M_CALLED)), callers = rd32(functions + 4 * (MATHS - M_CALLED + 1)), assistant = rd32(functions + 4 * (MATHS - M_CALLED + 2));
	memset(jit_called, 0, sizeof jit_called), jit_callers.count = 0;
#ifdef _ARCH_PPC
	generated = true;
#else
	const char *how = getenv("FPX_JIT");
	generated = how != NULL, compared = how && *how == '2';
	all.used = all.code_count = 0;
#endif
	if (generated) jit_ppc_reset();
}
// The entry where a method starts that others call.
void import_jit_called(wasmModuleInstance *i, U32 n, U32 entry) {
	(void)i;
	if (n >= CALLED) return;
#ifndef _ARCH_PPC
	jit_called[n] = entry;
	if (compared) entry = all.entries[entry - 1].made;
	if (!generated) return;
#endif
	jit_ppc_called(n, entry);
}
U32 import_jit_used(wasmModuleInstance *i) {
	(void)i;
#ifndef _ARCH_PPC
	if (!generated) return all.used * (U32)sizeof(JitOp);
#endif
	return jit_ppc_used();
}

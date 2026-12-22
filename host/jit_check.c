// Holds the recompiler's code to what jit.c says the ops do: programs made at random run through both. Where the code
// left early, jit.c's way goes on from there, as the interpreter would; what's in memory at the end has to be the same,
// but for locals that nothing reads any more.
#include "jit.h"

enum { LOCALS = 8, HEIGHT = 10, INNER_LOCALS = 5, FRAMES = 8, SPARE = 10, OBJECTS = 14, SLOTS = 4, ELEMENTS = 3 };
#ifndef LENGTH
enum { LENGTH = 48 };
#endif
enum { MOST = 340 + LENGTH };
enum { FRAME_CELLS = LOCALS + HEIGHT + 2 * (INNER_LOCALS + HEIGHT) + 4 };
enum { KEPT = 3, AT_FRAME = 64, AT_OBJECTS = AT_FRAME + (KEPT + 2) * FRAME_CELLS * VALUE, O_SLOTS = 32, O_ARRAY = O_SLOTS + SLOTS * VALUE, O_ELEMENTS = O_ARRAY + 16,
	OBJECT = 16 + O_ELEMENTS + ELEMENTS * VALUE, AT_CELL = AT_OBJECTS + OBJECTS * OBJECT, AT_COUNTER = AT_CELL + VALUE, SIZE = AT_COUNTER + 16 };
#define RETURNS 0xffffffffu // for a jump past the end of a method within another
enum { ARRAY = 5, VECTOR = 6, CLASS = 7 };
static const uint8_t kinds[OBJECTS] = {0, 0, 1, 2, 3, ARRAY, ARRAY, VECTOR, CLASS, CLASS}; // and those that get made
static uint32_t seed;
static uint32_t next(void) { return seed ^= seed << 13, seed ^= seed >> 17, seed ^= seed << 5; }
static uint32_t below(uint32_t n) { return (next() >> 8) % n; }
static uint32_t object_at(uint32_t n) { return AT_OBJECTS + n * OBJECT + 16; }

static struct Program {
	JitOp ops[MOST];
	uint32_t starts[MOST], resume[MOST], height[MOST], count;
	JitFrame frames[FRAMES];
	uint8_t makes[FRAMES]; // whether it's a constructor's
	uint32_t frame_count, cells;
	bool receiver;
	uint8_t likely[FRAME_CELLS + SLOTS]; // what a local or a slot mostly is, or 0
	uint32_t entry; // its first op's
	bool again; // it calls itself
} p, kept[KEPT]; // and those that later ones call
static uint32_t kept_count;
static JitCode code_of(const struct Program *q) { return (JitCode){q->ops, q->starts, q->resume, q->height, q->count, q->frames, q->frame_count, q->cells, q->receiver}; }
static const JitCode *find(uint32_t entry, uint32_t *op) {
	static JitCode codes[KEPT];
	uint32_t n = 0;
	while (n < KEPT - 1 && kept[n].entry != entry) n++;
	codes[n] = code_of(&kept[n]);
	return *op = 0, &codes[n];
}

static uint32_t any_int(void) {
	static const uint32_t some[] = {0, 1, 2, 0xffffffff, 0x7fffffff, 0x80000000, 31, 3};
	return below(3) ? some[below(8)] : next();
}
static double any_double(void) {
	static const double some[] = {0.0, -0.0, 1.0, -1.0, 2.5, 100.0, 0.5, 1e300, 2147483647.0, 4294967296.0, __builtin_inf(), __builtin_nan(""),
		-0.25, -2.75, 4503599627370497.0, 9.1e18, -9.3e18, 6442450943.0};
	return below(4) ? some[below(18)] : (int32_t)next() / 1024.0;
}
static uint64_t any_number(void) {
	const double d = any_double();
	uint64_t bits;
	memcpy(&bits, &d, 8);
	return bits;
}
static void any_value(uint32_t at_, uint32_t likely) {
	uint32_t kind = below(16);
	wr64(at_, 0), wr64(at_ + 8, 0);
	uint8_t *tag = at(at_);
	if (likely && below(8)) kind = likely == T_INT ? 0 : likely == T_NUMBER ? 5 : likely == T_BOOL ? 10 : 13;
	if (kind < 5) *tag = T_INT, wr32(at_ + 4, any_int());
	else if (kind < 10) *tag = T_NUMBER, wr_number(at_ + 8, any_double());
	else if (kind < 11) *tag = T_BOOL, tag[1] = (uint8_t)below(2);
	else if (kind < 12) *tag = below(2) ? T_UNDEFINED : T_NULL;
	else if (kind < 13) *tag = T_STRING, wr32(at_ + 4, 8 * below(4));
	else {
		const uint32_t n = below(SPARE);
		*tag = T_OBJECT, wr32(at_ + 4, kinds[n]), wr32(at_ + 8, object_at(n));
	}
}
static bool same(const JitCode *code, const uint8_t *a, const uint8_t *b, JitEnd end) {
	static uint8_t matter[ALL_CELLS + CELLS];
	const uint32_t cells = jit_mattering(code, end, jit_callers.count, matter);
	for (uint32_t c = 0; c < cells; c++) if (matter[c] && !jit_same(a + AT_FRAME + c * VALUE, b + AT_FRAME + c * VALUE)) return false;
	for (uint32_t n = 0; n < OBJECTS; n++) {
		if (memcmp(a + object_at(n) + O_ARRAY, b + object_at(n) + O_ARRAY, 12) || memcmp(a + object_at(n) - 4, b + object_at(n) - 4, 4)) return false;
		for (uint32_t k = 0; k < SLOTS; k++) if (!jit_same(a + object_at(n) + O_SLOTS + k * VALUE, b + object_at(n) + O_SLOTS + k * VALUE)) return false;
		for (uint32_t k = 0; k < ELEMENTS; k++) if (!jit_same(a + object_at(n) + O_ELEMENTS + k * VALUE, b + object_at(n) + O_ELEMENTS + k * VALUE)) return false;
	}
	return !memcmp(a + AT_COUNTER, b + AT_COUNTER, 4);
}

// How many values an op takes and leaves; false for those that program() makes itself.
static bool effect(uint32_t op, int *takes, int *leaves) {
	*takes = *leaves = 0;
	switch (op) {
	default: return false;
	case J_KILL: case J_INC_LOCAL_I: case J_DEC_LOCAL_I: break;
	case J_GET_LOCAL: case J_CONST: case J_DOUBLE: case J_OBJECT: case J_CELL: case J_LOCAL_SLOT: case J_LOCAL_SLOT_SLOT: *leaves = 1; break;
	case J_GET_LOCALS: *leaves = 2; break;
	case J_SET_LOCAL: case J_POP: case J_SET_SLOT_LOCAL: *takes = 1; break;
	case J_STORE_LOCAL: case J_GET_SLOT: case J_NOT: case J_TO_BOOL: case J_TO_INT: case J_TO_DOUBLE: case J_TO_UINT: case J_INC: case J_DEC: case J_INC_I:
	case J_DEC_I: case J_NEG_I: case J_BIT_NOT: case J_TO_CLASS: case J_NEG: case J_MATH: case J_LENGTH: case J_FINITE: case J_HOLDS: case J_LONG_ARRAY: *takes = *leaves = 1; break;
	case J_DUP: *takes = 1, *leaves = 2; break;
	case J_SWAP: *takes = *leaves = 2; break;
	case J_SET_SLOT: case J_SET_SLOT_INT: *takes = 2; break;
	case J_SET_INDEX: *takes = 3; break;
	case J_NIP: case J_ADD_I: case J_SUB_I: case J_MUL_I: case J_AND: case J_OR: case J_XOR: case J_SHL: case J_SHR: case J_USHR: case J_ADD: case J_SUB:
	case J_MUL: case J_DIV: case J_MOD: case J_LT: case J_LE: case J_GT: case J_GE: case J_EQ: case J_STRICT_EQ: case J_AS_CLASS: case J_IS_CLASS:
	case J_GET_INDEX: *takes = 2, *leaves = 1; break;
	}
	return true;
}
static uint32_t any_kinds(void) {
	static const uint8_t likely[] = {1 << T_INT, 1 << T_NUMBER, 1 << T_NUMBER, 1 << T_OBJECT, 1 << T_BOOL, 1 << T_INT | 1 << T_NUMBER, 0x7f, 1 << T_NULL | 1 << T_OBJECT};
	return below(3) ? (likely[below(8)] | (uint32_t)likely[below(8)] << 8 | (uint32_t)likely[below(8)] << 16) : 0;
}
static uint32_t any_class(void) { return below(3) * 8; }
static void operands(JitOp *o, const JitFrame *f) {
	uint64_t bits;
	const uint32_t locals = f->base ? f->locals : LOCALS, first = p.receiver && !f->base ? 1 : 0;
	o->a = o->b = 0, o->c = any_kinds();
	switch (o->op) {
	case J_GET_LOCALS: o->b = f->base + below(locals); // fall through
	case J_GET_LOCAL: o->a = f->base + below(locals); break;
	case J_SET_LOCAL: case J_STORE_LOCAL: case J_KILL: case J_INC_LOCAL_I: case J_DEC_LOCAL_I: o->a = f->base + first + below(locals - first); break;
	case J_CONST: {
		static const uint8_t tags[] = {T_UNDEFINED, T_NULL, T_BOOL, T_INT, T_INT, T_INT, T_STRING};
		o->a = tags[below(7)], o->b = o->a == T_BOOL ? below(2) : o->a == T_STRING ? 8 : o->a == T_INT ? any_int() : 0;
		break;
	}
	case J_DOUBLE: bits = any_number(), o->a = (uint32_t)bits, o->b = (uint32_t)(bits >> 32); break;
	case J_OBJECT: o->b = below(SPARE), o->a = kinds[o->b], o->b = object_at(o->b); break;
	case J_CELL: o->b = below(SLOTS), o->a = object_at(0) + O_SLOTS + o->b * VALUE; break;
	case J_GET_SLOT: case J_SET_SLOT: case J_SET_SLOT_INT: o->a = below(SLOTS); break;
	case J_LOCAL_SLOT: case J_LOCAL_SLOT_SLOT: case J_SET_SLOT_LOCAL: o->a = f->base + below(locals), o->b = below(SLOTS), o->c = below(SLOTS); break;
	case J_TO_CLASS: o->a = any_class(), o->b = o->a ? any_class() : 0; if (!below(5)) o->a = A_STRING, o->b = 0; break;
	case J_AS_CLASS: case J_IS_CLASS: o->a = 8 + 8 * below(2), o->b = any_class(); break;
	case J_GET_INDEX: case J_SET_INDEX: o->a = !below(4); break;
	case J_MATH: o->a = below(MATHS); break;
	case J_LENGTH: case J_FINITE: o->a = below(2); break;
	case J_HOLDS: o->a = below(SLOTS), o->b = object_at(CLASS + 1), o->c = 0; break;
	}
}
static void emit(uint32_t frame, uint32_t height, uint32_t op, uint32_t a, uint32_t b, uint32_t c) {
	if (p.count == MOST) return;
	p.height[p.count] = height, p.resume[p.count] = frame << FRAME_OF | p.count, p.starts[p.count] = 0;
	p.ops[p.count++] = (JitOp){op, a, b, c};
}
// Ops of a frame, in stretches that begin with base_depth values on its stack, so that a jump may go to any of them.
static void program(uint32_t frame, uint32_t wanted, unsigned nesting) {
	const JitFrame f = p.frames[frame];
	const uint32_t bottom = f.base + f.locals, from = p.count;
	uint32_t stretches[24], stretch_count = 0, returns[8], return_count = 0;
	const int base_depth = (int)below(3);
	int depth = 0;
	while (depth < base_depth) emit(frame, bottom + (uint32_t)depth, J_GET_LOCAL, f.base + below(f.locals), 0, 0), depth++;
	stretches[stretch_count++] = p.count;
	while (p.count - from < wanted) {
		const uint32_t height = bottom + (uint32_t)depth, what = below(100);
		int takes, leaves;
		if (what < 14 && stretch_count < 23) {
			// Only from where the stack is as its target has it.
			static const uint8_t jumps[] = {J_JUMP, J_IF_TRUE, J_IF_FALSE, J_IF_LOCAL_TRUE, J_IF_LOCAL_FALSE, J_POP_JUMP, J_SWITCH, J_IF_TRUE, J_IF_FALSE, J_IF_TABLE};
			const uint32_t op = jumps[below(10)];
			const bool pops = op == J_IF_TRUE || op == J_IF_FALSE || op == J_POP_JUMP || op == J_SWITCH;
			if (depth - pops != base_depth) continue;
			if (op == J_IF_TABLE) {
				if (!depth) continue;
				emit(frame, height, op, 100 + 100 * below(2), below((uint32_t)depth), 0);
				stretches[stretch_count++] = p.count;
				continue;
			}
			const uint32_t cases = below(4);
			emit(frame, height, op, op == J_SWITCH ? cases : 0, 0, any_kinds());
			if (op == J_SWITCH) for (uint32_t n = 0; n < cases; n++) emit(frame, height - 1, J_CASE, 0, 0, 0);
			depth = base_depth, stretches[stretch_count++] = p.count;
			continue;
		}
		if (what < 18) {
			// A stretch may begin anywhere the stack's right.
			if (depth == base_depth && stretch_count < 23 && stretches[stretch_count - 1] != p.count) stretches[stretch_count++] = p.count;
			continue;
		}
		if (what < 21) {
			if (!depth || stretch_count >= 23) continue;
			if (frame && return_count == 8) continue;
			emit(frame, height, frame ? J_LEAVE : J_RETURN, frame, frame ? p.makes[frame] : 0, 0);
			if (frame) returns[return_count++] = p.count, emit(f.outer, f.height + !p.makes[frame], J_JUMP, 0, 0, RETURNS);
			depth = base_depth, stretches[stretch_count++] = p.count;
			continue;
		}
		if (what < 27) {
			const uint32_t arguments = below(4);
			if (kept_count < KEPT ? !below(2) : below(3)) {
				const uint32_t which = below(kept_count + 1), from_op = p.count, makes = !below(3);
				if ((uint32_t)depth < arguments + 1 || which == KEPT || (which == kept_count && p.again)) continue;
				p.again |= which == kept_count;
				emit(frame, height, J_RECEIVER, 100 * below(3), arguments, 0), emit(frame, height, J_READY, which, arguments, 0);
				if (arguments && below(2)) emit(frame, height, J_ARGUMENT, below(arguments) | (any_kinds() & 0xff) << 8, J_TO_DOUBLE, 0);
				if (makes) emit(frame, height, J_NEW, below(SLOTS), object_at(CLASS + 1), arguments), emit(frame, height, J_UNDER, arguments, 0, 0);
				emit(frame, height + makes, J_CALL, which, arguments, LOCALS);
				if (makes) emit(frame, height + 1 - arguments, J_POP, 0, 0, 0);
				for (uint32_t n = from_op; n < p.count; n++) p.resume[n] = frame << FRAME_OF | from_op;
				depth -= (int)arguments;
				continue;
			}
			if ((uint32_t)depth < arguments + 1 || nesting == 2 || p.frame_count == FRAMES) continue;
			const uint32_t inner = p.frame_count++, call = p.count;
			const uint32_t makes = !below(3);
			p.frames[inner] = (JitFrame){f.base + f.locals + HEIGHT, arguments + 1 + below(INNER_LOCALS - 3), frame, height - arguments - 1 + makes};
			if (!makes) emit(frame, height, J_RECEIVER, 100 * below(3), arguments, 0);
			for (uint32_t n = 0; n < arguments; n++) {
				static const uint8_t to[] = {J_TO_INT, J_TO_UINT, J_TO_DOUBLE, J_TO_BOOL};
				if (below(4)) emit(frame, height, J_ARGUMENT, n | (any_kinds() & 0xff) << 8, to[below(4)], 0);
				else emit(frame, height, J_ARGUMENT_CLASS, n | (any_kinds() & 0xff) << 8, any_class(), any_class());
			}
			if (makes) emit(frame, height, J_NEW, below(SLOTS), object_at(CLASS + 1), arguments);
			emit(frame, height, J_ENTER, inner, arguments, makes);
			p.makes[inner] = (uint8_t)makes;
			for (uint32_t n = call; n < p.count; n++) p.resume[n] = frame << FRAME_OF | call;
			program(inner, 3 + below(16), nesting + 1);
			depth -= (int)arguments;
			continue;
		}
		if (what < 28) {
			emit(frame, height, J_EXIT, below(2), 0, 0);
			continue;
		}
		if (what < 30 && below(2)) {
			const uint32_t count = 1 + below(3), gives = below(2);
			if ((uint32_t)depth < count || depth == HEIGHT) continue;
			emit(frame, height, J_ASK, below(100), count | below(4) << 8, gives), depth += (int)gives - (int)count;
			continue;
		}
		if (what < 30) {
			const uint32_t count = below(ELEMENTS + 1);
			if ((uint32_t)depth < count || depth == HEIGHT) continue;
			emit(frame, height, J_ARRAY, count, 0, 0), depth += 1 - (int)count;
			continue;
		}
		if (what < 34) {
			// What those at random seldom come to: something put in an array, or in an object.
			const uint32_t array = below(2), o = array ? 5 + below(2) : below(5);
			if (depth + 3 > HEIGHT) continue;
			if (below(3)) emit(frame, height, J_OBJECT, kinds[o], object_at(o), 0);
			else emit(frame, height, J_GET_LOCAL, f.base + below(f.locals), 0, 0);
			if (array) emit(frame, height + 1, J_CONST, T_INT, below(ELEMENTS + 1), 0);
			if (below(3)) emit(frame, height + 1 + array, J_GET_LOCAL, f.base + below(f.locals), 0, 0);
			else emit(frame, height + 1 + array, J_OBJECT, 0, object_at(below(2)), 0);
			emit(frame, height + 2 + array, array ? J_SET_INDEX : J_SET_SLOT, array ? 0 : below(SLOTS), 0, any_kinds());
			continue;
		}
		if (what < 37) {
			// A calculation, with numbers from slots and locals.
			if (depth + 5 > HEIGHT || p.count + 100 > MOST || f.locals < 4) continue;
			const uint32_t both = 1 << T_NUMBER | 1 << (T_NUMBER + 8), first = height;
#define NUMBER(at) emit(frame, at, J_DOUBLE, (uint32_t)any, (uint32_t)(any >> 32), 0)
			for (uint32_t n = 0; n < 2; n++) {
				const uint32_t o = object_at(below(5));
				emit(frame, first, J_OBJECT, 0, o, 0), emit(frame, first + 1, J_SET_LOCAL, f.base + n, 0, 0);
				for (uint32_t k = below(4); k--;) {
					const uint64_t any = any_number();
					emit(frame, first, J_OBJECT, 0, o, 0), NUMBER(first + 1), emit(frame, first + 2, J_SET_SLOT, below(SLOTS), 0, below(2) ? both : 0);
				}
			}
			const uint64_t any = any_number();
			NUMBER(first), emit(frame, first + 1, J_SET_LOCAL, f.base + 2, 0, 0);
#undef NUMBER
			uint32_t top = first;
			for (uint32_t k = 4 + below(24); k--;) {
				const uint32_t does = below(12);
				if (top < first + 2 || (does < 6 && top < first + 5)) {
					if (does < 4) emit(frame, top, J_LOCAL_SLOT, f.base + below(2), below(SLOTS), 0);
					else if (does == 4) emit(frame, top, J_LOCAL_SLOT_SLOT, f.base + below(2), below(SLOTS), below(SLOTS));
					else emit(frame, top, J_GET_LOCAL, f.base + below(f.locals), 0, 0);
					top++;
				} else if (does == 6) emit(frame, top, J_SET_SLOT_LOCAL, f.base + below(3), below(SLOTS), 0), top--;
				else if (does == 7) emit(frame, top--, J_SET_LOCAL, f.base + 2 + below(f.locals - 2), 0, 0);
				else if (does == 8) emit(frame, top, below(2) ? J_NEG : J_MATH, below(M_CALLED), 0, 1 << T_NUMBER);
				else emit(frame, top--, J_ADD + below(4), 0, 0, below(8) ? both : any_kinds());
			}
			while (top > first) emit(frame, top--, J_POP, 0, 0, 0);
			continue;
		}
		const uint32_t op = 1 + below(JIT_OP_COUNT - 1);
		if (!effect(op, &takes, &leaves) || depth < takes || depth - takes + leaves > HEIGHT) continue;
		emit(frame, height, op, 0, 0, 0), operands(&p.ops[p.count - 1], &f);
		depth += leaves - takes;
		if (!frame && !below(40)) emit(frame, bottom + (uint32_t)depth, J_EXIT, 0, 0, 0);
		if (!frame && !below(40) && p.count < MOST) emit(frame, bottom + (uint32_t)depth, J_KILL, LOCALS - 1, 0, 0), p.starts[p.count - 1] = START;
	}
	while (!depth) emit(frame, bottom, J_GET_LOCAL, f.base, 0, 0), depth++;
	const uint32_t end = p.count;
	if (frame) emit(frame, bottom + (uint32_t)depth, J_LEAVE, frame, p.makes[frame], 0);
	else emit(frame, bottom + (uint32_t)depth, below(2) ? J_RETURN : J_EXIT, 1, 0, 0);
	for (uint32_t n = from; n < end && n < p.count; n++) {
		JitOp *o = &p.ops[n];
		if (p.resume[n] >> FRAME_OF != frame) continue;
		uint32_t t = stretches[below(stretch_count)];
		// Mostly ahead.
		for (int k = 0; k < 3 && t <= n; k++) t = stretches[below(stretch_count)];
		if (t >= p.count) t = stretches[0];
		if (o->op == J_IF_LOCAL_TRUE || o->op == J_IF_LOCAL_FALSE) o->a = f.base + below(f.locals), o->b = t;
		else if (o->op == J_SWITCH) o->b = t;
		// Which only goes ahead.
		else if (o->op == J_IF_TABLE) { if (t > n) o->c = t; else *o = (JitOp){J_IF_LOCAL_TRUE, f.base, t, 0}; }
		else if ((o->op >= J_JUMP && o->op <= J_POP_JUMP) || o->op == J_CASE) {
			if (o->op != J_JUMP || o->c != RETURNS) o->a = t;
		}
	}
	for (uint32_t n = 0; n < return_count; n++) if (returns[n] < MOST) p.ops[returns[n]].a = p.count;
}

static uint32_t times_made;
static uint32_t make(uint32_t class) {
	const uint32_t o = object_at(SPARE + times_made++ % (OBJECTS - SPARE));
	wr32(o - 4, 12), wr32(o + 8, class == object_at(CLASS + 1) ? 8 : 16);
	for (uint32_t k = 0; k < SLOTS; k++) wr64(o + O_SLOTS + k * VALUE, k & 1), wr64(o + O_SLOTS + k * VALUE + 8, 0);
	return o;
}

// What stands in for the game's arrays, with room for ELEMENTS.
static uint32_t assist(uint32_t which, uint32_t from, uint32_t count) {
	if ((which & 0xff) == AID_ASK) {
		if (*(uint8_t *)at(from) == T_UNDEFINED) return 0;
		if (which >> 17 & 1 && *(uint8_t *)at(from) == T_OBJECT) memcpy(at(rd32(from + 8) + O_SLOTS + count % SLOTS * VALUE), at(from + ((which >> 8 & 0xff) - 1) * VALUE), VALUE);
		memcpy(at(from + (which >> 8 & 0xff) * VALUE), at(from), VALUE);
		return 1;
	}
	if (which == AID_IS) return count == 8 && rd32(from + 8) == 16;
	const uint32_t n = rd32(from + (which == AID_SET ? VALUE : 0) + 4);
	uint32_t o = which == AID_TELL ? from : which == AID_SET ? rd32(from + 8) : 0;
	if (which == AID_SET && (rd32(o + O_ARRAY) || n >= ELEMENTS)) return 0;
	if (which == AID_LONG_ARRAY && n > ELEMENTS) return 0;
	if (!o) {
		o = make(object_at(CLASS + 1));
		wr32(o + O_ARRAY, 0), wr32(o + O_ARRAY + 4, o + O_ELEMENTS), wr32(o + O_ARRAY + 8, which == AID_ARRAY ? count : n);
		for (uint32_t k = 0; k < ELEMENTS; k++) {
			wr64(o + O_ELEMENTS + k * VALUE, 0), wr64(o + O_ELEMENTS + k * VALUE + 8, 0);
			if (which == AID_ARRAY && k < count) memcpy(at(o + O_ELEMENTS + k * VALUE), at(from + k * VALUE), VALUE);
			else *(uint8_t *)at(o + O_ELEMENTS + k * VALUE) = 7;
		}
		return o;
	}
	wr32(o - 4, rd32(o - 4) & ~3u);
	if (which == AID_TELL) return 1;
	for (uint32_t k = rd32(o + O_ARRAY + 8); k < n; k++) *(uint8_t *)at(o + O_ELEMENTS + k * VALUE) = 7;
	if (n >= rd32(o + O_ARRAY + 8)) wr32(o + O_ARRAY + 8, n + 1);
	memcpy(at(o + O_ELEMENTS + n * VALUE), at(from + 2 * VALUE), VALUE);
	return 1;
}

unsigned check_jit(uint32_t from_seed) {
	static uint64_t memory[(SIZE + 7) / 8], first[(SIZE + 7) / 8], plain[(SIZE + 7) / 8];
	static uint32_t entries[MOST];
	uint8_t *const data = game_memory.data, *const base = game_base;
	unsigned wrong = 0, refused = 0, runs = 0, early = 0, calls = 0, wrong_ops[JIT_OP_COUNT] = {0};
	static const char *const names[] = {
#define X(name) #name,
		JIT_OPS(X)
#undef X
	};
	game_memory.data = game_base = (uint8_t *)memory;
#ifndef _ARCH_PPC
	const uint64_t size = game_memory.size;
	game_memory.size = sizeof memory;
#endif
	jit_layout = (JitLayout){.slots = 0, .slot_count = 4, .header = -4u, .class = 8, .table = 12, .odd = 1 << 2 | 1 << 3, .array = ARRAY, .vector = VECTOR,
		.class_object = CLASS, .array_sparse = O_ARRAY, .array_at = O_ARRAY + 4, .array_count = O_ARRAY + 8, .array_hole = 7,
		.vector_at = O_ARRAY + 4, .vector_count = O_ARRAY + 8, .class_of = O_ARRAY + 12, .plain = 0,
		.cells_end = AT_FRAME + KEPT * FRAME_CELLS * VALUE};
	jit_make = make, jit_find = find, jit_assist = assist;
	seed = from_seed;
	// As many as there's room for, since Xenia goes on running what was at an address before.
	jit_ppc_reset();
	// Which class a class's object is of never changes.
	for (uint32_t n = 0; n < OBJECTS; n++) wr32(object_at(n) + O_ARRAY + 12, 8 + n % 2 * 8);
	for (unsigned round = 0; jit_ppc_used() < 3900000 && refused < 100000; round++) {
		if (round % 40 == 0) {
			// Others to call.
			for (uint32_t n = 0; n < KEPT; n++) jit_called[n] = 0, jit_ppc_called(n, 0);
			kept_count = 0;
		}
		p.count = 0, p.again = false, p.frame_count = 1, p.receiver = below(2), p.cells = FRAME_CELLS;
		p.frames[0] = (JitFrame){0, LOCALS, 0, 0};
		for (uint32_t n = 0; n < sizeof p.likely; n++) p.likely[n] = (uint8_t[]){0, T_INT, T_NUMBER, T_NUMBER, T_OBJECT, T_BOOL}[below(6)];
		program(0, 8 + below(LENGTH - 8), 0);
		// One that didn't get its end is no good.
		if (p.count >= MOST - 40) continue;
		const JitCode code = code_of(&p);
		memset(entries, 0, sizeof entries);
		if (!jit_ppc_compile(&code, entries)) { refused++; continue; }
		if (kept_count < KEPT && entries[0]) {
			p.entry = entries[0], kept[kept_count] = p;
			jit_called[kept_count] = p.entry, jit_ppc_called(kept_count++, p.entry);
		}
		for (unsigned turn = 0; turn < 12; turn++) {
			uint32_t from = below(p.count);
			while (from && !entries[from]) from--;
			if (!entries[from]) continue;
			memset(memory, 0, sizeof memory);
			for (uint32_t n = 0; n < FRAME_CELLS; n++) any_value(AT_FRAME + n * VALUE, p.likely[n]);
			if (p.receiver) ((uint8_t *)at(AT_FRAME))[0] = T_OBJECT, wr32(AT_FRAME + 4, 0), wr32(AT_FRAME + 8, object_at(below(2)));
			for (uint32_t n = 0; n < OBJECTS; n++) {
				const uint32_t o = object_at(n);
				wr32(o - 4, 12 + below(8) / 2), wr32(o, o + O_SLOTS), wr32(o + 4, SLOTS), wr32(o + 8, 8 + 8 * below(2)), wr32(o + 12, 100 + 100 * below(2));
				for (uint32_t k = 0; k < SLOTS; k++) {
					any_value(o + O_SLOTS + k * VALUE, p.likely[FRAME_CELLS + k]);
					// One to make objects of.
					if (!below(3)) wr64(o + O_SLOTS + k * VALUE, 0), *(uint8_t *)at(o + O_SLOTS + k * VALUE) = T_OBJECT, wr32(o + O_SLOTS + k * VALUE + 4, CLASS), wr32(o + O_SLOTS + k * VALUE + 8, object_at(CLASS + 1));
				}
				wr32(o + O_ARRAY, !below(8)), wr32(o + O_ARRAY + 4, o + O_ELEMENTS), wr32(o + O_ARRAY + 8, below(ELEMENTS + 1)), wr32(o + O_ARRAY + 12, 8 + n % 2 * 8);
				for (uint32_t k = 0; k < ELEMENTS; k++) {
					any_value(o + O_ELEMENTS + k * VALUE, 0);
					if (!below(6) && kinds[n] == ARRAY) *(uint8_t *)at(o + O_ELEMENTS + k * VALUE) = 7;
				}
			}
			wr32(AT_COUNTER, TIMEOUT_ACTIONS - 30);
			memcpy(first, memory, sizeof memory);
			times_made = 0;
			const JitEnd a = jit_reference(&code, from, AT_FRAME, p.height[from], AT_COUNTER, 0);
			const JitCallers callers = jit_callers;
			jit_callers.count = 0;
			memcpy(plain, memory, sizeof memory), memcpy(memory, first, sizeof memory), times_made = 0;
			const JitEnd left = jit_ppc_run(entries[from], AT_FRAME, p.height[from], AT_COUNTER);
			const uint32_t deep = jit_callers.count;
			const JitEnd b = jit_go_on(&code, AT_FRAME, AT_COUNTER, left, 0);
			runs++, early += left.resume != b.resume || deep != jit_callers.count, calls += deep != 0 || callers.count != 0;
			const bool fine = a.resume == b.resume && a.top == b.top && callers.count == jit_callers.count && !memcmp(callers.from, jit_callers.from, callers.count * 4) &&
				same(&code, (uint8_t *)plain, (uint8_t *)memory, a);
			jit_callers.count = 0;
			if (fine) continue;
			if (wrong++ < 3) {
				host_log("recompiler: program %u from %u turn %u: at %x and %x, stack %u and %u, left at %x with %u callers", round, from, turn, a.resume, b.resume, a.top, b.top, left.resume, deep);
				for (uint32_t c = 0; c < KEPT * FRAME_CELLS; c++) {
					const uint32_t v = AT_FRAME + c * VALUE;
					const uint8_t *q = (uint8_t *)plain + v, *r = (uint8_t *)memory + v, *s = (uint8_t *)first + v;
					if (memcmp(q, r, VALUE) || memcmp(q, s, VALUE)) host_log("cell %u: %02x %02x%02x%02x%02x should be %02x %02x%02x%02x%02x, was %02x", c, r[0], r[4], r[5], r[14], r[15], q[0], q[4], q[5], q[14], q[15], s[0]);
				}
				const uint32_t *ppc = jit_ppc_code(entries[from]);
				for (uint32_t n = 0; n < 160 && wrong == 1; n += 8) host_log("code %08x: %08x %08x %08x %08x %08x %08x %08x %08x", (uint32_t)(uintptr_t)(ppc + n), ppc[n], ppc[n + 1], ppc[n + 2], ppc[n + 3], ppc[n + 4], ppc[n + 5], ppc[n + 6], ppc[n + 7]);
				for (uint32_t n = 0; n < p.count; n++) host_log("  %u%s %s %x %x %x  height %u resume %x", n, p.starts[n] ? "*" : entries[n] ? "+" : "", names[p.ops[n].op], p.ops[n].a, p.ops[n].b, p.ops[n].c, p.height[n], p.resume[n]);
			}
			for (uint32_t n = from; n < p.count; n++) wrong_ops[p.ops[n].op]++;
		}
	}
	host_log("recompiler: %u wrong of %u runs; %u left early, %u in one that was called; %u programs refused", wrong, runs, early, calls, refused);
	game_memory.data = data, game_base = base;
#ifndef _ARCH_PPC
	game_memory.size = size;
#endif
	memset(&jit_layout, 0, sizeof jit_layout);
	return wrong;
}

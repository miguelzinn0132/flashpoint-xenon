// The recompiler's ops, as Ruffle's core/src/avm2/jit.rs writes them: four words each, the op and up to three operands.
// The stack's top is at the right: "object value" is a value over an object. The last operand of many is what kinds of
// values were seen there while the interpreter still ran the method: a bit for each tag, from bit 0 for the value on
// top, from bit 8 for the one below it, and from bit 16 for the one below that. 0 says nothing was seen.
#pragma once
#include "host.h"

#define JIT_OPS(X) \
	X(EXIT) /* left to the interpreter; whether that may read any local */ \
	X(GET_LOCAL) X(GET_LOCALS) X(SET_LOCAL) X(STORE_LOCAL) X(KILL) X(POP) X(DUP) X(SWAP) X(NIP) /* drops what's below the top */ \
	X(CONST) /* tag, payload */ X(DOUBLE) /* low, high */ X(OBJECT) /* kind, pointer */ X(CELL) /* a value's address, its slot */ \
	X(GET_SLOT) X(LOCAL_SLOT) X(LOCAL_SLOT_SLOT) X(SET_SLOT) X(SET_SLOT_LOCAL) /* local, slot */ X(SET_SLOT_INT) \
	X(JUMP) X(IF_TRUE) X(IF_FALSE) X(IF_LOCAL_TRUE) /* local, target */ X(IF_LOCAL_FALSE) X(POP_JUMP) \
	X(SWITCH) /* how many cases, target without one; that many of these follow: */ X(CASE) /* target */ \
	X(NOT) X(TO_BOOL) X(TO_INT) X(TO_DOUBLE) X(TO_UINT) \
	X(ADD_I) X(SUB_I) X(MUL_I) X(INC) X(DEC) X(INC_I) X(DEC_I) X(INC_LOCAL_I) X(DEC_LOCAL_I) X(NEG_I) \
	X(AND) X(OR) X(XOR) X(BIT_NOT) X(SHL) X(SHR) X(USHR) X(ADD) X(SUB) X(MUL) X(DIV) X(MOD) X(NEG) \
	X(MATH) /* which of the below; takes a number */ \
	X(LT) X(LE) X(GT) X(GE) X(EQ) X(STRICT_EQ) \
	X(TO_CLASS) /* class, or 0 for any, or A_STRING; one below it that was seen, or 0 */ \
	X(AS_CLASS) X(IS_CLASS) /* the class's object is on top; the class it was seen to be of, and one below that, or 0 */ \
	X(GET_INDEX) X(SET_INDEX) /* whether it's a vector */ \
	X(RETURN) /* the top is what the method gives */ \
	/* A method within another. First its receiver, which has to have a method table, or be any object if that's 0; how \
	   far down it is. Then each argument: how far down, with the kinds seen from bit 8 on; what it's made, as TO_DOUBLE
	   and such; or a class, and one below it. */ \
	X(RECEIVER) X(ARGUMENT) X(ARGUMENT_CLASS) \
	/* Or for a constructor: makes an object of the class whose object is in this slot of the receiver, and has to be this \
	   one, in the receiver's place; how many arguments are above. */ \
	X(NEW) \
	X(ENTER) /* frame, how many arguments: they and the receiver become its first locals; whether the receiver stays */ \
	X(LEAVE) /* frame; whether it's without its result */ \
	/* Another method's own code, whose frame starts with its receiver and arguments, and leaves what it gives in the \
	   receiver's place: which of those that others call, and how many arguments. READY is that there's code for it, and \
	   room; CALL also has how many locals it has. */ \
	X(READY) X(CALL) \
	X(UNDER) /* a copy of the one so far down, just above that */ \
	X(IF_TABLE) /* goes ahead to c unless the object so far down (b) has this method table */ \
	X(HOLDS) /* leaves unless this slot of the one so far down (c) has this object */ \
	X(ARRAY) /* of so many values */ X(LONG_ARRAY) /* of as many holes as the value on top says */ \
	X(LENGTH) /* of an array, or whether it's a vector */ X(FINITE) /* whether a number is, or isn't one */ \
	X(ASK) /* has Ruffle do something, a, with so many values (b, and from bit 8 on whether that changes arrays, 1, or slots, 2); whether \
	   it gives something in their place */
#define X(name) J_##name,
enum { JIT_OPS(X) JIT_OP_COUNT };
#undef X
enum { M_SQRT, M_ABS, M_FLOOR, M_CEIL, M_ROUND, M_CALLED /* those from here on are functions of the game's */, M_SIN = M_CALLED, M_COS, MATHS };
// A value's tags; its bool is at 1, int at 4, number at 8, and an object's kind at 4 and pointer at 8.
enum { T_UNDEFINED, T_NULL, T_BOOL, T_NUMBER, T_INT, T_STRING, T_OBJECT, TAGS };
enum { A_STRING = 1 }; // where a class goes
enum { VALUE = 16, TIMEOUT_ACTIONS = 10000 };
typedef struct { uint32_t op, a, b, c; } JitOp;
// Where things are in Ruffle's objects, which it finds out as it starts: in any object its slots, how many there are,
// the collector's word, its class and method table; the kinds of objects that == does more for than to see if they're the
// same one, a bit for each, and the kinds that arrays, vectors and classes are; in an array the word that's 0 if it has its values in a row, their address and count, and the tag of one that
// isn't there; the same two in a vector; the class that a class's object is of; the kind of objects without anything special.
typedef struct {
	uint32_t slots, slot_count, header, class, table, odd, array, vector, class_object;
	uint32_t array_sparse, array_at, array_count, array_hole, vector_at, vector_count, class_of, plain;
	uint32_t cells_end; // where the last frame may start, for there's no more than so much for them all
} JitLayout;
extern JitLayout jit_layout;

// The values of a frame and those of methods within it are in a row of cells: the method's locals, then its stack, then
// the locals and stack of a method within it. `base` is a frame's first cell, `outer` the frame it's called from, and
// `height` that one's height without the receiver and arguments. The first is the method itself.
typedef struct { uint32_t base, locals, outer, height; } JitFrame;
enum { START = 1, CATCH = 2 }; // of `starts`: something else than a jump or the op before gets there; a handler
typedef struct {
	const JitOp *ops;
	const uint32_t *starts, *resume, *height; // height: where the stack's top is before the op, in cells, or 0 if nothing gets there
	uint32_t count;
	const JitFrame *frames;
	uint32_t frame_count, cells;
	uint32_t receiver; // whether local 0 is an object for as long as it runs
} JitCode;

// What a run gives: `resume` of the op that the interpreter is to do, or RETURNED, and the stack's height then, in cells.
typedef struct { uint32_t resume, top; } JitEnd;
enum { RETURNED = 0xffffffffu };
enum { FRAME_OF = 20 }; // resume has the frame from this bit on, and Ruffle's op below it
// The entries where methods start that others call, or 0.
enum { CALLED = 4096, DEEPEST = 24 };
extern uint32_t jit_called[CALLED];
void jit_ppc_called(uint32_t n, uint32_t entry);
// Where a method leaves for the interpreter that others called, `resume` of their calls, the innermost first. What the
// run gives is the innermost method's then.
typedef struct { uint32_t count, from[DEEPEST]; } JitCallers;
extern JitCallers jit_callers;
// jit.c: does the ops one by one. The generated code is to do the same. `depth` is how many
// callers it has.
JitEnd jit_reference(const JitCode *code, uint32_t n, uint32_t locals, uint32_t top, uint32_t counter, uint32_t depth);
// Which code is an entry's, and which of its ops. Without a game it's jit_find.
extern const JitCode *(*jit_find)(uint32_t entry, uint32_t *op);
const JitCode *jit_code_of(uint32_t entry, uint32_t *op);
// To check a run: goes on from where it left, till the reference leaves, and which cells matter then, in all the frames.
JitEnd jit_go_on(const JitCode *code, uint32_t locals, uint32_t counter, JitEnd left, uint32_t depth);
uint32_t jit_mattering(const JitCode *code, JitEnd end, uint32_t callers, uint8_t *out);
// Where code may be entered: 1 for an op that starts a block, plus 2 where that's worth it from the interpreter.
void jit_blocks(const JitCode *code, uint8_t *out);
bool jit_jumps(const JitOp *o, uint32_t *target);
// Which cells the ops from each on may read before they write them: LIVE_WORDS words for each op.
enum { CELLS = 512, LIVE_WORDS = CELLS / 32, ALL_CELLS = CELLS * (DEEPEST + 1) };
void jit_live(const JitCode *code, uint32_t *live);
// Whether the interpreter may read a cell if op n is left to it, with the stack so high.
bool jit_matters(const JitCode *code, const uint32_t *live, uint32_t n, uint32_t top, uint32_t cell);
bool jit_same(const uint8_t *a, const uint8_t *b); // two values
double jit_math(uint32_t which, double x);
// A new object of a class, for which the game has a function; without a game it's jit_make.
uint32_t jit_new(uint32_t class);
extern uint32_t (*jit_make)(uint32_t class);
// What else the game does for the code: tells the collector that an object is about to have another in it; puts a value in
// an array where it has none yet, all three from the address on; makes an array of so many values from there on, or as
// long as the int there; says whether an object is of a class or one below it, for which `count` has the class; or
// what ASK is for, with its a as `count` and its b from bit 8 on, and what that gives just after the values. Gives the
// array, or 0 if that's left to the interpreter. Without a game it's jit_assist.
enum { AID_TELL, AID_SET, AID_ARRAY, AID_LONG_ARRAY, AID_IS, AID_ASK };
uint32_t jit_aid(uint32_t which, uint32_t at, uint32_t count);
extern uint32_t (*jit_assist)(uint32_t which, uint32_t at, uint32_t count);
void jit_again(void); // the same ops are about to run again, and get the same objects
// A number as an integer, which wraps around; false for what's left to the interpreter.
bool jit_whole(double d, uint32_t *n);

// jit_ppc.c. The entries are offsets into the code plus 1, or 0. False if the method can't be compiled.
bool jit_ppc_compile(const JitCode *code, uint32_t *entries);
JitEnd jit_ppc_run(uint32_t entry, uint32_t locals, uint32_t top, uint32_t counter);
void jit_ppc_reset(void);
uint32_t jit_ppc_used(void);
const uint32_t *jit_ppc_code(uint32_t entry); // for check_jit
// jit_check.c: runs programs made at random through both, and logs how many came out different.
unsigned check_jit(uint32_t seed);

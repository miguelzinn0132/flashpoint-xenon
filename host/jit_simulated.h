// Runs the code that jit_ppc.c makes for the console on the PC, an instruction at a time, to test it where a debugger is
// at hand: jit_check.c's programs, or a game with FPX_JIT set.
#pragma once
#include "jit.h"
void xsdk_jit_pool(void **base, size_t *bytes);
static inline void xsdk_code_flush(const void *start, size_t bytes) { (void)start, (void)bytes; }
// From `enter`, which is given these as a C function: the code, the cells, the module's memory, nothing, the counter.
uint64_t simulate(const uint32_t *enter, const uint32_t *code, uint32_t cells, uint32_t counter);
// Logs what comes out different from an entry of the code and jit.c, and leaves memory as it was.
void simulate_compared(const JitCode *code, uint32_t n, uint32_t entry, uint32_t locals, uint32_t top, uint32_t counter);
extern void (*jit_writes)(uint32_t at, uint32_t bytes); // jit.c's, before it does
void simulate_report(void); // to the log, for each picture shown since the last
extern uint8_t jit_op_of[]; // the op that each instruction is for, and 128 in ways out
// What it has taken: instructions, clocks that loads of what was stored just before wait, branches taken, and calls.
extern struct Simulated { uint64_t instructions, stalls, taken, runs; } simulated;

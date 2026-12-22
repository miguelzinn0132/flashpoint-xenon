// Rounding for the translated code, put before each of its files (-include). Newlib's routines take a float apart in
// integer registers, which this CPU can only reach by way of memory, at some 40 cycles a time; these stay in the
// floating-point ones. platform_xenon.c checks them against Newlib's when testing.
#pragma once
#include <math.h>

// From 2^52 on a double is whole already; NaNs fail the test too. Zero keeps its sign: x * 0 has x's.
#define ROUNDING(name, instruction, fix) \
	static inline __attribute__((always_inline)) double name(double x) { \
		if (!(__builtin_fabs(x) < 4503599627370496.0)) return x; \
		double r; \
		__asm__(instruction " %0,%1\n\tfcfid %0,%0" : "=d"(r) : "d"(x)); \
		fix; \
		return r == 0 ? x * 0.0 : r; \
	}
ROUNDING(fast_nearbyint, "fctid", (void)0)
ROUNDING(fast_trunc, "fctidz", (void)0)
ROUNDING(fast_floor, "fctidz", if (r > x) r -= 1)
ROUNDING(fast_ceil, "fctidz", if (r < x) r += 1)
#undef ROUNDING
#ifndef ROUNDING_TEST
#define nearbyint(x) fast_nearbyint(x)
#define nearbyintf(x) ((float)fast_nearbyint(x))
#define trunc(x) fast_trunc(x)
#define truncf(x) ((float)fast_trunc(x))
#define floor(x) fast_floor(x)
#define floorf(x) ((float)fast_floor(x))
#define ceil(x) fast_ceil(x)
#define ceilf(x) ((float)fast_ceil(x))
#endif

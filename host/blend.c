// Ruffle's blending of one picture over another, natively: the console's vectors take four pixels at once, and its
// caches are asked for what comes next, which the translated code can do neither of.
#include <pthread.h>

#include "host.h"

// Pixels are premultiplied bytes of R, G, B, A. out = over + below * (256 - over's alpha) / 256, each channel by itself.
static inline uint32_t blend(uint32_t below, uint32_t over, uint32_t forced) {
	const uint32_t pair = 0x00ff00ff, rest = 256 - (over >> 24);
	uint32_t low = ((below & pair) * rest >> 8) & pair, high = ((below >> 8 & pair) * rest >> 8) & pair;
	low = ((over & pair) + low) & pair;
	high = ((over >> 8 & pair) + high) & pair;
	return low | high << 8 | forced;
}
static void blend_some(uint8_t *to, const uint8_t *from, uint32_t n, uint32_t forced) {
	for (; n; n--, to += 4, from += 4) {
		uint32_t below, over;
		memcpy(&over, from, 4);
		if (!over && !forced) continue;
		memcpy(&below, to, 4);
		below = LE32(blend(LE32(below), LE32(over), forced));
		memcpy(to, &below, 4);
	}
}

#ifdef __ALTIVEC__
#include <altivec.h>
typedef __vector unsigned char Bytes;
typedef __vector unsigned short Halves;
typedef __vector unsigned int Words;
typedef __vector float Floats;
// By floats, which hold these products exactly: the console's CPU has no integer multiplication of vectors.
static inline Words scale(Halves channels, Floats by) {
	return vec_ctu(vec_madd(vec_ctf((Words)channels, 0), by, (Floats)vec_splat_u32(0)), 0);
}
enum { LINE = 128, AHEAD = 4 * LINE, ROWS_AHEAD = 4 };

// One block of four pixels: `over` on `below`. Right for every pixel: one that's clear leaves `below`, and a solid
// one takes `over`, as below * 1 / 256 rounds down to nothing.
static inline Bytes blend_quad(Bytes over, Bytes below, Bytes force) {
	const Bytes zero = vec_splat_u8(0);
	const Words alpha = {255, 255, 255, 255}, whole = {256, 256, 256, 256};
	const Words alphas = vec_and((Words)over, alpha);
	const Halves high = (Halves)vec_mergeh(zero, below), low = (Halves)vec_mergel(zero, below);
	// What's left of each pixel, over 256.
	const Floats rest = vec_ctf(vec_sub(whole, alphas), 8);
	const Words p0 = scale(vec_mergeh((Halves)zero, high), vec_splat(rest, 0));
	const Words p1 = scale(vec_mergel((Halves)zero, high), vec_splat(rest, 1));
	const Words p2 = scale(vec_mergeh((Halves)zero, low), vec_splat(rest, 2));
	const Words p3 = scale(vec_mergel((Halves)zero, low), vec_splat(rest, 3));
	return vec_or(vec_add(over, vec_pack(vec_pack(p0, p1), vec_pack(p2, p3))), force);
}

static void blend_row(uint8_t *to, const uint8_t *from, uint32_t n, uint32_t forced) {
	uint32_t before = (16 - ((uintptr_t)to & 15) & 15) / 4;
	if (before > n) before = n;
	blend_some(to, from, before, forced);
	to += 4 * before, from += 4 * before, n -= before;
	const Bytes zero = vec_splat_u8(0);
	const Words alpha = {255, 255, 255, 255};
	const Bytes force = (Bytes)(forced ? alpha : (Words)zero), shift = vec_lvsl(0, from);
	const uint32_t quads = n / 4 * 16;
	uint32_t at = 0;
	// Four blocks at a time, whose sums don't wait on each other: the console's CPU runs in order, and one block's
	// chain of conversions and products alone left it waiting most of the time.
	for (; at + 64 <= quads; at += 64) {
		if (at % LINE == 0 && at + AHEAD < quads) {
			__asm__ volatile("dcbt 0, %0" : : "r"(from + at + AHEAD));
			__asm__ volatile("dcbt 0, %0" : : "r"(to + at + AHEAD));
		}
		// The last load is of the last byte's block, so nothing past the row's own blocks is read.
		const Bytes b0 = vec_ld(at, from), b1 = vec_ld(at + 16, from), b2 = vec_ld(at + 32, from), b3 = vec_ld(at + 48, from);
		const Bytes b4 = vec_ld(at + 63, from);
		const Bytes o0 = vec_perm(b0, b1, shift), o1 = vec_perm(b1, b2, shift), o2 = vec_perm(b2, b3, shift), o3 = vec_perm(b3, b4, shift);
		if (!forced && vec_all_eq(vec_or(vec_or(o0, o1), vec_or(o2, o3)), zero)) continue;
		const Words a = vec_and(vec_and((Words)o0, (Words)o1), vec_and((Words)o2, (Words)o3));
		if (vec_all_eq(vec_and(a, alpha), alpha)) {
			vec_st(vec_or(o0, force), at, to), vec_st(vec_or(o1, force), at + 16, to);
			vec_st(vec_or(o2, force), at + 32, to), vec_st(vec_or(o3, force), at + 48, to);
			continue;
		}
		const Bytes d0 = vec_ld(at, to), d1 = vec_ld(at + 16, to), d2 = vec_ld(at + 32, to), d3 = vec_ld(at + 48, to);
		const Bytes r0 = blend_quad(o0, d0, force), r1 = blend_quad(o1, d1, force);
		const Bytes r2 = blend_quad(o2, d2, force), r3 = blend_quad(o3, d3, force);
		vec_st(r0, at, to), vec_st(r1, at + 16, to), vec_st(r2, at + 32, to), vec_st(r3, at + 48, to);
	}
	for (; at < quads; at += 16) {
		const Bytes over = vec_perm(vec_ld(at, from), vec_ld(at + 15, from), shift);
		if (vec_all_eq(over, zero) && !forced) continue;
		vec_st(blend_quad(over, vec_ld(at, to), force), at, to);
	}
	blend_some(to + quads, from + quads, n % 4, forced);
}
// Asks for a row's lines. Nothing fetches memory ahead by itself on the console, and a sprite's rows are far apart.
static inline void touch(const uint8_t *row, uint32_t bytes) {
	for (uintptr_t p = (uintptr_t)row & ~(uintptr_t)(LINE - 1); p < (uintptr_t)row + bytes; p += LINE)
		__asm__ volatile("dcbt 0, %0" : : "r"(p));
}
#else
enum { AHEAD = 0, ROWS_AHEAD = 0 };
static inline void touch(const uint8_t *row, uint32_t bytes) { (void)row, (void)bytes; }
static void blend_row(uint8_t *to, const uint8_t *from, uint32_t n, uint32_t forced) { blend_some(to, from, n, forced); }
#endif

void blend_rows(uint8_t *to, uint32_t to_pitch, const uint8_t *from, uint32_t from_pitch, uint32_t w, uint32_t h, bool opaque) {
	// Of a row longer than that, the rest is asked for along the way.
	const uint32_t start = w * 4 < AHEAD + 128 ? w * 4 : AHEAD + 128;
	for (uint32_t y = 0; y < ROWS_AHEAD && y < h; y++) touch(from + y * from_pitch, start), touch(to + y * to_pitch, start);
	for (; h; h--, to += to_pitch, from += from_pitch) {
		if (h > ROWS_AHEAD) touch(from + ROWS_AHEAD * from_pitch, start), touch(to + ROWS_AHEAD * to_pitch, start);
		blend_row(to, from, w, opaque ? 0xff000000u : 0);
	}
}
void import_blend_rows(wasmModuleInstance *i, U32 to, U32 to_pitch, U32 from, U32 from_pitch, U32 w, U32 h, U32 opaque) {
	(void)i;
	blend_rows(at(to), to_pitch, at(from), from_pitch, w, h, opaque);
}

unsigned check_blend(void) {
	enum { N = 67 };
	static uint32_t a[N + 8], b[N + 8], c[N + 8];
	unsigned wrong = 0;
	uint32_t seed = 0x9e3779b9;
#define NEXT (seed ^= seed << 13, seed ^= seed >> 17, seed ^= seed << 5)
	for (unsigned round = 0; round < 20000; round++) {
		unsigned x = NEXT % 4, y = NEXT % 4, n = NEXT % N, kind = NEXT % 4;
		for (unsigned k = 0; k < N + 8; k++) {
			a[k] = NEXT;
			uint32_t p = LE32(NEXT);
			b[k] = kind == 0 ? 0 : LE32(kind == 1 ? p | 0xff000000u : kind == 2 && NEXT % 3 ? 0 : p);
		}
		memcpy(c, a, sizeof c);
		uint32_t forced = round & 1 ? 0xff000000u : 0;
		blend_row((uint8_t *)(a + x), (const uint8_t *)(b + y), n, forced);
		for (unsigned k = 0; k < n; k++) c[x + k] = LE32(blend(LE32(c[x + k]), LE32(b[y + k]), forced));
		wrong += memcmp(a, c, sizeof a) != 0;
	}
	return wrong;
}

// A video's frame of planar YUV 4:2:0, its colour planes half as wide and high, rounded up, into RGBA: as h263-rs-yuv's
// yuv420_to_rgba does it, each colour sample for the four pixels it covers, in 16.16, its sums looked up rather than
// multiplied and its ends looked up rather than tested. Only reads and writes what it's given, so any thread may.
static int32_t from_y[256], red_from_v[256], green_from_v[256], green_from_u[256], blue_from_u[256];
static uint8_t ends[1024];
enum { BELOW = 384 };
static void make_tables(void) {
	for (int n = 0; n < 256; n++) {
		from_y[n] = (n - 16) * 76309 + 32768, red_from_v[n] = (n - 128) * 104597;
		green_from_v[n] = (n - 128) * -53279, green_from_u[n] = (n - 128) * -25675, blue_from_u[n] = (n - 128) * 132201;
	}
	for (int n = 0; n < 1024; n++) ends[n] = n < BELOW ? 0 : n - BELOW > 255 ? 255 : n - BELOW;
}
static inline uint32_t colour(int32_t gray, int32_t red, int32_t green, int32_t blue) {
	const uint32_t r = ends[((gray + red) >> 16) + BELOW], g = ends[((gray + green) >> 16) + BELOW], b = ends[((gray + blue) >> 16) + BELOW];
#if __BYTE_ORDER__ == __ORDER_BIG_ENDIAN__
	return r << 24 | g << 16 | b << 8 | 255;
#else
	return r | g << 8 | b << 16 | 255u << 24;
#endif
}
void import_yuv_to_rgba(wasmModuleInstance *i, U32 y_at, U32 u_at, U32 v_at, U32 w, U32 h, U32 to) {
	(void)i;
	static pthread_once_t once = PTHREAD_ONCE_INIT;
	pthread_once(&once, make_tables);
	const uint8_t *ys = at(y_at), *us = at(u_at), *vs = at(v_at);
	const uint32_t half = (w + 1) / 2;
	for (uint32_t r = 0; r < h; r++) {
		const uint8_t *yr = ys + r * w, *ur = us + r / 2 * half, *vr = vs + r / 2 * half;
		uint8_t *out = (uint8_t *)at(to) + r * w * 4;
		for (uint32_t c = 0; c < w; c += 2) {
			const int32_t red = red_from_v[vr[c / 2]], green = green_from_v[vr[c / 2]] + green_from_u[ur[c / 2]], blue = blue_from_u[ur[c / 2]];
			const uint32_t left = colour(from_y[yr[c]], red, green, blue);
			memcpy(out + c * 4, &left, 4);
			if (c + 1 < w) {
				const uint32_t right = colour(from_y[yr[c + 1]], red, green, blue);
				memcpy(out + c * 4 + 4, &right, 4);
			}
		}
	}
}

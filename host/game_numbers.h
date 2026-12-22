
// Added to the translated code's header by tools/build.sh gen. Numbers that the game keeps in the byte order of the CPU
// (third_party/ruffle/core/src/host_f64.rs): these take the place of its calls, so that a number is loaded and stored
// with one instruction. The host's own files have no GAME_BASE and don't call them.
#ifdef GAME_BASE
#define GAME_AT(type, at) (*(type *)(GAME_BASE + (U32)(at)))
static inline U64 game_number_bits(F64 number) {
	union { F64 number; U64 bits; } u = {number};
#if WASM_ENDIAN == WASM_BIG_ENDIAN
	return __builtin_bswap64(u.bits);
#else
	return u.bits;
#endif
}
#define m4_gameImport2_fx11_numberX5Fbits(i, number) game_number_bits(number)
#define m4_gameImport2_fx11_numberX5Fload(i, at) GAME_AT(F64, at)
#define m4_gameImport2_fx12_numberX5Fstore(i, at, number) ((void)(GAME_AT(F64, at) = (number)))
#endif

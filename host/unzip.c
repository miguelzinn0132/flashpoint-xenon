// Unpacks one file of a game's zip (player/src/library.rs reads its directory): in the game's code, recompiled, it was
// the slow part of putting a game on the console. miniz (host/miniz, MIT) inflates it here, at the CPU's own speed.
#include <stdio.h>
#include <stdlib.h>

#include "host.h"

#define MINIZ_NO_STDIO
#define MINIZ_NO_TIME
#define MINIZ_NO_ARCHIVE_APIS
#define MINIZ_NO_DEFLATE_APIS
#define MINIZ_NO_ZLIB_COMPATIBLE_NAMES
#pragma GCC diagnostic push
#pragma GCC diagnostic ignored "-Wall"
#pragma GCC diagnostic ignored "-Wextra"
#include "miniz/miniz.c"
#pragma GCC diagnostic pop

enum { IN_BYTES = 256 << 10, OUT_BYTES = 1 << 20 };
enum { UNZIPPED = 0, NOT_READ = 1, NOT_WRITTEN = 2, BROKEN = 3 };

static uint16_t u16_at(const uint8_t *b) { return (uint16_t)(b[0] | b[1] << 8); }

// The file whose local header is at `start` in the zip, `packed` bytes stored (0) or deflated (8), to `out`.
static int unzip(FILE *zip, uint32_t start, uint32_t packed, uint32_t method, FILE *out, uint8_t *in, uint8_t *put) {
	uint8_t header[30];
	if (fseek(zip, start, SEEK_SET) || fread(header, 1, 30, zip) != 30) return NOT_READ;
	if (header[0] != 'P' || header[1] != 'K' || header[2] != 3 || header[3] != 4) return BROKEN;
	if (fseek(zip, u16_at(header + 26) + u16_at(header + 28), SEEK_CUR)) return NOT_READ;
	uint32_t left = packed;
	if (method == 0) {
		while (left) {
			size_t n = fread(in, 1, left < IN_BYTES ? left : IN_BYTES, zip);
			if (!n) return NOT_READ;
			if (fwrite(in, 1, n, out) != n) return NOT_WRITTEN;
			left -= (uint32_t)n;
		}
		return UNZIPPED;
	}
	if (method != 8) return BROKEN;
	tinfl_decompressor d;
	tinfl_init(&d);
	size_t have = 0, from = 0, at = 0;
	for (;;) {
		if (!have && left) {
			have = fread(in, 1, left < IN_BYTES ? left : IN_BYTES, zip);
			if (!have) return NOT_READ;
			left -= (uint32_t)have, from = 0;
		}
		size_t taken = have, made = OUT_BYTES - at;
		// The output wraps around a buffer of a power of two, which keeps the last 32 KB that matches go back to.
		tinfl_status status = tinfl_decompress(&d, in + from, &taken, put, put + at, &made, left ? TINFL_FLAG_HAS_MORE_INPUT : 0);
		from += taken, have -= taken;
		if (made && fwrite(put + at, 1, made, out) != made) return NOT_WRITTEN;
		at = (at + made) & (OUT_BYTES - 1);
		if (status == TINFL_STATUS_DONE) return UNZIPPED;
		if (status < 0 || (status == TINFL_STATUS_NEEDS_MORE_INPUT && !have && !left)) return BROKEN;
	}
}

U32 import_unzip_file(wasmModuleInstance *i, U32 zip_path, U32 zip_len, U32 start, U32 packed, U32 method, U32 out_path, U32 out_len) {
	(void)i;
	char zip_full[512], out_full[512];
	if (!wasi_host_path(zip_path, zip_len, zip_full, sizeof zip_full) || !wasi_host_path(out_path, out_len, out_full, sizeof out_full)) return NOT_READ;
	FILE *zip = fopen(zip_full, "rb");
	if (!zip) return NOT_READ;
	FILE *out = fopen(out_full, "wb");
	uint8_t *in = malloc(IN_BYTES), *put = malloc(OUT_BYTES);
	int result = !out ? NOT_WRITTEN : !in || !put ? NOT_READ : UNZIPPED;
	if (result == UNZIPPED) {
		// Its own buffers are as large as each read and write already.
		setvbuf(zip, NULL, _IONBF, 0);
		setvbuf(out, NULL, _IONBF, 0);
		result = unzip(zip, start, packed, method, out, in, put);
	}
	if (out && fclose(out) && result == UNZIPPED) result = NOT_WRITTEN;
	fclose(zip);
	free(in), free(put);
	return (U32)result;
}

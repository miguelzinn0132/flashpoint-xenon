// The C host under the translated game: its memory, threads, WASI, renderer, and what each platform gives.
#pragma once
#include <stdbool.h>
#include <stdint.h>
#include <string.h>

// The memory's start, which the translated code is told is constant (game_base.h).
extern unsigned char *game_base;
#define GAME_BASE game_base
#include "game_names.h"

extern wasmMemory game_memory;

// The module's memory is little-endian on both platforms.
#if __BYTE_ORDER__ == __ORDER_BIG_ENDIAN__
#define LE16(x) __builtin_bswap16(x)
#define LE32(x) __builtin_bswap32(x)
#define LE64(x) __builtin_bswap64(x)
#else
#define LE16(x) (x)
#define LE32(x) (x)
#define LE64(x) (x)
#endif
static inline void *at(uint32_t p) { return game_memory.data + p; }
static inline uint32_t rd32(uint32_t p) { uint32_t v; memcpy(&v, at(p), 4); return LE32(v); }
static inline uint64_t rd64(uint32_t p) { return rd32(p) | (uint64_t)rd32(p + 4) << 32; }
static inline void wr16(uint32_t p, uint16_t v) { v = LE16(v); memcpy(at(p), &v, 2); }
static inline void wr32(uint32_t p, uint32_t v) { v = LE32(v); memcpy(at(p), &v, 4); }
static inline void wr64(uint32_t p, uint64_t v) { wr32(p, (uint32_t)v); wr32(p + 4, (uint32_t)(v >> 32)); }
// A value's number, which the game keeps as the CPU has it (Ruffle's host_f64.rs, host/game_numbers.h).
static inline double rd_number(uint32_t p) { double d; memcpy(&d, at(p), 8); return d; }
static inline void wr_number(uint32_t p, double d) { memcpy(at(p), &d, 8); }

void host_log(const char *format, ...) __attribute__((format(printf, 1, 2)));
// Text for the log that may stop within a line, as the game writes to its stderr.
void host_log_text(const char *text, size_t bytes);
_Noreturn void host_fail(const char *format, ...) __attribute__((format(printf, 1, 2)));
// The log's last lines, kept for crash.txt (host/crash.c): each line logged, and the file written as the program fails.
void crash_note(const char *line);
void crash_write(const char *reason);
// One of the swap's lines, for the report; safe from a fault handler.
void crash_swap_line(const char *line);
// Whether this is the program's first failure, for host_fail; other threads failing after it never come back.
bool crash_first(void);
// Whether this is the first failure, without waiting: for a fault handler, which mustn't stop.
bool crash_claim(void);

// wasm.c: runs the game to its end.
void wasm_run(uint32_t memory_mb);
// While held, the game's memory doesn't grow (player/src/alloc.rs, parking).
void game_memory_hold(bool held);
// wasi.c: `root` is the folder the game sees as /.
void wasi_init(const char *root, const char *const *args, const char *const *env);
// The folder the game's "/" is, or "." before wasi_init.
const char *wasi_root(void);
// gpu.c
bool gpu_init(void);
void gpu_finish(void);
// Pictures shown so far.
uint32_t gpu_frames(void);
#ifdef PROFILE
// profile.c: logs where the game's main thread spends its time.
void profile_start(const wasmModuleInstance *game);
#endif
void write_ppm(const char *path, const uint8_t *bgra, uint32_t width, uint32_t height);

// blend.c: how many of its trials differ from doing a pixel at a time.
unsigned check_blend(void);

// The platform's.
bool platform_running(void);
// Sticks, triggers and buttons as player/src/host.rs has them.
bool platform_pad(unsigned index, int32_t state[7]);
void platform_audio(const float *stereo, uint32_t frames);
// Zeroed memory for the whole of the game, kept to the end.
// The game's memory: room for `mb` MB, of which so many bytes to start with. It grows into the rest as the game asks for
// it: false if there isn't that much free.
void *platform_memory(uint32_t mb, uint64_t bytes);
bool platform_memory_grow(uint64_t bytes);
// Frees at least so many bytes by sending some of the game's memory to the swap file, where there is one.
bool platform_make_room(uint32_t bytes);
// The kernel's about to read or write the game's memory there: on the console it's brought back from the swap first.
void platform_kernel_uses(const void *at, uint32_t bytes);
// After platform_kernel_uses, once the kernel is done with them: the pages may go to the swap again.
void platform_kernel_done(const void *at, uint32_t bytes);
// How many MB of the game's memory are in the swap file now.
uint32_t platform_swapped_mb(void);
// Whether there's a swap file for the game's memory.
bool platform_swap_ready(void);
// Turns the swap on or off (the graphics options); whether there's one to turn.
bool platform_swap_set(bool on);
// Brings up to so many MB back from the swap file where there's room for them; the MB still in it.
uint32_t platform_swap_bring_back(uint32_t mb);
// The swap warning, premultiplied RGBA, w by h, for the screen at x, y: drawn over the frame shown as pages go out.
void platform_swap_banner(const uint8_t *rgba, uint32_t w, uint32_t h, uint32_t x, uint32_t y);
// The player's swap warning: 1 it shows it, 2 it was closed, 0 neither; whether the picture to draw changed, and then
// it's in `to` (platform_xenon.c's BAR_W by BAR_H, premultiplied RGBA).
bool platform_swap_overlay(uint32_t state, uint8_t *to);
// The keyboard's next key, if one came: its Windows virtual key, the character it types (0 for none), and flags 1 for
// down, 2 for up, 4 for a repeat.
bool platform_key(uint32_t key[3]);
// A USB mouse: hooks in, whether it can be had at all; then movement since the last call in the mouse's counts (right
// and down positive), wheel notches (away positive), buttons (1 left, 2 right, 4 middle) and mice plugged in.
bool platform_mouse_open(void);
bool platform_mouse(int32_t state[5]);
// How many MB there are for more textures, those there are taking `textures`.
uint32_t platform_free_mb(uint32_t textures);
// What the textures take now, in MB.
uint32_t gpu_texture_mb(void);
// Called on a new thread, the nth from 1.
void platform_thread_started(unsigned n);
// A frame was submitted. Pixels of B, G, R, A, if platform_wants_frame said so.
bool platform_wants_frame(unsigned frame);
void platform_frame(unsigned frame, const uint8_t *bgra, uint32_t width, uint32_t height);
_Noreturn void platform_exit(int code);
// The pages from `at` to `end`, whole 64 KB ones in the game's memory: given back to the console, unread till they're
// taken again (with zeros), which can fail for want of room.
void platform_release(uint8_t *at, uint8_t *end);
bool platform_retake(uint8_t *at, uint8_t *end);
// net.c: the certificates' file, on the host's side.
void net_init(const char *certificates);
// A path the game gives, below the root.
bool wasi_host_path(uint32_t p, uint32_t bytes, char *out, size_t room);
// Sets what time() gives from now on.
void platform_set_time(int64_t seconds);

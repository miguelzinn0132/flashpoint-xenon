# Roadmap

Where flashpoint-xenon stands at 0.4.1 (2026-12-29), what holds games back, and what to work on, in order. The items
were measured on the console and the PC on 2026-12-29 before being kept; what the measurements showed is under each one.
Gains marked "guess" haven't been measured.

## What was measured

| Question | How | Result | Verdict |
|---|---|---|---|
| Would Ruffle built straight for the console's CPU be much faster? | The same Rust (an interpreter, a hash table with string keys, a tree of objects with virtual calls, memory churn) built natively and through wasm and w2c2, on the console | Native is 1.1 times as fast overall: 1.27 (interpreter), 1.0 (hash table), 1.5 (tree), 0.85 (memory) | Not worth months of work |
| What fills Bloons TD 5's memory? | Allocation counters by size, then a debugger on the most common size | 48 MB in 3,956 blocks of 12,552 bytes: the property tables of ActionScript classes, each a full copy of its superclass's | Worth fixing (item 1) |
| How much of those tables could be shared? | Each class's table compared with its superclass's | Bloons: 54 MB of tables, 40 MB of them identical to the superclass's; another AS3 game 15 of 31 MB; Superfighters 2 of 6 MB | Worth fixing (item 1) |
| What allocates during a Superfighters match? | 618 allocation stacks sampled on the PC | Game objects made by compiled code ~30%, arrays ~14%, `added`/`removed` events ~10%, display objects and shapes ~20%, MP3 decoding ~6% | Item 2 |
| How much does allocating cost there? | Console counters | 500k–630k allocations and 120–175 MB every 10 s; with freeing, about 40% of script time in the console profile | Item 2 |
| Does the collector stop the game? | Console timing in a 7-bot match | 0.1–0.5 s every 10 s (1–5%) while memory isn't short | Low priority (item 6) |
| Does compiling stall the game? | The recompiler's log line on the console | 6–200 ms every 10 s in a match (under 2%); 712 ms in the 10 s when a match starts. Crush the Castle: 41 ms while its level runs at 5–7 fps | No: compiling on another thread dropped |
| Why does Crush the Castle start a level at 5–7 fps? | Console, normal and profile builds | Its physics engine (Glaze) works on every body until the castle settles, about 60 s, then the game runs at 60 fps. Compiled code 53%, making arrays 14% | Items 2 and 3 |
| Where does an AS2 game's time go? | Super Mario 63 on the console, profile build: a heavy scene at 21–23 fps of 32, 83% scripts | AVM1 interpreter and property lookups ~29%; hit-test matrices and bounds ~13%; strings made from UTF-8 every frame ~7.5%; memory ~6.5%; collector ~4% | Item 7.3 |
| Why is Super House of Dead Ninjas slow? | Console profile build, its first level at 18.5 fps of 60, 96% scripts | Picture work ~65%: drawing into a BitmapData 30%, copyPixels blended on the CPU 18% (9.4 ms a frame), writing pictures to the GPU 15.5%, fillRect 4%; the game's own scripts ~10%. 239 MB of memory, so the swap warning shows | Item 7.2 |
| Can swap reads go on while it writes, with a second file handle? | `probe_swap_overlap` on USB and HDD | No. USB: reads take 8.7 ms alone, 18.4–20 ms during writes, second handle or not. HDD: 14–16 ms alone, 28 ms during writes | Dropped |
| How common are filters and blend modes? | SWF scan of the 14 local test games | Filters in 12 of 14 (one game places 1,076 filtered objects); the missing blend modes in 1 | Filters yes, blend modes later |
| How big are the games' files in memory? | SWF sizes | Ruffle keeps each SWF decompressed in one block: 23 MB (Bloons) to 40 MB, up to 168 MB over 80 files (Super Smash Flash 2) | Mostly cold, so the swap's job |

## Where the time and memory go today

- **Scripts, not drawing.** In the slow games, scripts take 85–95% of the time and drawing 1–9% (Superfighters, Earn
  to Die, Super Smash Flash, Super House of Dead Ninjas). The GPU is not the bottleneck; the one CPU thread that runs
  the game is.
- **Inside the scripts** (Superfighters' match, console profile after the hit-test fix of 2026-12-29): allocating and
  freeing memory about 40%, the ActionScript interpreter about 36%, hit tests about 19%, compiling about 3%.
- **Not the language.** The WebAssembly → C path costs about 10–30% against native code on the console (first row
  above). The work itself is the cost: interpreting, allocating, and Ruffle's copies.
- **Memory.** The console has 512 MB and a game starts with about 437 MB free. Bloons TD 5 reaches about 265 MB of game
  memory plus about 50 MB of pictures in a map and needs the swap; Super Mario Bros. Crossover needs more than the
  console has.
- **Missing features** that games notice: filters (glow, blur, drop shadow) above all.

## 1. Share the classes' property tables

**Measured.** Each ActionScript class keeps a table of all its properties, its superclass's included, copied in full
when the class is made (`VTable::init_vtable` in Ruffle's `avm2/vtable.rs`). A class extending `MovieClip` copies some
400 entries, 12.5 KB, even if it adds nothing. Bloons TD 5 makes 17,500 of these tables; at its menu they hold 54 MB,
and 40 MB of those are identical to their superclass's table.

**Do.** Keep the table behind a shared pointer and give a class its superclass's table when it adds no names,
copying only when it does (copy on write). A further step keeps only a class's own names and looks in the superclass
after them, which would save the 52 MB inherited in Bloons, but makes every lookup longer.

**Gain.** About 40 MB in Bloons TD 5 (15% of its memory), 15 MB in another large AS3 game, 2 MB in Superfighters.
Fewer copies also make loading a little faster. **Check** with the memory line and the swap's warning in Bloons.
**Effort:** small, in `patches/ruffle.patch`; Ruffle's vtable tests show if lookups changed.

## 2. Fewer allocations during play

**Superfighters on the console, 2026-12-30:** a match of four bots runs at 17 fps of 24 as it starts (normal build;
10 fps in the profile build), 22–24 once fewer are left. Profile: hit tests about 30% (`MovieClip::hit_test_shape`
13.6%, places 10%, `hitTestPoint` 5.4%): the game asks `hitTestPoint` of its level, whose hundreds of children are
each tested in turn. A rough grid of the children's bounds, kept until one moves, would test only those near the
point. Scripts themselves about 25%.

**Measured.** In a Superfighters match, the allocations come from:
- **game objects made by compiled code**, about 30% (`jit::new`, small objects of 2 to 5 slots);
- **arrays**, about 14% (`jit::aid`, `ArrayObject::of_class`);
- **`added` and `removed` events**, about 10%. Ruffle makes the Event object each time a child is added or removed,
  even when nothing listens (`display_object/container.rs`);
- **display objects and shapes** made as the game places them, about 20%;
- **MP3 decoding**, about 6% (a buffer per frame in symphonia's demuxer).

**Do, in this order:**
1. Make the `added`, `removed`, `addedToStage` and `removedFromStage` events only when the object or one of its
   parents has a listener for them. Small, and safe if the check covers capture and bubbling.
2. Reuse the MP3 decoder's frame buffer instead of a new one per frame.
3. Let the recompiler keep an object on the stack, or reuse it, when it provably never leaves its method. From the
   Happy Wheels study of 2026-12-21: 28% of `new` objects qualify, about 75% if calls are looked through.

**Gain** (guess): items 1 and 2 remove about 15% of the allocations; item 3 up to a quarter more. **Check** with the
allocation count per 10 s and the profile's memory share.

## 3. Where compiled code falls back to the interpreter

The interpreter is a third of script time. The profile's `LEFT` lines list where compiled code hands over to it. For
Superfighters: property reads with several namespaces (`GetPropertyStatic` with `Multiple`) and method calls in
`Player/CollisionSide`, `GetDynamicBodyAt`, `UpdateObjectImpacts`. Cover the most common cases, game by game, starting
with the games marked 🟠 Issues. **Check** with the profile's interpreter share.

## 4. Crush the Castle's first minute

**Measured.** Not compiling: the recompiler took 41 ms while the level ran at 5–7 fps. The game asks for 120 frames a
second, and its physics engine (`org.rje.glaze`) works on every body of the castle until they settle; about 60 s in,
the game jumps to 60 fps and scripts fall from 95% to 38%. In the slow minute: compiled code 53%, `jit::aid` (making
arrays) 14%, allocating and freeing ~6%. The most frequent fallbacks to the interpreter: `PinJoint/PreStep`'s divide
(50 a frame), two calls in `Castle/updateBody` (17 each), a branch in `Arbiter/ApplyImpuse` (12.6).

**Do:** the array work of item 2, the fallbacks above under item 3, and look at the code the recompiler makes for
Glaze's vector maths. Compiling on another thread and keeping compiled code between runs are dropped: compiling is
under 2% everywhere measured.

## 5. Memory, after item 1

### 5.1 Compressed pictures on the GPU
Bloons TD 5 has about 50 MB of pictures in a map (10 MB at its menu), Superfighters 14 MB. DXT1/DXT5 textures take a
quarter to an eighth of RGBA's memory, and the Xenos GPU draws them directly. Pictures the game only draws, never draws
into, could be compressed when loaded. Gain (guess): 30–40 MB in Bloons. Cost: CPU time at load, a little quality.

### 5.2 A memory report in the log
The counters used for these measurements (live memory by block size, the largest blocks, allocations per 10 s,
textures, collector time) can stay as a log line every 10 s, at almost no cost. Each memory item then shows its gain
in the log.

### 5.3 The swap's choice of pages
The swap compresses pages and writes them in groups. What it pages out could favour the cold blocks: the decompressed
SWF files (23–40 MB in one block per game) are read only when a part of the game is first shown.

### 5.4 Super Mario Bros. Crossover
It decrypts its file for minutes, then needs more memory than the console has. Measure its memory with the report of
5.2 before deciding whether it can fit.

## 6. The collector

**Measured.** 0.1–0.5 s every 10 s in a Superfighters match (1–5%). It becomes a problem only when memory is short
(Super Smash Flash 2: whole collections of about 300 ms). Tuning Ruffle's collector to work in small steps when memory
is short is worth doing only for those games, after items 1 and 2 have cut the allocations.

## 7. What games show

### 7.1 Filters on the GPU
12 of the 14 test games use filters, which are skipped today. Glow, blur and drop shadow can be drawn on the GPU: a
blur in two passes, glow and drop shadow from the blurred alpha. Ruffle already works out the filters' areas. Effort:
large, but the most visible improvement left.

### 7.2 Pictures drawn on the CPU
Games that compose their screen in a BitmapData copy large areas every frame. Super House of Dead Ninjas builds its
760x600 screen on the CPU each frame: a fillRect, 186 copyPixels (730,000 pixels blended), 77 draws (a screen-sized
scanline picture over all of it, strips of its background tinted), then one upload. Nothing is read back.

Done 2026-12-30, its first level on the console from 18.5 to 27.5 fps of 60:
- a picture that keeps its pixels isn't sent on after each copyPixels (1.95 million pixels a frame to 456,000);
- draws one to one, tinted or not, blend with the host's VMX code; tinted colours are kept, not divided again;
- the VMX blend works four blocks at a time, which the in-order CPU overlaps: 7.3 to 4.4 ms a screen, the same bytes.

Left: about half the frame is still moving pixels (copyPixels 14%, draws 23%, fillRect 6%), memory more than sums.
The way past it is drawing the whole frame on the GPU: the copies and draws of a frame gathered into one pass, as each
pass costs a resolve of the screen out of EDRAM. Large: Ruffle's copyPixels and fillRect go to the CPU by design. The
game also reaches 240 MB, enough for the swap's warning; what holds that memory is still to see.

### 7.3 ActionScript 2 games
The AS2 games on the compatibility list are mostly 🟡 Playable (Super Mario 63, The Fancy Pants Adventures, Super Smash
Flash). Super Mario 63 on the console (profile build): full speed in the first level, 21–23 fps of 32 in a heavy scene,
with 78–83% of the time in scripts. In the heavy scene:
- the AVM1 interpreter and its property lookups, about 29% (`has_property`, `find_with`, `own`, `run_code`);
- matrices and bounds for hit tests, about 13% (`local_to_global_matrix` 4.8%, `world_bounds` 4%). The cache of
  2026-12-29 is cleared whenever any object moves anywhere, and AS2 scripts move objects between their hit tests, so it
  rarely holds here. Clearing only the moved object's branch would keep it;
- strings made from UTF-8 every frame, about 7.5% (`AvmString::new_utf8`, `WString::from_utf8_inner`, `name_info`):
  names that could be made once;
- allocating and freeing ~6.5%, the collector ~4%, finding children by name ~2.3%, mouse picking ~3.4%.

In the first level, reading SWF shape definitions again each frame (~7%) and a TrueType font parsed again (~1%) also
showed.

Done 2026-12-30: the strings were the seven button handler names, made again for every clip at each
mouse pick, now interned; a large shape read for a hit test is kept; kept places hold until the object or one of its
parents changes. In the first level, the shape reading, the strings and `world_bounds` left the profile. The heavy
scene went from 21–23 to 26–30 fps (profile build), with the places now 10% of its time: the mouse pick worked out
every clip's way back from the stage, and the camera moving the level's clip made hundreds of children walk up again.
Then: the pick checks only each clip's own matrix, and under parents that only move, a place is one step from the
parent's (the same twips: 0 differences in 118 million places compared on the PC). The font is still to do.

### 7.4 The missing blend modes
Overlay, Hard Light and Difference need a copy of what's under the object and a shader. Only 1 of the 14 test games uses
them, so they wait.

## 8. Stability

- **A watchdog for the game's thread.** When it stops for more than a few seconds (not in the swap), write a report with
  every thread's stack to the crash report, as a debugger does over XBDM. The Super Smash Flash 2 freeze
  (main thread waiting on the sound mixer's mutex) is the case to catch.
- **A stack overflow hangs the console** (xsdk-edge TODO.md): the kernel has nowhere to put the fault record. Room kept
  at each stack's end, or a check in the game's deepest recursions, could turn it into a crash report.
- **Crash reports** reach Discord through the Cloudflare Worker. Group them by game and by where they crashed.

## 9. The launcher and network

- The game list depends on three servers (Flashpoint's search, `ooooooooo.ooo`, `infinity.unstable.life`). On
  2026-12-29 the search answered 521 and 522 and only the Installed filter worked. Keep the last search results and each
  game's details on the drive, and show those when a server is down.
- Retry with a pause after a 5xx answer, instead of waiting for A.
- 720p on interlaced outputs (1080i, 480i) isn't done; those consoles get 640x480 (xsdk-edge TODO.md).

## 10. Testing and releases

- **A benchmark per game.** For each game in COMPATIBILITY.md, a script that reaches its heavy part, run on the PC and
  the console, logging fps, script time, allocations and memory. Run it before each release.
- **Ruffle's own tests** pass for hit tests, bounds, masks and scroll rects. Add them to a check script, with the vtable
  tests once item 1 is in, so changes in `patches/ruffle.patch` are tested every time.
- **The compatibility list** has 32 games. More of Flashpoint's most played games would show which problems are
  common.

## Not doing

- **Compiling Ruffle straight to PowerPC.** Measured at 1.1 times the speed overall, at the cost of a custom Rust
  target and a port of Rust's standard library.
- **Rewriting Ruffle in C or C++.** The slow parts come from the work done, not the language (see the row above), and a
  rewrite would lose Ruffle's compatibility and updates for years.
- **Swap reads during writes.** The drives do one thing at a time (`probe_swap_overlap`, USB and HDD).
- **Drawing on another thread.** Drawing is 1–9% of the time, so the most it could gain is that.

## Done recently

- 2026-12-30: Super Mario 63's heavy scene 21–23 to 29–32 fps (mouse pick, places from the parent,
  button names, shapes kept for hit tests); Super House of Dead Ninjas 18.5 to 27.5 fps (above, 7.2); the profile
  build names what it counts once per report (Superfighters ran at 3 fps in it).

- 2026-12-29: hit tests keep each object's place on the stage (Superfighters: 33% of its time to under 1%); mouse
  settings per game; crashes with the mouse hooks in reach the dashboard.
- 0.4.1: USB keyboard and mouse; the swap on by default.
- 0.4.0: a faster swap (LZ4, grouped writes) with a live warning.

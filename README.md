# flashpoint-xenon

Play [Flashpoint Archive](https://flashpointarchive.org)'s Flash games on the Xbox 360.

The launcher browses Flashpoint's catalogue of Flash games, downloads the one you pick, and plays it with
[Ruffle](https://github.com/ruffle-rs/ruffle), the open-source Flash Player emulator, running natively on the console.

> **Early beta.** flashpoint-xenon is still in an early stage. Some games may crash, run slowly, or not work at all, and
> the launcher may have bugs. Reports are welcome in the [issues](../../issues).

See [COMPATIBILITY.md](COMPATIBILITY.md) for how well the games tested so far run on a real console.

This project isn't affiliated with Flashpoint Archive, Ruffle or Microsoft.

## What you need

- An Xbox 360 that runs unsigned code (RGH or JTAG) and a way to launch `.xex` files, such as Aurora or a dashboard like
  it.
- A network connection on the console for the catalogue and for downloading games. Installed games play offline, except
  for any file a game's download lacks; those are fetched once and kept.
- A USB drive or the hard disk, with some space for the games you install.

## Installing

1. Download `flashpoint-xenon.zip` from the [releases](../../releases) page.
2. Unzip it and copy the `flashpoint-xenon` folder to the console.
3. Launch `default.xex` from your dashboard.

### Updating

flashpoint-xenon looks for a new release each time it starts, and offers to install it. The download button at the top
of the launcher, left of Options, checks again: it says whether you have the latest version, and if not, it downloads the
new release's `flashpoint-xenon.zip` and unpacks the program's files over yours (`default.xex`, `cacert.pem`, `fonts/`
and `licenses/`). Your old `default.xex` is kept as `default.xex.old`. The new version runs from the next start.

You can also update by hand: copy the new release's `flashpoint-xenon` folder over yours. Everything else in the folder
is yours and is kept:

| | |
|---|---|
| `games/` | Installed games |
| `saves/` | The games' saved data |
| `settings.txt` | Your options, controls, favorites, and when and for how long you played each game |
| `cache/` | Cover pictures and screenshots; safe to delete |

### Crash reports

If flashpoint-xenon closes because of an error, it saves the end of its log as `crash.txt`, and at the next start it
asks whether to send it. Nothing is sent unless you press A. The report holds the version, the game you were playing,
the error, and the last 64 KB of the log: what the program was doing, such as which files it loaded and how much memory
it used. It holds nothing about you. B deletes the file without sending it. A console that freezes
leaves no report.

## Using it

### The launcher

| Button | Does |
|---|---|
| A | Play the chosen game, downloading it first if needed |
| X | The chosen game's menu |
| Y | Search; in the on-screen keyboard, LB and RB move the cursor. Y on the search bar clears the search |
| LB, RB | A page up or down |
| Right stick | Scroll the game's details |
| Right stick press, or Right from the last column | Choose a tag, series, publisher, play mode or language in the details; A lists the games with it, B goes back |
| Up, from the first row | Sorting, the list's filter (all games, installed, favorites, or one of Flashpoint's collections), updates, and Options |
| Select or Start | Options for every game |

A game's details show its information from Flashpoint, its size, and when you last played it and for how long.

A game's menu (X) has: Play, Add to favorites, Controls, Graphics, Mouse settings, Delete save, Remove from the console.

Games marked as not safe for work stay hidden until "Show NSFW games" is turned on in Options, and then have an 18
badge on their picture.

### In a game

Select opens the game's menu: Resume, Controls, Graphics, Mouse settings, Type with a keyboard, Restart game, Exit game. LB and RB pressed
together open the keyboard straight away; the game gets the text when you choose Done, and B goes back to the game.

**Graphics** has the Flash Player quality (Low has no anti-aliasing, Medium 2x, High 4x), an FPS counter (for every game),
and the ActionScript 3 engine: the recompiler (the default, and faster) or the interpreter. Changing the engine while a
game is running applies the next time it starts.

### Controls

Each controller button sends a key or a mouse click to the game. The defaults:

| Controller | Game | Controller | Game |
|---|---|---|---|
| Left stick | W A S D | Right stick | Mouse pointer |
| D-pad | Arrow keys | Start | Enter |
| RT, right stick press | Left click | A | Space |
| B | Ctrl | X | Z |
| Y | X | LB | Shift |
| RB | C | LT | Esc |
| Left stick press | P | | |

Any button can be changed to any key, a click, or nothing, and the left stick to the arrow keys or the mouse. Each player
also has a cursor speed. Changes made from a game's menu apply to that game only; changes from the launcher's Options apply
to every game, except for buttons a game has changed itself.

Up to four controllers can play at once, each with its own player's controls; LB and RB switch between Players 1 to 4 on
the Controls page. For two players on one keyboard, as in Fireboy and Watergirl, set Player 2's left stick to the arrow
keys. Any controller can use the launcher and the menus.

### Keyboard and mouse

A USB keyboard types into games as it is, and works the launcher and the menus: the arrows move, Enter chooses, Esc goes
back, Tab is X, Space is Y, Page Up and Down turn the pages, Home and End scroll a game's details, and typing a letter
starts a search. F1 opens the menu in a game. The hints at the bottom of the screen name the keys once it's used.

A USB mouse works on system version 2.0.17559. Plug it in after Flashpoint has started; one plugged in before needs
plugging in again. In the launcher a click picks a game and a click on the one picked plays it, a right click opens
its menu, and everything else, tags, the search, the lists, the menus and the hints at the bottom, takes a click. The
wheel turns the pages of games, or scrolls the details it's over. In a game the mouse has a pointer of its own, black
edged in white, beside the controllers'; its middle button opens the menu. Mouse settings has its sensitivity,
acceleration and raw input (the mouse's own movement, no acceleration), for every game.

## Limits

For how specific games run, see [COMPATIBILITY.md](COMPATIBILITY.md).

- Speed: most games made for Flash Player run well, but heavy ones run slower than on a PC. Games that draw their whole
  screen in software, or that run a lot of physics (Crush the Castle at the start of a level), can be slow.
- Memory: the console has 512 MB in all. When a game needs more, part of its memory goes to a swap file (`swap.bin`,
  beside `default.xex`, up to 512 MB); without it, the game closes. It can be turned off in Options, Graphics. The game can freeze or slow down while the swap works; a warning at
  the top of the screen says so, with how much is in the file and a sign that turns while it's busy.
- Not supported: Stage3D, Pixel Bender, filters (glow, blur, drop shadow), and the Overlay, Hard Light and Difference
  blend modes. Darken is drawn as Multiply.
- Only Flash games, and only those whose files are in Flashpoint's download or on its legacy server. Games never reach the
  live web, so online features and multiplayer don't connect.

## Building

The port runs Ruffle and the launcher (`player/`, in Rust) as WebAssembly, turned into C by
[w2c2](https://github.com/turbolent/w2c2), and compiled for the console with
[xsdk-edge](https://github.com/miguelzinn0132/xsdk-edge), this project's fork of xsdk, together with a small host
(`host/`, in C) for graphics through vulkan4xenon, sound, controllers, files and HTTPS. The same host also builds for
Linux, to test on a PC.

Since 0.3.0 the console build uses xsdk-edge instead of xsdk. What the fork adds over xsdk, each usable by any title:

- A swap file for memory past the console's 512 MB (`xsdk/swap.h`): the least used 64 KB pages go to a file when the
  console runs short, packed and written in batches from a thread of their own, and come back when touched.
- A USB keyboard (`xsdk/keyboard.h`) through XAM's key queue, and a USB mouse (`xsdk/mouse.h`) through hooks on the
  kernel's HID driver while the title runs, on 2.0.17559.
- Drawing over the frame on screen while a title is stuck in a long one (the swap warning), a log flushed on request,
  and the real screen size told to the kernel, so Aurora's and xbdm's screenshots come out 1280x720, not 640x480.

Its README and docs/GUIDE.md ("Keyboard, mouse and swap") show how a title uses them.

You need:

- Rust 1.100.1 with the `wasm32-wasip1-threads` target
- [w2c2](https://github.com/turbolent/w2c2) and [wabt](https://github.com/WebAssembly/wabt)
- [xsdk-edge](https://github.com/miguelzinn0132/xsdk-edge) (xsdk with a swap file, among other things) and its GCC, and
  vulkan4xenon

`tools/build.sh` looks for them in `~/Tools`, `~/Git` and `~/xsdk-edge-gcc`; set `W2C2`, `WABT`, `XSDK`, `XSDK_GCC` and
`V4X` to use other places.

    tools/fetch.sh            # Ruffle, gc-arena, curl and Mbed TLS at the right versions, with this project's patches
    tools/build.sh net
    tools/build.sh shaders
    tools/build.sh wasm
    tools/build.sh gen
    tools/build.sh xenon      # or pc, for the Linux build
    tools/stage.sh            # gathers build/stage/flashpoint-xenon, the folder to copy to the console

### The recompiler

ActionScript 3 that runs often is compiled to PowerPC machine code while the game runs (`host/jit_ppc.c`, with Ruffle's
`core/src/avm2/jit.rs`); everything else runs in Ruffle's interpreter. ActionScript 1 and 2 always use the interpreter.


## Licences

flashpoint-xenon is free software under the GNU General Public License, version 2 or (at your option) any later version;
see [LICENSE](LICENSE).

It's built on Ruffle, curl, Mbed TLS and other projects, each under its own licence. [THIRD_PARTY.md](THIRD_PARTY.md)
lists them, and explains why a release's `default.xex` is distributed under GPL version 3. A release's `licenses/` folder
has every licence text, including each Rust crate's (`tools/licenses.py` gathers them).

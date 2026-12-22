#!/usr/bin/env python3
"""Writes a controller script for the PC test build (FPX_PAD) from steps like a player's:
    pad_script.py 'wait 60' 'point 640 330' 'press a' 'hold ly=-1 120' 'edge up' ...
The pointer starts in the middle, 640 by 360, and a stick held full over moves it 900 pixels a second at 1280x720. A step
lasts frames, so "point" needs the game's frame rate while the pointer moves: PAD_FPS, 60 if not given."""
import os, sys
BUTTONS = "a b x y back guide start ls rs lb rb up down left right".split()
AXES = "lx ly rx ry lt rt".split()
FPS, frame, pointer, lines = float(os.environ.get("PAD_FPS", 60)), 0, [640.0, 360.0], []


def state(frames, axes={}, buttons=0):
    global frame
    values = [round(32767 * axes.get(a, 0)) for a in AXES]
    lines.append(f"{frame} {' '.join(map(str, values))} {buttons:x}")
    frame += frames


for step in sys.argv[1:]:
    verb, *args = step.split()
    if verb == "wait":
        state(int(args[0]))
    elif verb == "press":
        state(6, {a: 1 for a in args if a in AXES}, sum(1 << BUTTONS.index(b) for b in args if b in BUTTONS))
        state(12)
    elif verb == "hold":  # hold lx=1 rt=1 a 60
        axes = {k: float(v) for k, v in (a.split("=") for a in args[:-1] if "=" in a)}
        state(int(args[-1]), axes, sum(1 << BUTTONS.index(b) for b in args[:-1] if "=" not in b))
        state(6)
    elif verb == "point":  # point 640 330: by the right stick, full and then at a quarter of the speed, an axis at a time
        for axis, to in enumerate(map(float, args)):
            for push in (1.0, 0.5):
                # The launcher's speed is 900 pixels a second times the push, twice over.
                step = 900 * push * push / FPS
                frames = int(abs(to - pointer[axis]) / step + (0.5 if push < 1 else 0))
                if frames:
                    sign = 1 if to > pointer[axis] else -1
                    state(frames, {("rx", "ry")[axis]: sign * push})
                    pointer[axis] += sign * frames * step
        state(4)
    elif verb == "edge":  # edge up: against the side of the screen, where the pointer is known for sure
        axis, sign = {"left": (0, -1), "right": (0, 1), "up": (1, -1), "down": (1, 1)}[args[0]]
        state(int(FPS * 2), {("rx", "ry")[axis]: sign})
        pointer[axis] = (0, (1279, 719)[axis])[sign > 0]
        state(4)
    else:
        sys.exit(f"pad_script.py: no step {verb!r}")
print("\n".join(lines))

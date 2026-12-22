#!/usr/bin/env python3
"""Splits shaders/flash.glsl into its entry points and compiles them: with glslang alone for the PC build, or with
vulkan4xenon's build_shaders.py, which adds xost's Xenos containers. Writes <out>/shaders.c with `game_shaders`."""
import argparse, os, subprocess, sys
from pathlib import Path

def split(text):
    parts, entries, name, kind = {}, [], None, None
    for line in text.splitlines():
        if line.startswith("//@"):
            kind, *rest = line[3:].split()
            name = rest[0] if rest else "common"
            parts[name if kind in ("part", "common") else (kind, name)] = body = []
            if kind in ("vert", "frag"):
                entries.append((kind, name, rest[1:]))
        elif name:
            body.append(line)
    for kind, name, uses in entries:
        yield name, kind, "\n".join("\n".join(parts[p]) for p in ["common", *uses, (kind, name)]) + "\n"

def write_if_new(path, text):
    if not path.exists() or path.read_text() != text:
        path.write_text(text)

a = argparse.ArgumentParser()
a.add_argument("source", type=Path)
a.add_argument("out", type=Path)
a.add_argument("--v4x", type=Path, help="vulkan4xenon's folder, for the console's build")
a.add_argument("--xost", type=Path)
a = a.parse_args()
a.out.mkdir(parents=True, exist_ok=True)
names = []
for name, kind, text in split(a.source.read_text()):
    path = a.out / f"{name}.{'vert' if kind == 'vert' else 'frag'}"
    write_if_new(path, text)
    names.append(path)
code = ['#include "shaders.h"', ""]
if a.v4x:
    r = subprocess.run([sys.executable, str(a.v4x / "tools/build_shaders.py"), "--xost", str(a.xost), "--glslang",
        "glslangValidator", "--optimize", "--output", str(a.out / "xenos"), *map(str, names)])
    if r.returncode:
        sys.exit(r.returncode)
    code.insert(1, '#include "xenos.h"')
    words = lambda p: p.name.replace(".", "_") + "_spirv"
    size = lambda p: words(p).upper() + "_BYTES"
else:
    for p in names:
        r = subprocess.run(["glslangValidator", "-V", "--vn", p.name.replace(".", "_") + "_spv", str(p), "-o",
            str(p) + ".h"], capture_output=True, text=True)
        if r.returncode:
            sys.exit(f"{p}:\n{r.stdout}")
        code.append(f'#include "{p.name}.h"')
    words = lambda p: p.name.replace(".", "_") + "_spv"
    size = lambda p: "sizeof " + words(p)
code.append("const GameShader game_shaders[] = {")
code += [f'\t{{"{p.stem}", {words(p)}, {size(p)}}},' for p in names]
code += ["};", "const unsigned game_shader_count = sizeof game_shaders / sizeof *game_shaders;", ""]
write_if_new(a.out / "shaders.c", "\n".join(code))
write_if_new(a.out / "shaders.h", "#include <stddef.h>\n#include <stdint.h>\ntypedef struct { const char *name; const uint32_t *words; "
    "size_t bytes; } GameShader;\nextern const GameShader game_shaders[];\nextern const unsigned game_shader_count;\n")

#!/usr/bin/env python3
"""Writes a header naming w2c2's mangled imports and exports as the host's C has them:
    imports.py gen/game.h gen/game_names.h"""
import re, sys
text = open(sys.argv[1]).read()
module = re.search(r"typedef struct (\w+)Instance \{", text)[1]
unescape = lambda s: re.sub(r"X([0-9A-F]{2})", lambda m: chr(int(m[1], 16)), s)
out = ["#pragma once", '#include "game.h"', f"typedef {module}Instance GameInstance;",
    f"#define game_instantiate {module}Instantiate"]
for m in re.finditer(rf"{module}Import(\d+)_(\w+)\(", text):
    n = int(m[1])
    # The length is the module name's unescaped one, so walk that many characters.
    rest, i, count = m[2], 0, 0
    while count < n:
        i += 3 if re.match(r"X[0-9A-F]{2}", rest[i:]) else 1
        count += 1
    field = re.sub(r"^\d+_", "", rest[i:])
    out.append(f"#define import_{re.sub(r'[^a-z0-9_]', '_', unescape(field))} {m[0][:-1]}")
for m in re.finditer(rf"{module}Export\d+_(\w+)\(", text):
    out.append(f"#define export_{re.sub(r'[^a-z0-9_]', '_', unescape(m[1]))} {m[0][:-1]}")
open(sys.argv[2], "w").write("\n".join(dict.fromkeys(out)) + "\n")

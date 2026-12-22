#!/usr/bin/env python3
"""For a build with PROFILE=1 (tools/build.sh): has each function of w2c2's C say when it runs, for host/profile.c.
    profile.py <folder of the C> <the module, with names>
A function stores its number as it starts and after each call, and never reads it, which the console would wait for."""
import glob, re, subprocess, sys
folder, module = sys.argv[1:]
data = open(module, "rb").read()


def leb(p):
    r = s = 0
    while True:
        b = data[p]
        p += 1
        r |= (b & 127) << s
        s += 7
        if b < 128:
            return r, p


names, p = {}, 8
while p < len(data):
    kind = data[p]
    size, p = leb(p + 1)
    end = p + size
    if kind == 0:
        n, q = leb(p)
        section, q = data[q:q + n], q + n
        while section == b"name" and q < end:
            part = data[q]
            n, q = leb(q + 1)
            after = q + n
            if part == 1:
                count, q = leb(q)
                for _ in range(count):
                    index, q = leb(q)
                    n, q = leb(q)
                    names[index], q = data[q:q + n].decode(), q + n
            q = after
    p = end
assert names, "the module has no names"
order = sorted(names)
plain = subprocess.run(["c++filt", "-s", "rust"], input="\n".join(names[i] for i in order), capture_output=True, text=True, check=True).stdout.split("\n")
plain = [re.sub(r"\[[0-9a-f]{8,}\]", "", n).replace("ruffle_core::", "").replace('"', "'").replace("\\", "/")[:150] for n in plain]
with open(f"{folder}/profile_names.h", "w") as out:
    out.write(f"static const char *const profile_names[{max(order) + 1}] = {{\n")
    for i, n in zip(order, plain):
        out.write(f'\t[{i}] = "{n}",\n')
    out.write("};\n")

start = re.compile(r"^\w.*gameFunction(\d+)\(wasmModuleInstance\* ?instance\b.*\{$")
call = re.compile(r"^\s.*(gameFunction\d+|entry\.\w+\)?)\(.*\);$")
marked = 0
for path in glob.glob(f"{folder}/*.c"):
    now, lines = None, open(path).read().split("\n")
    for n, line in enumerate(lines):
        if m := start.match(line):
            now = m[1]
        elif line == "}":
            now = None
            continue
        elif now is None or "wasmTableGet" in line or not ("gameFunction" in line or "entry." in line) or not call.match(line):
            continue
        lines[n] += f" instance->profiled = {now};"
        marked += bool(m)
    open(path, "w").write("\n".join(lines))
assert marked > len(names) * 0.8, f"only {marked} of {len(names)} functions marked"
base = open(f"{folder}/w2c2_base.h").read()
field = "    void (*freeChild)(struct wasmModuleInstance* child);\n};"
assert base.count(field) == 1
open(f"{folder}/w2c2_base.h", "w").write(base.replace(field, field[:-2] + "    volatile U32 profiled;\n};"))
print(f"profile: {marked} functions marked")

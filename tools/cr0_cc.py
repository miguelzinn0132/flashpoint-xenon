#!/usr/bin/env python3
"""A compiler launcher for the console: cr0_cc.py <gcc> <arguments>.

Titles run in 32-bit mode, where a record form ("mr.", "and.") compares only its result's low word with zero, though
GCC may use one to test a 64-bit value. This compiles to assembly with each instruction's pattern named (-dp), and
puts a 64-bit compare after every record form of a 64-bit pattern. A conditional branch those push out of its 32 KB
reach goes by way of an unconditional one."""
import os, re, subprocess, sys

# "	mr. 9,3	 # 8	[c=4 l=4]  *movdi_internal2/1"
RECORD = re.compile(r"\t([a-z]\w*)\. (\d+),.*#.*\]\s+\*?(\S+)")


def fixed(line):
    # Xenia skips these two, so they're written with ones it runs, and what's tested there is what the console runs.
    if m := re.match(r"\tclrlsldi(\.?) (\d+),(\d+),(\d+),(\d+)(.*)", line):
        line = f"\trldic{m[1]} {m[2]},{m[3]},{m[5]},{int(m[4]) - int(m[5])}{m[6]}\n"
    if m := re.match(r"\trldic(\.?) (\d+),(\d+),(\d+),(\d+)(.*)", line):
        line = f"\trldicl {m[2]},{m[3]},{m[4]},{m[5]}\n\trldicr{m[1]} {m[2]},{m[2]},0,{63 - int(m[4])}{m[6]}\n"
        return line + (f"\tcmpdi 0,{m[2]},0\n" if m[1] else "")
    if m := re.match(r"\tmcrf (\d),(\d)", line):
        return "".join(f"\tcror {4 * int(m[1]) + i},{4 * int(m[2]) + i},{4 * int(m[2]) + i}\n" for i in range(4))
    m = RECORD.match(line)
    # andi.'s result is 16 bits, and a store's conditional form has no result to compare.
    if not m or m[1] == "andi" or m[1].startswith("st") or not re.search(r"di(\d|_|/|$)", m[3]):
        return line
    return f"{line}\tcmpdi 0,{m[2]},0\n"


def detour(line):
    m = re.match(r"\t(b\w+[+-]?)\s+(.*?)(\.L\w+)", line)
    return f"\t{m[1]} {m[2]}8f\n\tb 9f\n8:\tb {m[3]}\n9:\n" if m else line


def main(command):
    if "-c" not in command or not command[command.index("-c") + 1].endswith(".c"):
        return subprocess.call(command)
    output = command[command.index("-o") + 1]
    assembly = output + ".s"
    compile = ["-S" if a == "-c" else assembly if a == output else a for a in command]
    if status := subprocess.call(compile + ["-dp"]):
        return status
    with open(assembly, encoding="latin-1") as f:
        lines = [fixed(line) for line in f]
    machine = [a for a in command[1:] if a.startswith("-m")]
    for _ in range(8):
        with open(assembly, "w", encoding="latin-1") as f:
            f.writelines(lines)
        run = subprocess.run([command[0], *machine, "-c", assembly, "-o", output], stderr=subprocess.PIPE, text=True)
        far = {int(n) for n in re.findall(r":(\d+): Error: operand out of range", run.stderr)}
        if not far:
            break
        lines = [detour(line) if n in far else line for n, line in enumerate("".join(lines).splitlines(True), 1)]
    sys.stderr.write(run.stderr)
    status = run.returncode
    os.remove(assembly)
    return status


sys.exit(main(sys.argv[1:]))

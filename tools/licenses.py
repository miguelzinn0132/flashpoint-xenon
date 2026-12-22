#!/usr/bin/env python3
"""Writes the licences of the Rust crates built into the game, for the release's licenses folder:
    tools/licenses.py OUT.txt
Takes the crates `player/` links (not build tools), and each one's licence files as its package ships them."""
import json
import os
import subprocess
import sys

ROOT = os.path.dirname(os.path.dirname(os.path.abspath(__file__)))
TARGET = "wasm32-wasip1-threads"


def cargo(*args):
    return subprocess.run(["cargo", "+1.100.1", *args], cwd=os.path.join(ROOT, "player"), check=True,
                          capture_output=True, text=True).stdout


def linked():
    """The names and versions of the crates the game is built from."""
    tree = cargo("tree", "-e", "normal", "--target", TARGET, "--prefix", "none", "--format", "{p}")
    out = set()
    for line in tree.splitlines():
        parts = line.split()
        if len(parts) >= 2:
            out.add((parts[0], parts[1].lstrip("v")))
    return out


def licence_files(directory):
    names = sorted(n for n in os.listdir(directory)
                   if n.upper().startswith(("LICENSE", "LICENCE", "COPYING", "NOTICE", "UNLICENSE")))
    return [os.path.join(directory, n) for n in names if os.path.isfile(os.path.join(directory, n))]


def main():
    wanted = linked()
    meta = json.loads(cargo("metadata", "--format-version", "1", "--filter-platform", TARGET))
    texts = {}  # one copy of each text, with the crates that have it
    order = []
    for p in sorted(meta["packages"], key=lambda p: p["name"]):
        if (p["name"], p["version"]) not in wanted or p["name"] == "flashpoint-xenon":
            continue
        here = os.path.dirname(p["manifest_path"])
        files = licence_files(here)
        # Crates of a workspace often keep theirs at its top, as Ruffle's and NihAV's do.
        up, steps = here, 0
        while not files and steps < 3 and "/registry/src/" not in up and up != os.path.join(ROOT, "third_party"):
            up, steps = os.path.dirname(up), steps + 1
            files = licence_files(up)
        name = f"{p['name']} {p['version']} ({p.get('license') or 'see its licence'})"
        if not files:
            files = [None]
        for f in files:
            text = open(f, encoding="utf-8", errors="replace").read().strip() if f else \
                f"Licensed under {p.get('license')}; the package ships no licence file. Its source: https://crates.io/crates/{p['name']}"
            if text not in texts:
                texts[text] = []
                order.append(text)
            texts[text].append(name)
    with open(sys.argv[1], "w", encoding="utf-8") as out:
        out.write("Licences of the Rust crates built into flashpoint-xenon (see THIRD_PARTY.md).\n")
        out.write("Each text comes after the list of crates it applies to.\n\n")
        for text in order:
            out.write("=" * 78 + "\n")
            out.write("Applies to: " + ", ".join(sorted(set(texts[text]))) + "\n")
            out.write("=" * 78 + "\n\n" + text + "\n\n")


main()

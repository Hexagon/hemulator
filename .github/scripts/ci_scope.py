#!/usr/bin/env python3
"""Print the packages that `cargo test` runs for the words in a PR title.

Usage: ci_scope.py <title>

"[ci nes gb]" gives the packages of these two systems. A system is named as its
folder in crates/systems. "[ci linux]" and a title without words give nothing,
which means the whole workspace. An unknown word is an error, so that a typing
error does not leave out tests.
"""

import pathlib
import re
import sys
import tomllib

GROUPS = {
    "atari": ["atari2600", "atari5200", "atari7800", "atari800"],
    "computers": ["atari800", "c64", "msx", "pc", "pc64"],
    "nec": ["pcengine"],
    "nintendo": ["gameandwatch", "gb", "gba", "n64", "nds", "nes", "snes"],
    "sega": ["megadrive", "saturn", "sg1000", "sms"],
}


def main() -> None:
    root = pathlib.Path(__file__).resolve().parents[2] / "crates" / "systems"
    systems = {}
    for manifest in root.glob("*/Cargo.toml"):
        with manifest.open("rb") as file:
            systems[manifest.parent.name] = tomllib.load(file)["package"]["name"]

    title = sys.argv[1].lower()
    words = " ".join(re.findall(r"\[ci ([^\]]*)\]", title)).split()
    if "[ci " in title and not words:
        sys.exit("The title has no word after [ci")
    chosen = set()
    for word in words:
        if word in GROUPS:
            chosen.update(GROUPS[word])
        elif word in systems:
            chosen.add(word)
        elif word != "linux":
            known = ", ".join(["linux", "none", *sorted(GROUPS), *sorted(systems)])
            sys.exit(f"Unknown word in the title: {word}. Known words: {known}")
    if "linux" not in words:
        print(" ".join(f"-p {systems[name]}" for name in sorted(chosen)))


main()

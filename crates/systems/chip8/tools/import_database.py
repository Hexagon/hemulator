#!/usr/bin/env python3
"""Make src/programs.txt from the CHIP-8 database.

https://github.com/chip-8/chip-8-database (MIT license)

Usage: import_database.py <database directory> > src/programs.txt
"""

import json
import sys
from pathlib import Path

# In the order they are tried when a program names no platform it prefers
PLATFORMS = {
    "originalChip8": "chip8",
    "hybridVIP": "chip8",
    "twoPageChip8": "hires",
    "modernChip8": "modern",
    "chip48": "chip48",
    "superchip": "schip",
    "xochip": "xo",
}
QUIRKS = ["shift", "memoryIncrementByX", "memoryLeaveIUnchanged", "wrap", "jump", "vblank", "logic"]
KEYS = ["up", "down", "left", "right", "a", "b"]

print("# Made by tools/import_database.py from https://github.com/chip-8/chip-8-database")
print("# Copyright (c) the CHIP-8 database authors, MIT license")
print("# SHA-1 of the program, platform, [t=instructions per frame], [quirk=0/1]..., [k=keypad for " + ",".join(KEYS) + "]")

lines = []
for program in json.loads((Path(sys.argv[1]) / "programs.json").read_text(encoding="utf-8")):
    for sha1, rom in program["roms"].items():
        quirky = rom.get("quirkyPlatforms", {})
        named = [p for p in rom.get("platforms", []) + list(quirky) if p in PLATFORMS]
        if not named:
            continue
        platform = named[0]
        fields = [sha1, PLATFORMS[platform]]
        if "tickrate" in rom:
            fields.append(f"t={rom['tickrate']}")
        for name, on in quirky.get(platform, {}).items():
            assert name in QUIRKS, name
            fields.append(f"{name}={int(on)}")
        keys = rom.get("keys") or {}
        if any(key in keys for key in KEYS):
            fields.append("k=" + "".join(f"{keys[key]:X}" if key in keys else "-" for key in KEYS))
        lines.append(" ".join(fields))
print("\n".join(sorted(lines)))

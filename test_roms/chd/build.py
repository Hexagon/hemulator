#!/usr/bin/env python3
"""Build the CHD files with chdman of MAME (made with 0.289): build.py <chdman>

mixed-*.chd  several kinds of track, and pregaps in the file and outside of it, with
             different codecs. The test in crates/core/src/optical/chd.rs makes the same
             sectors and compares them.
saturn.chd   ../saturn/test.iso
others       only what tells the system: the volume of the file system, or the sector that
             the system card of the PC Engine looks for. They do not start.
"""

import pathlib
import struct
import subprocess
import sys
import tempfile

HERE = pathlib.Path(__file__).parent


def pattern(seed, count):
    """Bytes that no codec can leave out"""
    value = seed
    result = bytearray()
    for _ in range(count):
        value = (value * 1103515245 + 12345) & 0x7FFFFFFF
        result.append(value >> 16 & 0xFF)
    return bytes(result)


def cooked(track, sectors, size):
    """Sectors with a short pattern and zeros"""
    parts = (pattern(track * 256 + i, 64) for i in range(sectors))
    return b"".join(part + bytes(size - 64) for part in parts)


def sound(track, sectors):
    """Two ramps, in the byte order of a CUE sheet"""
    frames = range(sectors * 588)
    return b"".join(
        struct.pack("<hh", (i * 7 + track * 1000) % 20000 - 10000, 5000 - i % 9000) for i in frames
    )


def volume(name):
    """A file system with nothing but its name"""
    sector = b"\x01CD001\x01\x00" + name.ljust(32)
    return bytes(16 * 2048) + sector.ljust(2048, b"\0") + b"\xffCD001\x01".ljust(2048, b"\0")


MIXED = """FILE "1.bin" BINARY
  TRACK 01 MODE1/2048
    INDEX 01 00:00:00
FILE "2.bin" BINARY
  TRACK 02 AUDIO
    INDEX 00 00:00:00
    INDEX 01 00:00:03
FILE "3.bin" BINARY
  TRACK 03 AUDIO
    PREGAP 00:00:05
    INDEX 01 00:00:00
FILE "4.bin" BINARY
  TRACK 04 MODE2/2336
    INDEX 01 00:00:00
"""

PC_ENGINE = """FILE "1.bin" BINARY
  TRACK 01 AUDIO
    INDEX 01 00:00:00
FILE "2.bin" BINARY
  TRACK 02 MODE1/2048
    INDEX 01 00:00:00
"""

AUDIO = """FILE "1.bin" BINARY
  TRACK 01 AUDIO
    INDEX 01 00:00:00
"""


def main():
    chdman = pathlib.Path(sys.argv[1]).resolve()

    def make(name, sheet, files, codecs="cdlz,cdzl,cdfl"):
        with tempfile.TemporaryDirectory() as folder:
            folder = pathlib.Path(folder)
            for number, data in enumerate(files, 1):
                (folder / f"{number}.bin").write_bytes(data)
            source = folder / "disc.cue"
            source.write_text(sheet)
            target = HERE / f"{name}.chd"
            command = [chdman, "createcd", "-f", "-c", codecs, "-i", source, "-o", target]
            subprocess.run(command, check=True, stdout=subprocess.DEVNULL)
            print(name, target.stat().st_size)

    one = 'FILE "1.bin" BINARY\n  TRACK 01 MODE1/2048\n    INDEX 01 00:00:00\n'
    mixed = [cooked(1, 9, 2048), sound(2, 13), sound(3, 6), cooked(4, 10, 2336)]
    make("mixed-default", MIXED, mixed)
    make("mixed-deflate", MIXED, mixed, "cdzl")
    make("mixed-zstd", MIXED, mixed, "cdzs")
    make("saturn", one, [(HERE / "../saturn/test.iso").read_bytes()])
    make("playstation", one, [volume(b"PLAYSTATION")])
    make("pc", one, [volume(b"")])
    header = bytes(0x20) + b"PC Engine CD-ROM SYSTEM"
    make("pcengine", PC_ENGINE, [bytes(2352 * 4), bytes(2048) + header.ljust(2048, b"\0") + cooked(2, 20, 2048)])
    # chdman cannot read its own file if every hunk has the same kind of data.
    make("audio", AUDIO, [sound(1, 26)])


main()

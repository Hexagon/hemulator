#!/usr/bin/env python3
"""Pack the code in test.bin as a program, a disk and a tape."""

import struct

START = 0x3000
SECTOR = 400

code = open("test.bin", "rb").read()
blocks = [code[i : i + 128].ljust(128, b"\0") for i in range(0, len(code), 128)]
assert code[1] == len(blocks)

# Program: one segment, and the start address in RUNAD
end = START + len(code) - 1
segments = struct.pack("<HHH", 0xFFFF, START, end) + code
segments += struct.pack("<HHH", 0x02E0, 0x02E1, START + 6)
open("test.xex", "wb").write(segments)

# Disk with 720 sectors of 128 bytes; one has a pattern to read
sectors = blocks + [bytes(128)] * (720 - len(blocks))
sectors[SECTOR - 1] = bytes(i ^ 0xA5 for i in range(128))
header = struct.pack("<HHHH8x", 0x0296, 720 * 128 // 16, 128, 0)
open("test.atr", "wb").write(header + b"".join(sectors))


def checksum(data):
    total = 0
    for byte in data:
        total += byte
        total = (total & 0xFF) + (total >> 8)
    return total


def chunk(name, value, data=b""):
    return name + struct.pack("<HH", len(data), value) + data


# Tape: records with two sync bytes, a type, 128 bytes and a checksum
tape = chunk(b"FUJI", 0, b"Hemulator test") + chunk(b"baud", 600)
pause = 15000
for kind, block in [(0xFC, block) for block in blocks] + [(0xFE, bytes(128))]:
    record = bytes([0x55, 0x55, kind]) + block
    tape += chunk(b"data", pause, record + bytes([checksum(record)]))
    pause = 250
open("test.cas", "wb").write(tape)

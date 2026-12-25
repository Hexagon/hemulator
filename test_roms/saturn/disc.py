"""Make the disc image: boot sectors, an ISO 9660 file system, and the program.

Usage: disc.py boot.bin program.bin test.iso
"""
import struct
import sys

SECTOR = 2048
LOAD_ADDRESS = 0x06004000
PROGRAM_SECTOR = 20

boot_code, program = (open(name, "rb").read() for name in sys.argv[1:3])


def text(value, length):
    return value.encode("ascii").ljust(length)


def both(value):
    return struct.pack("<I", value) + struct.pack(">I", value)


def both16(value):
    return struct.pack("<H", value) + struct.pack(">H", value)


# The boot sectors begin with a description of the disc. There is no security
# code, so a console does not start it.
boot = bytearray(16 * SECTOR)
boot[0x00:0x40] = (
    text("SEGA SEGASATURN ", 16)
    + text("SEGA TP HEMU", 16)
    + text("T-00000H  V1.000", 16)
    + text("20260101CD-1/1  ", 16)
)
boot[0x40:0x60] = text("JTUE", 16) + text("J", 16)
boot[0x60:0xD0] = text("HEMULATOR TEST", 112)
boot[0xE0:0x100] = struct.pack(">8I", len(boot), 0, 0, 0, LOAD_ADDRESS, 0, 0, 0)
boot[0xE00 : 0xE00 + len(boot_code)] = boot_code


def record(sector, size, flags, name):
    data = (
        both(sector)
        + both(size)
        + bytes([126, 1, 1, 0, 0, 0, 0, flags, 0, 0])
        + both16(1)
        + bytes([len(name)])
        + name
    )
    data += b"\0" * (len(data) % 2)
    return bytes([len(data) + 2, 0]) + data


root = record(18, SECTOR, 2, b"\0")
directory = root + record(18, SECTOR, 2, b"\1") + record(
    PROGRAM_SECTOR, len(program), 0, b"0TEST.BIN;1"
)
sectors = PROGRAM_SECTOR + (len(program) + SECTOR - 1) // SECTOR
path_table = bytes([1, 0]) + struct.pack(">IH", 18, 1) + b"\0\0"

volume = bytearray(SECTOR)
volume[0:8] = b"\1CD001\1\0"
volume[8:72] = text("SEGA SATURN", 32) + text("HEMULATOR_TEST", 32)
volume[80:88] = both(sectors)
volume[120:132] = both16(1) + both16(1) + both16(SECTOR)
volume[132:140] = both(len(path_table))
volume[148:152] = struct.pack(">I", 19)
volume[156 : 156 + len(root)] = root
volume[881] = 1

image = bytes(boot) + bytes(volume) + b"\xffCD001\1".ljust(SECTOR, b"\0")
image += directory.ljust(SECTOR, b"\0") + path_table.ljust(SECTOR, b"\0")
image += program.ljust((sectors - PROGRAM_SECTOR) * SECTOR, b"\0")
open(sys.argv[3], "wb").write(image)

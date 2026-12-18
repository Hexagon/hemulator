#!/bin/sh
# Build test.exe (PS-X EXE) from test.s.
# Requires a mipsel GNU toolchain: sudo apt-get install binutils-mipsel-linux-gnu
set -e
cd "$(dirname "$0")"
P=${PREFIX:-mipsel-linux-gnu}
$P-as -march=r3000 -mno-shared -o test.o test.s
$P-ld -Ttext=0x80010000 -e _start -o test.elf test.o
$P-objcopy -O binary -j .text test.elf test.bin
python3 - <<'PY'
import struct
body = open("test.bin", "rb").read()
body += b"\0" * (-len(body) % 0x800)
hdr = bytearray(0x800)
hdr[0:8] = b"PS-X EXE"
struct.pack_into("<IIII", hdr, 0x10, 0x80010000, 0, 0x80010000, len(body))
struct.pack_into("<II", hdr, 0x30, 0x801FFF00, 0)
hdr[0x4C:0x4C + 13] = b"Hemulator PS1"
open("test.exe", "wb").write(bytes(hdr) + body)
PY
rm -f test.o test.elf test.bin
echo "built test.exe"

#!/bin/sh
# Build test.iso.
# Requires: sudo apt-get install binutils-sh4-linux-gnu binutils-m68k-linux-gnu
set -e
cd "$(dirname "$0")"
m68k-linux-gnu-as -m68000 -o sound.o sound.s
m68k-linux-gnu-ld -Ttext=0 -e 0 --oformat binary -o sound.bin sound.o
for name in boot:0x06002E00 test:0x06004000; do
    source=${name%:*}
    sh4-linux-gnu-as -big --isa=sh2 -o "$source.o" "$source.s"
    sh4-linux-gnu-ld -Ttext="${name#*:}" -e "${name#*:}" --oformat binary \
        -o "$source.bin" "$source.o"
done
python3 disc.py boot.bin test.bin test.iso
rm sound.o sound.bin boot.o boot.bin test.o test.bin
ls -l test.iso

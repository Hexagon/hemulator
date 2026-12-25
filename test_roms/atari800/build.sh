#!/bin/bash
# Build the Atari 800 test program (needs cc65 and Python 3)
set -e
cd "$(dirname "$0")"
ca65 --large-alignment -I /usr/share/cc65/asminc -o test.o test.s
ld65 -C test.cfg -o test.bin test.o
python3 build.py
rm test.o test.bin
ls -l test.xex test.atr test.cas

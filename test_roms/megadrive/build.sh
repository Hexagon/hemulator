#!/bin/bash
# Build the Mega Drive smoke test (needs binutils-m68k-linux-gnu)
set -e
cd "$(dirname "$0")"
m68k-linux-gnu-as -m68000 --register-prefix-optional -o test.o test.s
m68k-linux-gnu-ld -Ttext=0 -e 0 --oformat binary -o test.md test.o
rm test.o
chmod 644 test.md
ls -l test.md

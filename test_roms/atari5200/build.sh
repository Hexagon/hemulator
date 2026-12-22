#!/bin/bash
# Build the Atari 5200 smoke test (needs cc65)
set -e
cd "$(dirname "$0")"
ca65 -o test.o test.s
ld65 -C test.cfg -o test.a52 test.o
rm test.o
ls -l test.a52

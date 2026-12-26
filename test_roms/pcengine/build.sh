#!/bin/bash
# Build the PC Engine smoke test (needs cc65)
set -e
cd "$(dirname "$0")"
ca65 -o test.o test.s
ld65 -C test.cfg -o test.pce test.o
rm test.o
ls -l test.pce

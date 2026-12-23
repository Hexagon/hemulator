#!/bin/bash
# Build the C64 smoke test (needs cc65)
set -e
cd "$(dirname "$0")"
ca65 -o test.o test.s
ld65 -C test.cfg -o test.crt test.o
rm test.o
ls -l test.crt

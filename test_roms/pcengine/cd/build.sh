#!/bin/bash
# Build the card and the program of the disc for the CD-ROM unit (needs cc65)
set -e
cd "$(dirname "$0")"
for name in card disc; do
    ca65 -o $name.o $name.s
    ld65 -C $name.cfg -o $name.out $name.o
    rm $name.o
done
mv card.out card.pce
mv disc.out disc.bin
ls -l card.pce disc.bin

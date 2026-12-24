#!/bin/bash
# Build the MSX test ROM. Needs pasmo (apt-get install pasmo).
cd "$(dirname "$0")" || exit 1
pasmo test.asm test.rom

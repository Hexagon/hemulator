# Atari 800 test programs

## test.xex, test.atr, test.cas: smoke test

Written from scratch (`test.s`; build with `./build.sh`, which needs cc65 and
Python 3) for the 400/800, XL and XE. The same code is in three files, which
start in different ways:

- `test.xex`: program
- `test.atr`: disk, started by the OS
- `test.cas`: tape, started by the OS

It makes nine checks and writes the results on the screen and at `$0600`:
0 (`-`) not possible on this computer or without a disk, 1 (`O`) OK, 2 (`F`)
failed.

| Check | What |
|-------|------|
| LINES | `VCOUNT` agrees with the PAL register |
| TIMER | Interrupts of a POKEY timer |
| RANDOM | It runs, and stands still during a reset |
| PIA | Direction and output registers |
| COLLISION | Players with text, and with a missile |
| MEMORY | RAM below the OS (XL, XE) |
| BANKS | Four banks of extended memory (XE) |
| READ | A sector of the disk |
| WRITE | Write it back, and an error for a sector that does not exist |

Below are most graphics modes, divided by display list interrupts, with two
players and a missile. Then it plays a tone, and joystick 1 moves the yellow
player.

## acid800.atr: Acid800 1.2

Avery Lee's hardware accuracy test suite: 58 tests of the 6502 (including
undocumented instructions), ANTIC, GTIA, POKEY, PIA and the memory banks of the
XL, most of them exact to the cycle. 57 pass and one is skipped, as it needs a
65C816. On the 400/800 the test of the memory banks fails, because that computer
has none. The disk is the unmodified file from
<https://www.virtualdub.org/altirra.html>, distributed under this license:

> Altirra Acid800 test suite
> Copyright (C) 2010-2022 Avery Lee, All Rights Reserved.
>
> Permission is hereby granted, free of charge, to any person obtaining a copy
> of this software and associated documentation files (the "Software"), to deal
> in the Software without restriction, including without limitation the rights
> to use, copy, modify, merge, publish, distribute, sublicense, and/or sell
> copies of the Software, and to permit persons to whom the Software is
> furnished to do so, subject to the following conditions:
>
> The above copyright notice and this permission notice shall be included in all
> copies or substantial portions of the Software.
>
> THE SOFTWARE IS PROVIDED "AS IS", WITHOUT WARRANTY OF ANY KIND, EXPRESS OR
> IMPLIED, INCLUDING BUT NOT LIMITED TO THE WARRANTIES OF MERCHANTABILITY,
> FITNESS FOR A PARTICULAR PURPOSE AND NONINFRINGEMENT. IN NO EVENT SHALL THE
> AUTHORS OR COPYRIGHT HOLDERS BE LIABLE FOR ANY CLAIM, DAMAGES OR OTHER
> LIABILITY, WHETHER IN AN ACTION OF CONTRACT, TORT OR OTHERWISE, ARISING FROM,
> OUT OF OR IN CONNECTION WITH THE SOFTWARE OR THE USE OR OTHER DEALINGS IN THE
> SOFTWARE.

All files are used by `cargo test -p emu_atari800`.

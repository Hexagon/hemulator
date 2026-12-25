# Saturn test disc

`test.iso` is an ISO image with one program, written from scratch. It runs ten
tests, shows `OK` or the failure for each, and leaves the results in memory:

| Address | Content |
|---------|---------|
| `$06030000` | Counter of vertical blanks |
| `$06030010` | A bit for each passed test, `$3FF` if all pass |
| `$06030014` | `$600DCAFE` when all tests have been run |

The tests: multiplication, the division unit, the vertical blank interrupt, SCU
DMA, the SCU DSP, the slave CPU, the SMPC, reading a file with the CD block, a
save in the backup memory, and the sound CPU, which then plays a tone of 441 Hz.

The picture has the text on NBG2, a color gradient on NBG1, a rotated RBG0 inside
a window with color calculation, and sprites, a polygon with Gouraud shading, a
half transparent one, one with a mesh, and lines from the VDP1.

| File | Content |
|------|---------|
| `test.s` | The program for the SH-2s |
| `boot.s` | Code in the boot sectors that a BIOS starts |
| `sound.s` | The program for the 68000 |
| `font.inc` | The letters |
| `disc.py` | Makes the ISO image |

Build it with `./build.sh`. It needs Python 3, `binutils-sh4-linux-gnu` and
`binutils-m68k-linux-gnu`.

It runs as part of `cargo test -p emu_saturn`. The disc has no Sega security code
in its boot sectors, so a console or an original BIOS does not start it.

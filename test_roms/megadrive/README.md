# Mega Drive test ROM

`test.md` is written from scratch (`test.s`, build with `./build.sh`, needs
`binutils-m68k-linux-gnu`).

It shows bars in 16 colors on a gray board, two sprites that the pad in port 1
moves, and plays a tone. Start turns the backdrop below the board red.
A row of squares shows the results, green or red, from the left. The word at
`$FF0000` has the same as bits:

| Bit | Test |
| --- | --- |
| 0 | A DMA fill clears the VRAM |
| 1 | DMA from the ROM to the VRAM |
| 2 | DMA copy inside the VRAM |
| 3 | The Z80 runs a program from its RAM |
| 4 | Timer A of the YM2612 takes the right time |
| 5 | The save RAM keeps its values |
| 6 | 28 horizontal interrupts in a frame, one for each eighth line |
| 7 | The sprites report a collision |

It is `$00FF` when everything works, as it also is in Genesis Plus GX and
BlastEm. The first byte of the save RAM counts how often the ROM was started.
The test runs as part of `cargo test -p emu_megadrive`.

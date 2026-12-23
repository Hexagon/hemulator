# C64 test ROM

`test.crt` is a cartridge written from scratch (`test.s` and `font.inc`, build
with `./build.sh`, needs cc65). It runs in the Ultimax memory map with its own
characters, so it needs none of the system ROMs.

It shows white text on blue, 16 color bars drawn by raster interrupts, a yellow
sprite that the joystick in port 2 moves, and plays a tone. Any key makes the
border white. The byte at `$02` collects what worked:

| Bit | Test |
| --- | --- |
| 0 | 16 raster interrupts in a frame |
| 1 | Collision between the sprite and the text |
| 2 | Timer A of CIA 1 counts clock cycles exactly |
| 3 | Timer B of CIA 2 counts underflows of timer A |
| 4 | The oscillator of voice 3 can be read and moves |

It is `$1F` when everything works, and the test runs as part of
`cargo test -p emu_c64`.

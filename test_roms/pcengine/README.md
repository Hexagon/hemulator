# PC Engine test ROM

`test.pce` is an 8 KB HuCard, written from scratch (`test.s`, build with `./build.sh`,
needs cc65). It shows eight color bars, a dark blue area that starts with a raster
interrupt, a green sprite behind the background, and an orange box that the pad moves,
and plays a tone of 440 Hz on both sides.

It runs as part of `cargo test -p emu_pcengine`.

## CD-ROM unit

`cd/` has two programs for the CD-ROM² units (build with `cd/build.sh`), also written
from scratch:

- `card.pce` is a stand-in for a system card. It looks for the data track of the disc,
  loads a program from its third sector and starts it. It has none of the functions that
  games call.
- `disc.bin` is that program. The picture has one color: green when it is ready, blue while
  the CD plays (button I, Run pauses it), yellow while a sample plays (button II), red after
  an error. The test builds the disc around it, with an audio track and the sample.

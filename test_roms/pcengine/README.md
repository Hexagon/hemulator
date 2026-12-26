# PC Engine test ROM

`test.pce` is an 8 KB HuCard, written from scratch (`test.s`, build with `./build.sh`,
needs cc65). It shows eight color bars, a dark blue area that starts with a raster
interrupt, a green sprite behind the background, and an orange box that the pad moves,
and plays a tone of 440 Hz on both sides.

It runs as part of `cargo test -p emu_pcengine`.

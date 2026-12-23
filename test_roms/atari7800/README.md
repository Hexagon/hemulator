# Atari 7800 test ROM

`test.a78` is a 16 KB cartridge with an `.a78` header, written from scratch
(`test.s`, build with `./build.sh`, needs cc65). It shows 12 color bars made by
display list interrupts, the text `HEMULATOR 7800`, and a white box with a red
border that joystick 1 moves sideways, and plays a tone.

It runs as part of `cargo test -p emu_atari7800`. It has no signature, so an
original BIOS does not start it.

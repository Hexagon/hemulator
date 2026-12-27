# Game & Watch Emulation

Nintendo's Game & Watch handhelds (1980–1991) and compatible LCD games, built around the Sharp SM5xx microcontrollers.

## Current Status

✅ Functional. 159 games are known (59 Nintendo, 56 Tiger, 20 Elektronika, 17 Konami, 7 Tronica).

- [x] SM500, SM5A, SM510, SM511 and SM512
- [x] Buzzer and melody generator
- [x] LCD persistence, one or two screens
- [x] MAME ROM sets (`.zip`) and LCD-Game-Shrinker files (`.gw`)
- [x] Save states and debugger
- [ ] MAME artwork archives (backdrop and case)
- [ ] Gakken, Nelsonic (SM530) and other makers from MAME sets (some work as `.gw`)

### Verification

| What | How | Result |
|------|-----|--------|
| SM5A, SM510, SM511, SM512 | 280 random programs, registers compared with a MAME 0.264 trace after every instruction | 12.2 million instructions, no difference |
| Popeye (SM5A) | Trace, picture and sound compared with MAME | 313,222 instructions identical; same picture and game state after 1, 5 and 10 seconds with a key press; same pitch and length of the sounds |
| SM500 | Shares its code with the SM5A | Not compared: no game in the table uses it |
| Other games | | Not run with real ROMs yet |

## Structure

| Module | Contents |
|--------|----------|
| `cpu` | The chip family. Knows nothing about handhelds: input pins come through the `Pins` trait |
| `input` | Buttons and the key matrix |
| `lcd` | Response time of the glass |
| `artwork` | Background and segment images, drawing |
| `audio` | Resampling of the buzzer pin |
| `games` | Table of known games: chip, files, wiring |
| `mame`, `gw` | File loaders. Both produce a `handheld::Handheld` |

To add a game, add an entry to `games.rs`. No game has code of its own.

### CPU

All chips have a 4-bit accumulator, RAM addressed by BM and BL, a 15-bit divider that ticks at 32.768 kHz and a one second signal. The low six bits of the program counter are a shift register, so instructions that follow each other are spread over a 64-byte page. A halted chip wakes on the second signal or a key.

| Chip | ROM | Stack | LCD | Sound |
|------|-----|-------|-----|-------|
| SM500 | 1.2 KB | 1 | shift registers | R1 pin |
| SM5A | 1.8 KB | 1 | shift registers | R1 pin |
| SM510 | 2.7 KB | 2 | display RAM | divider gated by R |
| SM511, SM512 | 4 KB | 2 | display RAM | melody ROM |

### Input

The program drives select lines (S pins, or R2-R4 on the SM5A) and reads four K pins. BA and B are two extra pins. `Matrix` describes the wiring.

Buttons are passed to `set_buttons` as a combination of the constants in `input::buttons`. See the [controls](../../../docs/src/user/controls.md#game--watch-input) for the default keys.

## File Formats

**MAME ROM set (`.zip`)**: program, melody ROM (SM511/SM512) and one SVG per screen. Files are recognised by name or CRC-32. Segments are the SVG elements with a title such as `2.0.3` (group, segment, common).

**`.gw`**: chip name, flags, ROMs, key matrix and artwork scaled to 320x240. Compressed with LZ4, ZLIB, LZMA or not at all. The background is RGB565, or a JPEG after the compressed data. The layout is described in `gw.rs`.

**`.mgw`**: archives of gw-libretro hold compiled scripts that imitate a game. They have no chip program, so they are rejected with an explanation.

## References

- MAME: `src/devices/cpu/sm510/` and `src/mame/handheld/hh_sm510.cpp` (BSD-3-Clause)
- Sharp data sheets for the SM500, SM5A, SM510 and SM511
- [Game & Watch technical info](https://www.seanriddle.com/gnw.html)
- [LCD-Game-Shrinker](https://github.com/bzhxx/LCD-Game-Shrinker), which makes `.gw` files

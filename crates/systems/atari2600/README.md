# Atari 2600 Implementation

The Atari 2600 Video Computer System (1977) has no video memory: the program
feeds the video chip while the television draws the line. Everything is
therefore emulated in step with the color clock.

## Current Status

✅ Fully working. Verified against the Stella emulator, with the same scripted
input in both:

- **A collection of 765 images** (commercial games, prototypes, pirates and
  homebrew): the cartridge type is recognized as in Stella for all of them.
  Without input, 737 of them show the same picture, dot by dot, in the frames
  compared. Most of the other 28 take a random number from the state at power
  on or have paddles in a slightly different position; the rest use a controller
  that is not emulated. With input, differences come from games that take random
  numbers from the moment of a key press.
- **Sound**: the spectrum over time agrees in the 20 games compared.
- **Generated test programs** that write random values to the TIA at random
  times (positions, motion, sizes, playfield, colors). See
  [Differences to Stella](#differences-to-stella).
- **`cargo test -p emu_atari2600`**: chip, cartridge and controller tests, and
  the programs in `test_roms/atari2600/`.

## Architecture

| Part | Where | Notes |
|------|-------|-------|
| CPU, 6507 | `emu_core::cpu_6502` | Every bus cycle, dummy ones included, goes through the bus |
| Bus | `bus.rs` | 13 address lines; three color clocks per CPU cycle, WSYNC stops the CPU |
| TIA | `tia/` | Video (`mod.rs`, `objects.rs`), sound (`audio.rs`), input pins (`input.rs`), palettes |
| RIOT | `emu_core::mos_6532` | RAM, ports with direction registers, timer with interrupt flag, edge detection. Reusable |
| Television | `television.rs` | Makes pictures of the lines between vertical syncs, chooses NTSC or PAL |
| Cartridges | `cartridge/` | Banking, recognition (`detect.rs`), DPC, Supercharger |
| Controllers | `controller.rs` | Electrical state of the ports, and finding out what a game wants |

### TIA

Players, missiles and the ball have no position registers. Each has a counter
that runs over the visible part of the line and starts to draw when it reaches
certain values. The model keeps these counters, their two phase clock and the
delays after a register write, so the effects that programs make use of follow
from it: HMOVE at any time, the comb of black lines, extra motion clocks,
objects that are reset or resized while they are drawn, missiles locked to
players, and the "Cosmic Ark" star field.

The sound circuit is modelled by its shift registers (4, 5 and 9 bits) and
runs at two clocks per line. The volume of the two channels adds up in a
resistor network, so it is not linear.

### Cartridges

The type is found by looking at the contents of the image: its size, repeated
halves, the instructions that access hotspots, and signatures of boards. No
list of games is used.

| Type | Size | Notes |
|------|------|-------|
| ROM | up to 4 KB | Also with 128 bytes of RAM |
| CommaVid | 2-4 KB | 1 KB of RAM |
| F8, F6, F4 | 8, 16, 32 KB | Atari, also with 128 bytes of RAM (Superchip) |
| FA, FA2 | 12, 24-28 KB | 256 bytes of RAM |
| FE | 8 KB | Activision |
| E0, E7 | 8, 8-16 KB | Parker Bros., M Network |
| F0 | 64 KB | Megaboy |
| EF, DF, BF | 64, 128, 256 KB | Also with RAM |
| 3F, 3E, 3E+ | up to 512 KB | Tigervision and extensions with RAM |
| UA, 0840, 0FA0, SB, X07, JANE, WD, MDM | 8-256 KB | Rare boards |
| N-in-1 | up to 512 KB | The next game each time the console is turned on |
| DPC | 10 KB | Pitfall II, with sound and graphics data fetchers |
| Supercharger | n × 8448 bytes | Loads are instant, also for games with several of them |

### Controllers

Joystick, paddles, keypad, driving controller, Booster Grip and Genesis pad.
Paddles and keypads are recognized by how the game reads the port, within the
first seconds. The others look like a joystick and must be chosen in the GUI,
as must paddles in the few games that hide them well (Canyon Bomber, Tacscan).

### Television

The lines after a vertical sync are shown from line 21 (NTSC, 228 lines) or 24
(PAL, 274 lines). A program that draws more than 287 lines per frame gets a PAL
television. NTSC, PAL or SECAM can also be chosen by the user of the crate.
Every TIA pixel is doubled horizontally: 320 × 228 or 320 × 274.

## Not bugs

- **Flicker**: with two players, games that show more objects draw them in
  alternate frames. The Phosphor Persistence filter blends the frames, as an
  old picture tube did.
- **Black lines at the left edge**: an HMOVE at the start of a line makes the
  first eight pixels black.

## Differences to Stella

Where the two differ, the model of the chip's circuit was kept. The cases are
rare and not known to matter in a game:

- a player that is resized or reset while it is drawn in double or quadruple
  size, and a missile or ball that is made wider while it is drawn
- an HMOVE in the visible part of the line, by one pixel
- a missile that is released from its player in the clocks where it starts

## Known Limitations

- ARM based cartridges (DPC+, CDF) and a few rare boards (4A50, CTY, TVBoy, ELF,
  BUS, MovieCart) are not emulated.
- No light gun, trackball, CompuMate, SaveKey, AtariVox, QuadTari, MindLink or
  KidVid.
- The flash memory of FA2 cartridges is not saved.

See `TODO.md`.

## References

- [TIA reference](../../../docs/src/references/tia.md),
  [6502 reference](../../../docs/src/references/6502.md)
- Andrew Towers, "Atari 2600 TIA Hardware Notes"
- Schematics of the TIA (television interface adaptor), Atari 1982
- Steve Wright, "Stella Programmer's Guide"
- Kevin Horton, "Mostly Inclusive Atari 2600 Mapper / Selected Hardware
  Document"
- <https://problemkaputt.de/2k6specs.htm>
- Stella, <https://stella-emu.github.io>, as the reference to compare with (no
  code from it is used)

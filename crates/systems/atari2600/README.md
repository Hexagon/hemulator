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
| TIA | `tia/` | Video (`mod.rs`, `objects.rs`), sound (`emu_core::apu::tia`), input pins (`emu_core::atari_input`, shared with the 7800), palettes |
| RIOT | `emu_core::mos_6532` | RAM, ports with direction registers, timer with interrupt flag, edge detection. Reusable |
| Television | `television.rs` | Makes pictures of the lines between vertical syncs, chooses NTSC or PAL |
| Cartridges | `cartridge/` | Banking, recognition (`detect.rs`), DPC, Supercharger, ARM based boards (`harmony.rs`, `flash.rs`, `dpc_plus.rs`, `cdf.rs`) |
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
| FA, FA2 | 12, 24-28 KB | 256 bytes of RAM. FA2 with 28 KB can keep them in flash memory (`score_flash.rs`) |
| FE | 8 KB | Activision |
| E0, E7 | 8, 8-16 KB | Parker Bros., M Network |
| F0 | 64 KB | Megaboy |
| EF, DF, BF | 64, 128, 256 KB | Also with RAM |
| 3F, 3E, 3E+ | up to 512 KB | Tigervision and extensions with RAM |
| UA, 0840, 0FA0, SB, X07, JANE, WD, MDM | 8-256 KB | Rare boards |
| N-in-1 | up to 512 KB | The next game each time the console is turned on |
| DPC | 10 KB | Pitfall II, with sound and graphics data fetchers |
| Supercharger | n × 8448 bytes | Loads are instant, also for games with several of them |
| DPC+ | 32 KB | ARM, 8 data fetchers, 3 voices |
| CDF, CDFJ, CDFJ+ | 32 KB, up to 512 KB | ARM, 32-35 data streams, fast jumps, 3 voices or samples |

The last two are the boards of modern homebrew games, with an NXP LPC2103 on
the cartridge. Its ARM7TDMI (`emu_core::cpu_arm7tdmi`) runs the game's own ARM
code, with the chip's memory map and timers. The driver that comes with the
image answers the 6507 on real boards. That part is done here in Rust
instead, as it is a program that reacts to every bus cycle; the revision is
found by the driver's identification.

The 6507 waits as long as a call of ARM code takes on the console, while the
TIA and the RIOT go on. The CPU core counts every bus cycle, and `flash.rs`
adds the wait states of the flash memory with its accelerator, which a game can
turn off. The time of the driver's own code comes from its disassembly. With
the sound interrupt on, the driver lets the 6507 write to AUDV0 20,000 times
per second during the call.

The clocks per call were compared with Stella's coarse count for its DPC+ and
CDF test images. The number of calls is the same. Stella 7.0 takes the
accelerator's lines for 128 bytes, but they have 128 bits. With that corrected,
the long calls differ by 0.3 to 5%, and most of the short ones by more, as only
this model has the reading ahead of the next line.

### Controllers

Joystick, paddles, keypad, driving controller, Booster Grip, Genesis pad, light
gun (XG-1), Trak-Ball, and the mice of the Atari ST and Amiga. Paddles and
keypads are recognized by how the game reads the port, within the first seconds,
and light guns by the code that waits for the beam. The others look like a
joystick and must be chosen in the GUI, as must paddles in the few games that
hide them well (Canyon Bomber, Tacscan).

- **Balls**: the slotted wheels turn evenly over the frame, as games miss steps
  if several come between two looks.
- **Light gun**: the sensor answers when the beam passes the spot, after a
  delay. Both differ between guns and televisions, so games subtract a value
  of their own. The model has typical values and shots can land a few pixels
  beside the pointer.

### Television

The lines after a vertical sync are shown from line 21 (NTSC, 228 lines) or 24
(PAL, 274 lines). A program that draws more than 287 lines per frame gets a PAL
television. NTSC, PAL or SECAM can also be chosen by the user of the crate.
Every TIA pixel is doubled horizontally: 320 × 228 or 320 × 274.

A frame lasts as long as its lines, so `last_frame_seconds()` differs from
`1 / frame_rate_hz()` when a program draws more or fewer lines than the
standard. Wait that long for the next frame and take the samples of that time,
or the sound falls behind the picture.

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

- A few rare boards (4A50, CTY, TVBoy, ELF, BUS, MovieCart) are not emulated.
- The time of ARM code is that of a chip with one bank of flash memory. Boards
  with 128 KB have two banks and are slightly faster.
- The light gun also sees black parts of the picture.
- No CompuMate, QuadTari, MindLink or KidVid. Of the AtariVox only the memory, which is that
  of the SaveKey.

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
- Darrell Spice Jr. et al., CDFJ and CDFJ+ driver documentation in the AtariAge
  forums
- NXP, "UM10161: LPC2101/02/03 User manual" (chapter 3 for the flash memory)
- ARM, "ARM7TDMI Technical Reference Manual" (instruction cycle timings)
- Stella, <https://stella-emu.github.io>, as the reference to compare with (no
  code from it is used)

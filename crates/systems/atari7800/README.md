# Atari 7800 Implementation

The Atari 7800 ProSystem (1986) combines a new video chip, MARIA, and 4 KB of
RAM with the sound, input and I/O chips of the Atari 2600.

## Current Status

🚧 In development. The hardware is emulated at the register level. Played so far:
Scrapyard Dog (Europe); Donkey Kong (Europe), Fatal Run (Europe) and Winter Games
(USA) have been run headless and look right. Verified with:

- **`cargo test -p emu_atari7800`**: tests of MARIA's graphics modes, zones, DMA
  time and interrupts, of the cartridge boards, the memory map and the inputs.
- **`test_roms/atari7800/test.a78`**: smoke test for display list interrupts,
  WSYNC, direct and indirect graphics, joystick and sound.

The NTSC BIOS has been tried; the PAL BIOS has not.

## Architecture

| Part | Where | Notes |
|------|-------|-------|
| CPU, 6502C | `emu_core::cpu_6502` | `CYCLE_EXACT` memory: every bus cycle goes through the bus |
| MARIA | `maria.rs` | Display lists into line buffers, pixels made in step with register writes |
| TIA sound | `emu_core::apu::tia` | Shared with the Atari 2600 |
| RIOT | `emu_core::mos_6532` | Joystick directions, console switches, timer, 128 bytes RAM |
| POKEY | `emu_core::apu::pokey` | On some cartridges |
| Bus | `bus.rs` | Memory map, INPTCTRL, and the clock: a CPU access advances all chips |
| Cartridges | `cartridge.rs` | `.a78` header and bank switching |
| Controllers | `controller.rs` | Two-button joysticks and switches |
| Debugger | `debugger.rs` | Disassembly, memory regions, registers |

### Timing

Everything is counted in MARIA's clocks (7.16 MHz, 454 per line, 263 lines or 313
for PAL). A CPU cycle takes 4 of them, or 6 when it accesses the TIA or RIOT.

MARIA starts DMA at clock 28 of each visible line, when the CPU has finished its
cycle, and fills the line buffer for the *next* line. All its reads are done at
once, as nothing else can change memory while the CPU is stopped; the CPU then
waits for the time they take:

| DMA | Clocks |
|-----|--------|
| Start and end | 16, and 6 more for the last line of a zone |
| Display list interrupt | 17 |
| Header | 8, or 10 with five bytes |
| Graphics byte | 3 |
| Character in indirect mode | 3, and 3 for each byte of graphics |

DMA that is not finished by the end of the line is cut off. The start, end and
interrupt times are those of MAME, which were adjusted to measurements.

## Memory Map

```
$0000-$001F: TIA, INPTCTRL (mirrored to $031F)
$0020-$003F: MARIA (mirrored to $033F)
$0040-$00FF: RAM, the same as $2040
$0140-$01FF: RAM, the same as $2140
$0280-$02FF: RIOT ports and timer
$0480-$04FF: RIOT RAM
$1800-$27FF: 4 KB RAM
$3000-$FFFF: Cartridge, BIOS at the end until INPTCTRL turns it off
```

## Cartridges

| Board | Layout |
|-------|--------|
| Flat, up to 52 KB | Ends at $FFFF; RAM or POKEY at $4000 |
| SuperGame | 16 KB banks at $8000, last bank at $C000; RAM (16 KB, mirrored or 32 KB banked), POKEY, or a fixed bank at $4000 |
| Activision, 128 KB | 16 KB banks at $A000, selected by the address of a write to $FF80-$FF87 |
| Absolute, 64 KB | Two 16 KB banks at $4000 |

A POKEY can also be at $0440, $0450 or $0800. Raw images without a header are
taken as flat (up to 52 KB), Absolute (64 KB) or SuperGame boards. A raw
SuperGame image has the bank before the last at $4000 until the game writes
there; from then on it is 16 KB of RAM, which Epyx's Summer Games, Winter Games
and Impossible Mission need.

Raw images run as NTSC, unless the file name has a European tag ("(Europe)",
"(E)", "(PAL)", "(EU)"): European dumps are PAL games, and broke on every other
frame at NTSC timing. A header's TV standard always wins.

## BIOS

Not needed: without one the console starts as the BIOS leaves it, with MARIA and
the cartridge turned on and INPTCTRL locked. A 4 KB (NTSC) or 16 KB (PAL) ROM can
be mounted. It checks the cartridge's signature and locks the console in 2600
mode if it is not valid, which leaves the screen blank here. The 4 KB NTSC BIOS
stops at its logo with a PAL game, so PAL games start as if there were no BIOS.

## Known Limitations

- No Atari 2600 mode
- No High Score Cart, SaveKey or expansion module
- Only joysticks; no light gun, paddles, trackball, keypad or driving controller
- No YM2151, Banksets or HALT-banked RAM boards. Of the Souper board only the ROM banks and the fixed RAM; a game that uses its other registers stops with a message
- The border at the sides of the picture, and its color (CTRL bit 3), are not shown

## References

- [Atari 7800 Software Guide](https://archive.org/details/Atari_7800_Software_Guide)
- [MAME: MARIA](https://github.com/mamedev/mame/blob/master/src/mame/atari/maria.cpp),
  [console](https://github.com/mamedev/mame/blob/master/src/mame/atari/a7800.cpp) and
  [cartridges](https://github.com/mamedev/mame/tree/master/src/devices/bus/a7800)
  (display list behavior, DMA times, memory map, inputs, boards, header, colors)

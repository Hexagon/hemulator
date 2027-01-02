# Atari 7800 Implementation

The Atari 7800 ProSystem (1986) combines a new video chip, MARIA, and 4 KB of
RAM with the sound, input and I/O chips of the Atari 2600.

## Current Status

🚧 In development. The hardware is emulated at the register level. Verified with:

- **`cargo test -p emu_atari7800`**: tests of MARIA's graphics modes, zones, DMA
  time and interrupts, of the cartridge boards, the memory map and the inputs.
- **`test_roms/atari7800/test.a78`**: smoke test for display list interrupts,
  WSYNC, direct and indirect graphics, joystick and sound.
- **The MiSTer core**: pictures and timing, see
  [below](#comparison-with-the-mister-core).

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
| Controllers | `controller.rs` | Two-button joysticks, the light gun, Trak-Ball, mice, driving controller, paddles, keypad and switches (both ports) |
| Debugger | `debugger.rs` | Disassembly, memory regions, registers |

### Timing

Everything is counted in MARIA's clocks (7.16 MHz, 454 per line, 263 lines or 313
for PAL). A CPU cycle takes 4 of them, or 6 when it accesses the TIA or RIOT. The
RIOT and a POKEY on the cartridge get the CPU's clock, so a slow cycle is one
cycle for them too, and they keep counting while the CPU is stopped.

MARIA starts DMA at clock 34 of each visible line (48 in the line where vertical
blank ends), when the CPU has finished its cycle, and fills the line buffer for the
*next* line. All its reads are done at once, as nothing else can change memory while
the CPU is stopped; the CPU then waits for the time they take:

| DMA | Clocks |
|-----|--------|
| Start and end | 16, and 6 more for the last line of a zone |
| Header | 8, or 10 with five bytes |
| Graphics byte | 3 |
| Character in indirect mode | 3, and 3 for each byte of graphics |

- **Holey DMA**: a graphics byte in a hole takes its time but draws nothing, and
  ends the object. With two bytes per character only the second one ends it.
- **Too much DMA**: MARIA stops drawing when the line buffers change places, and
  the CPU goes on a few cycles into the next line.
- **Display list interrupt**: comes 8 clocks after the end of DMA, and takes no DMA
  time of its own.

### Comparison with the MiSTer core

The numbers are measured on the [MiSTer core](https://github.com/MiSTer-devel/Atari7800_MiSTer),
whose MARIA is made from the chip's schematics, simulated with Verilator:

- **DMA**: the time is the same in 2,904 lines with random display lists, holes and
  all.
- **Overlong lines**: with random display lists that mostly take more than a line,
  all 136,800 lines are equal. The byte that MARIA reads when the time is up is drawn
  in the next line.
- **CPU**: in random programs with DMA, WSYNC, interrupts, slow cycles and the RIOT
  timer, every cycle comes at the same clock.
- **Programs**: 34 [7800basic](https://github.com/7800-devtools/7800basic) samples and
  5 homebrew games, 1 to 2 seconds each with the same random seed. 2,350 of 2,371
  pictures are equal, and in the others 1 to 3 lines differ, where the CPU changes
  a display list just as MARIA reads it.
- **Not compared**: POKEY, which did not answer in the simulation. The
  `pokey_cartridge_registers_and_tone` test now runs a 6502 program at each
  of the four supported POKEY addresses, checks RANDOM changes and measures
  the resulting tone (about 438 Hz).
- **Register reads delayed by DMA** ([#1090](https://github.com/Hexagon/hemulator/issues/1090)):
  `dma_delayed_register_read_probe` reproduces the disputed case. With the
  previous data bus value $A5 and a RIOT timer at $C8, the read returns $C3
  after five CPU-clock cycles; MSTAT returns $25 in the same setup instead of
  $A5. These results describe Hemulator, not hardware. A console measurement
  and a working MiSTer POKEY simulation are still needed before the issue
  can be closed.

## Memory Map

```
$0000-$001F: TIA, INPTCTRL (mirrored to $031F)
$0020-$003F: MARIA (mirrored to $033F)
$0040-$00FF: RAM, the same as $2040
$0140-$01FF: RAM, the same as $2140
$0280-$02FF: RIOT ports and timer
$0480-$04FF: RIOT RAM
$1000-$17FF: RAM of the High Score Cart
$1800-$27FF: 4 KB RAM
$3000-$3FFF: ROM of the High Score Cart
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

## Controllers

Both ports support the controller kinds named by the A78 header at offsets 55
and 56, or a manual override. Paddles and keypads share the TIA input circuitry
and direction line helpers with the Atari 2600, in `emu_core::atari_input`.
The four paddle capacitors charge in TIA clocks, including while MARIA holds
the CPU, and VBLANK discharges them. A keypad scans the rows through SWCHA and
reads the two analog inputs and the digital input of its own port. The SaveKey
shares the right port when it is a joystick, but not with the other devices.
The two paddles on a port are separate players. The mouse turns the first
paddle on the first port with a relative-motion controller.

## Known Limitations

- No Atari 2600 mode
- No expansion module
- The High Score Cart is only tested with a program made for it, not with the original ROM
- No YM2151, Banksets or HALT-banked RAM boards. Of the Souper board only the ROM banks and the fixed RAM; a game that uses its other registers stops with a message
- The value of a RIOT register is read after DMA if DMA delays the read. The MiSTer core returns the last byte on the bus; which one is right is not known
- The border at the sides of the picture, and its color (CTRL bit 3), are not shown

## References

- [A78 Header Specification](https://7800.8bitdev.org/index.php/A78_Header_Specification) (controller type numbers and offsets)
- [Atari 7800 Software Guide](https://archive.org/details/Atari_7800_Software_Guide)
- [MAME: MARIA](https://github.com/mamedev/mame/blob/master/src/mame/atari/maria.cpp),
  [console](https://github.com/mamedev/mame/blob/master/src/mame/atari/a7800.cpp) and
  [cartridges](https://github.com/mamedev/mame/tree/master/src/devices/bus/a7800)
  (display list behavior, memory map, inputs, boards, header, colors)
- [MiSTer core](https://github.com/MiSTer-devel/Atari7800_MiSTer) (timing of DMA, interrupts and registers)

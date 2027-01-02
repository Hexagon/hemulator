# Nintendo DS Implementation

The Nintendo DS (2004) is a handheld with two 256×192 screens, one above the
other; the lower one is a touch screen.

## Current Status

🚧 Both CPUs, the 2D and 3D engines, the cartridge and its save chip. Races of
Mario Kart DS can be played, and New Super Mario Bros. shows its intro. `emu_nds` draws both screens in a
frame with a hinge between them. Both CPUs run on the GBA's CPU core
(`emu_core::cpu_arm7tdmi`): the ARM7TDMI as it is, and the ARM946E-S with the
core's ARMv5TE instructions turned on. Save states are supported. Not there yet: sound
capture.

| Part | Where | Done |
|------|-------|------|
| ARM9 | `arm9.rs` | Memory map, CP15 (TCMs, high vectors, wait for interrupt), divider and square root, VRAM banks |
| ARM7 | `arm7.rs` | Memory map, shared work RAM as WRAMCNT gives it, HALTCNT |
| Both | `io.rs` | IME/IE/IF, DISPSTAT and VCOUNT with their interrupts, IPCSYNC and the IPC FIFOs, timers (prescalers, cascade), DMA (at once, VBlank, HBlank, cartridge), keys, a small BIOS |
| SPI bus | `spi.rs` | Touch screen, the firmware's flash memory (user and Wi-Fi settings, writes last until the console is switched off), power management registers. The bit that turns the console off stops both CPUs in the same turn: dark screens, no sound and no power light until a reset |
| Sound | `sound.rs` | 16 channels (PCM, ADPCM, square waves, noise) and the mixer at 32768 Hz; no sound capture |
| Cartridge | `card.rs` | ROMCTRL and the data port: data read ($B7) and chip ID ($B8); its DMA and interrupt |
| 3D engine | `gpu3d.rs` | Matrices and their stacks, lights, clipping, all kinds of polygons, texture formats and coordinates, depth by Z or W, alpha test, blending, toon and highlight shading, shadows, wireframes, edge marking, fog and the rear plane as a picture. No anti-aliasing |
| Display capture | `gpu.rs` | The picture of engine A or the 3D engine, mixed with one in VRAM |
| Save states | `save_state.rs` | Versioned machine snapshot, ROM fingerprint, compressed memories, both CPUs and all emulated devices; validated before replacement |
| Save chip | `backup.rs` | EEPROM, FRAM and FLASH on AUXSPI, saved to a file |
| 2D engines | `gpu2d.rs` | A line at a time, with the registers as they are at its HBlank. Display off, graphics and VRAM display; text, affine and extended backgrounds (tiles and bitmaps), the large bitmap; sprites (tiles and bitmaps, affine); extended palettes; windows; blending and brightness, also by sprites and the alpha of the 3D picture; mosaic; master brightness. No display from main memory |

BIOS calls are carried out by the code that the GBA uses too
(`emu_core::arm7_bios`), under the DS's call numbers (Halt is 6 on the DS, Div 9, Sqrt 13). The interrupt vector calls the
game's handler at the end of DTCM (ARM9) or at $0380FFFC (ARM7), and IntrWait
looks for the handler's flags just below it. WaitByLoop (3) runs as the real
loop in the small BIOS, as games time hardware with it. GetCRC16 (14) is needed
for the touch screen: games check the user settings with it, and without the
right sum they take the pen to be in a corner. The ARM7's GetPitchTable (27) and
GetVolumeTable (28) give the sound library its pitches and volumes. They are
worked out in `sound.rs`, not copied from a BIOS.

## Boot

There is no BIOS, so the cartridge starts as the BIOS leaves it:

- The ARM9 program (header words $20 offset, $24 entry, $28 RAM address, $2C
  size) and the ARM7 program ($30-$3C) are copied to RAM.
- The first $170 bytes of the header are copied to $027FFE00.
- The ARM9 starts in System mode with its stacks in DTCM ($03002F7C, IRQ
  $03003F80, Supervisor $03003FC0), high vectors, DTCM at $03000000 and ITCM
  at 0, both on.
- The ARM7 starts in System mode with its stacks at $0380FF00, IRQ $0380FFB0
  and Supervisor $0380FFDC.
- Shared work RAM is all the ARM7's (WRAMCNT 3), both screens and engines are
  on (POWCNT1 $820F) and POSTFLG is 1.
- The chip ID, the header and secure area checksums and other values that the
  BIOS and firmware leave are at $027FF800 and $027FFC00, and the user
  settings at $027FFC80.

The CPUs take turns every 64 ARM7 cycles (263 lines a frame), close enough for
their handshakes through IPCSYNC; the ARM9 gets twice the cycles of the ARM7.

## Debugger

`debugger.rs` has breakpoints, history and the Debug tab for both CPUs. All of
it is about one CPU at a time: the chosen one, or the one that a breakpoint
stopped. Between the ARM7's turns the ARM9 has main RAM and the shared
registers, so the debugger reads the ARM7's memory from there. Its reads take
nothing from the IPC FIFO or the cartridge.

A stop leaves a turn half done, and the next frame goes on from there. Without
breakpoints and traces each CPU runs in `run_cpu`.

## Speed

- `Arm7Tdmi::run_until` runs a CPU for its turn. It looks for interrupts only
  after a write to something else than RAM (`MemoryArm7::take_changed`), and a
  CPU that waits for an interrupt skips the rest of its turn.
- Main RAM and the TCMs come first in each access. Where the TCMs are is worked
  out when CP15 changes.
- Text backgrounds are drawn a tile at a time. Four threads draw the 3D picture
  when there is enough to draw.

`examples/speed.rs` measures a cartridge, and its sum over pictures, sound and
memory shows if a change that should only be faster changes anything else.

## Touch Screen

The GUI holds the pen where the mouse button is down on the lower screen
(`NdsSystem::set_pen`). The converter gives 16 steps per pixel, and the
calibration in the user settings, in RAM and in the firmware's flash memory,
says the same. The microphone input is silent.

## Saves

The save chip is not named in the header. A save file tells its kind by its
size; without one the chip reads blank until the game's first write, whose
length tells how many address bytes the chip takes (1: 512-byte EEPROM, 2:
8 or 64 KB EEPROM or FRAM, 3: FLASH).

### Save states

The version 1 JSON snapshot stores both CPUs (including the ARMv5TE status
flags, fetched instructions and frame position), RAM and TCM, the two 2D
engines, geometry and rendered 3D picture, both sets of I/O, cartridge
transfer, backup chip, SPI, RTC and audio mixer including ADPCM decoder
and queued samples. The ROM and generated BIOS are not included. The
cartridge fingerprint and a checksum detect a different game or damaged
snapshot. Memory lengths and device invariants are checked before the
running machine changes. The worker drawing the 3D picture is joined when
saving, with its result left for normal display timing; on a successful
load any old worker is joined before replacement. VRAM mappings and TCM
regions are rebuilt from their registers. Debugger settings and the
mounted save file's last-written contents stay with the running machine;
restoring different chip contents makes that file dirty.

DMA copies run synchronously in this implementation: snapshots can be
taken between HBlank transfers, with the repeating channel's advanced
addresses and pending interrupts, not inside a single synchronous copy.
The RTC retains its serial state; new clock reads follow host time as
before.

## ARM9 (ARM946E-S, 67.03 MHz)

| Address | |
|---|---|
| 0 | 32 KB ITCM, mirrored up to the size in CP15 9,1,1 |
| DTCM base | 16 KB DTCM, where CP15 9,1,0 puts it |
| $02000000 | 4 MB main RAM (shared with the ARM7), mirrored |
| $03000000 | 32 KB shared work RAM, mirrored (all the ARM9's at power on) |
| $04000000 | I/O; engine B's registers at $04001000 |
| $05000000 | 2 KB palettes (engine B's at $05000400) |
| $06000000 | VRAM banks, where VRAMCNT puts them |
| $07000000 | 2 KB OAM (engine B's at $07000400) |
| $FFFF0000 | BIOS: exception vectors only |

CP15 has the ID, cache type and TCM size registers, the control register (high
vectors, TCMs on and off), the TCM regions, and wait for interrupt. Caches, the
write buffer and the protection unit are not emulated.

## ARM7 (ARM7TDMI, 33.51 MHz)

| Address | |
|---|---|
| $02000000 | 4 MB main RAM (shared with the ARM9), mirrored |
| $03000000 | Shared work RAM as WRAMCNT gives it, else ARM7 work RAM |
| $03800000 | 64 KB ARM7 work RAM, mirrored |
| 0 | BIOS: exception vectors only |
| $04000000 | I/O |

The ARM7 runs 560,190 cycles a frame (59.8261 Hz).

## Picture

| Part | Size (pixels) |
|------|---------------|
| Frame | 288 × 472 |
| Each screen | 256 × 192, 16 pixels from the sides |
| Between the screens | 64 rows: hinge, speaker holes, power and charge lights |

Without a cartridge the screens are dark. Which engine is on which screen is
POWCNT1 bit 15 (engine A on top after boot).

## 3D geometry

The relative vertex command (VTX_DIFF) adds signed 10-bit deltas directly to
the stored vertex coordinates in 1/4096 units. Unit tests check the extreme
signed values, single-unit differences, FIFO and direct command input, and
pixel-identical rendering with equivalent absolute vertices. The character
model corruption reported in [#1377](https://github.com/Hexagon/hemulator/issues/1377)
still needs to be retested with the game; the tests use synthetic geometry.

## References

- [GBATEK: Nintendo DS](https://problemkaputt.de/gbatek.htm) (memory map, I/O, CP15, VRAM, 2D engines, cartridge header, BIOS calls)

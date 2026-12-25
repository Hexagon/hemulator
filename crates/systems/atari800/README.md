# Atari 400/800, XL and XE Implementation

The Atari 8-bit computers (1979-1992) in four configurations: 400/800 with
48 KB, 800XL with 64 KB, 130XE with 128 KB, and an XE with 320 KB. NTSC and PAL.

## Current Status

🚧 In development. It has not been checked with commercial games. Verified with:

- **Acid800 1.2**: all 57 tests that a 6502 can run pass on the XL and XE, NTSC
  and PAL (CPU, ANTIC, GTIA, POKEY, PIA, memory banks; most of them exact to the
  cycle). The 800 passes 56: the other one tests the memory banks, which it does
  not have. Runs in `cargo test` as `acid800_passes`.
- **AcidOS 1.2**: the tests of the built-in OS pass (mathematics and CIO).
- **`test_roms/atari800`**: the same program as `.xex`, disk and tape. Its nine
  checks pass on all models that can do them, with the disk both at once and
  over the serial bus. The picture (all kinds of graphics modes, display list
  interrupts, players and priorities) is the same as in the atari800
  emulator 5.0, pixel by pixel, on the 800, 800XL and 130XE.
- **Programs made with cc65** for the `atari` and `atarixl` targets.
- **The chips**: ANTIC, GTIA, POKEY and CPU are those of the
  [Atari 5200](../atari5200/README.md), where all 47 tests of Acid5200 pass.
- Save states continue exactly, also in the middle of a transfer from a disk.

## Architecture

| Part | Where | Notes |
|------|-------|-------|
| CPU, 6502C | `emu_core::cpu_6502` | Every bus cycle goes through the bus |
| ANTIC, GTIA | `emu_core::atari8` | Shared with the 5200 |
| Clock and bus arbitration | `emu_core::atari8::machine` | Shared with the 5200. `Computer` in `bus.rs` implements its trait `Board` |
| POKEY | `emu_core::apu::pokey` | With serial input for disks and tapes |
| PIA | `emu_core::mos_6520` | Joysticks, port B, motor and command line |
| Memory | `bus.rs` | Memory map, extended memory, ROMs, inputs |
| Cartridges | `cartridge.rs` | 24 boards |
| Serial bus | `serial.rs` | Four disk drives and the cassette recorder |
| Disks, tapes | `disk.rs`, `tape.rs` | `.atr`, `.xfd`, `.cas` |
| Programs | `program.rs` | Loader for the binary format of DOS |
| Keyboard | `keyboard.rs` | USB HID usages to scan codes |
| System | `system.rs` | Options, mounts, fast disk, starting media, save states |

## Memory Map

```
$0000-$BFFF: RAM; $4000-$7FFF can show extended memory (XE),
             $5000-$57FF the self test (XL, XE)
$8000-$BFFF: Cartridge, and BASIC at $A000
$C000-$CFFF: OS or RAM (XL, XE)
$D000-$D0FF: GTIA
$D200-$D2FF: POKEY
$D300-$D3FF: PIA
$D400-$D4FF: ANTIC
$D500-$D5FF: Bank switching of the cartridge
$D800-$FFFF: OS or RAM
```

Port B of the PIA switches it on the XL and XE, see `bus.rs`. The 320 KB of the XE are
banked like the Rambo expansion: bits 2, 3, 5 and 6.

## Disks

Drives work at the level of their commands (`R`, `W`, `P`, `S`, `!`, `"`, `N`, `O`), with
the bytes on the serial line at 19200 bits per second. Code with its own serial
routines therefore works.

With **Fast disk drives**, on by default, a call to the OS routine at `$E459`
(SIOV) for a disk drive is done at once: the request is read from the device
control block at `$0300`, and the CPU returns from the routine. This happens only
while the OS ROM is visible.

## Tapes

`.cas` files are turned into the level changes of the data line, which POKEY
receives while the motor runs. To start one, Start is held until the OS beeps,
and then Return is pressed.

## Programs

The loader waits until the OS wants to start from drive 1, takes the place
of that disk and copies the segments into memory. `INITAD` ($2E2) is called after
each segment that sets it, `RUNAD` ($2E0) at the end. The return address is `$0100`.

## Built-in ROMs

Avery Lee's free AltirraOS for the 800 and the XL, and Altirra BASIC (see
`assets/README.md`). Original ROMs can be mounted: 10 KB for the 400/800,
16 KB for the XL and XE, 8 KB for BASIC. They have not been tried.

## Known Limitations

See `TODO.md`:

- Protected disks (`.atx`), high-speed drives, printer, and recording on tape
- Turbo tapes with pulse width chunks (`pwm*`)
- Light pen, and the noise on the bus that some programs read
- Artifact colors are estimated, and off by default

## References

- [Acid800 test suite](https://www.virtualdub.org/altirra.html)
- [Altirra Hardware Reference Manual](https://www.virtualdub.org/altirra.html) -
  chips, serial bus, port B, cartridges
- [Atari Operating System User's Manual and Hardware Manual](https://archive.org/details/AtariOperatingSystemUsersManual),
  Atari, 1982 - device control block, boot, programs
- [De Re Atari](https://www.atariarchives.org/dere/) - OS and graphics
- [cart.txt of the atari800 emulator](https://github.com/atari800/atari800/blob/master/DOC/cart.txt) -
  types of `CART` images
- [Format of CAS images](https://a8cas.sourceforge.net/format-cas.html)

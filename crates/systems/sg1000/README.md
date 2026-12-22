# SG-1000 and SC-3000 Emulator

Emulates the Sega SG-1000 console (1983) and the SC-3000 home computer, which is the same
hardware with a keyboard, a cassette port and more RAM. `Model` selects the machine.

## Current Status

| Component | Status |
|-----------|--------|
| Z80 (`emu_core::cpu_z80`) | Complete: passes the SingleStepTests suite and zexdoc |
| TMS9918A / TMS9929A (`emu_core::tms9918a`) | All modes, sprites with the 4-per-line limit, 262 or 313 lines; drawn per line |
| SN76489AN (`emu_core::apu::sn76489`, `Discrete` variant) | Complete |
| Joysticks and PAUSE (NMI) | Complete |
| 8255 PPI (`emu_core::ppi_8255`) and keyboard | Complete; keys that ghost on the real matrix do not |
| Cassette (`emu_core::cassette`) | Loading and recording |
| Cartridges | See below |
| Save states | Complete. Tapes stay in the recorder, like other media |

### Cartridges

There is no header that describes a cartridge, so `cartridge.rs` derives the hardware from the
size of the ROM and the addresses its program uses:

| Kind | Hardware |
|------|----------|
| `Standard` | Up to 48 KB ROM. RAM at $8000-$BFFF if the ROM leaves it free |
| `Ram32K` | SC-3000: 32 KB ROM and 32 KB RAM instead of the work RAM (BASIC Level IIIB) |
| `RamAt2000` | 8 KB RAM at $2000-$3FFF (MSX games on the Taiwanese adapter) |
| `Banked` | More than 48 KB: three 16 KB slots selected at $FFFD-$FFFF |
| `GraphicBoard` | Terebi Oekaki with its pen tablet |

Programs whose variables do not fit in the 1 KB of the console, or are laid out for an MSX at
$E000, get 8 KB work RAM.

### Known limitations

- The pen of the graphic board is available as `Sg1000System::set_pen` but not in the frontend
- No SF-7000 disk station, printer or multi-game cartridges with their own bank registers
- The frontend always selects NTSC; `Sg1000System::set_timing` supports PAL

## Hardware

- **CPU**: Z80A at 3.579545 MHz, 228 cycles per line
- **Video**: TMS9918A, 256×192, 16 KB video RAM. Its interrupt is wired to /INT
- **Sound**: SN76489AN, three tones and noise
- **RAM**: 1 KB (SG-1000) or 2 KB (SC-3000)

### Memory map

```
$0000-$BFFF  Cartridge
$C000-$FFFF  Work RAM, repeated (a cartridge can replace it)
```

### I/O ports

SG-1000:

```
$40-$7F  SN76489AN (write)
$80-$BF  VDP: even = data, odd = control/status
$C0-$FF  Joysticks: even = port A, odd = port B (read)
```

The SC-3000 enables each chip with one address line that must be low, so a port can reach
several chips: A7 the SN76489AN ($7F), A6 the VDP ($BE-$BF) and A5 the PPI ($DC-$DF).

| Bit | Port A ($DC) | Port B ($DD) |
|-----|--------------|--------------|
| 0 | Joystick 1 up | Joystick 2 left |
| 1 | Joystick 1 down | Joystick 2 right |
| 2 | Joystick 1 left | Joystick 2 left button |
| 3 | Joystick 1 right | Joystick 2 right button |
| 4 | Joystick 1 left button | /CONT from the cartridge slot |
| 5 | Joystick 1 right button | FAULT from the printer |
| 6 | Joystick 2 up | BUSY from the printer |
| 7 | Joystick 2 down | Signal from the tape |

All are active low. On the SC-3000, port C ($DE) bits 0-2 select the keyboard row that bits 0-11
show; the joysticks are row 7. Port C bit 4 is the signal to the tape.

## Tapes

The computer cannot start or stop the recorder. `tape.rs` lets it follow the program: the tape
moves while the program polls the port as fast as a loader does, and a recording is stored when
the program has stopped writing for 1.5 seconds. WAV (8 or 16 bit PCM) and `.bit` files can be
loaded; recordings are saved as WAV.

## Testing

`cargo test -p emu_sg1000` runs unit tests and the test ROM in `test_roms/sg1000`. The Z80 can
be checked with the external SingleStepTests suite, see `crates/core/tests/z80_single_step.rs`.

Checked by hand against MAME 0.264 with the same input in both: about 100 homebrew games,
Monaco GP and Choplifter (picture, and sound for Monaco GP), and BASIC Level III with typing,
`SAVE` and `LOAD`.

## References

- [SG-1000 development at SMS Power!](https://www.smspower.org/Development/SG1000): ports, memory
  map, keyboard, tape format and graphic board
- [SN76489 notes](https://www.smspower.org/Development/SN76489)
- Charles MacDonald, *Sega SC-3000H hardware notes* (2004)
- [TMS9918A data manual](http://www.vdp-tester.com/TMS9918A_and_TMS9928A_Data_Manual.pdf)

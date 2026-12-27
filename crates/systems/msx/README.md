# MSX and MSX2 Emulator

Emulates a computer of each of the first two generations of the MSX standard (1983 and 1985).
`Model` selects the machine. They are not copies of one manufacturer's model but have what the
standard asks for, with the most common sizes of memory.

## Current Status

| Component | Status |
|-----------|--------|
| Z80A (`emu_core::cpu_z80`) | Complete, with the wait state that the MSX inserts into each opcode fetch |
| TMS9918A / TMS9929A (`emu_core::tms9918a`) | All modes, drawn per line, with border |
| V9938 (`emu_core::v9938`) | All modes, sprite modes 1 and 2, all commands with their timing, line interrupt, scrolling, interlace, 192 and 212 lines, 50 and 60 Hz |
| AY-3-8910 / YM2149 (`emu_core::apu::ay_3_8910`) | Complete, incl. the I/O ports |
| Konami SCC and SCC-I (`emu_core::apu::scc`) | Complete, incl. the test register |
| 8255 PPI, key click, keyboard | Complete; no ghost keys |
| RP5C01 clock (`emu_core::rtc_rp5c01`), MSX2 | Complete; its memory is the mount point `ClockRam` |
| Joysticks | Two with two triggers |
| Cartridges | Two slots, 19 mappers, battery RAM on disk, Sound Cartridge |
| Cassette | Loads and saves WAV and CAS files (`emu_core::cassette`), starts the first program of a CAS file by itself |
| Disk (`emu_core::wd2793`, `emu_core::floppy`) | Two drives for sector images, all commands of the controller, National and Philips wiring |
| BIOS | [C-BIOS and zerobas](assets/README.md) built in, or a real one |
| Save states | Complete |
| MSX-MUSIC (`emu_core::apu::ym2413`) | FM-PAC with save RAM, built in or from a file; the ROM of a machine with MSX-MUSIC |
| Mouse (`src/mouse.rs`) | In either joystick port |
| Printer (`emu_core::printer`) | Text; no graphics, and code page 437 instead of the MSX characters |

### Known limitations

- Save RAM is only recognized on ASCII mappers, and its size is not known: choose the mapper with save RAM if a game does not find its save
- The MSX2 needs the BIOS of a real machine for BASIC. The BASIC that is built into the MSX,
  zerobas, is young: some programs need a real one
- The tape is not heard
- Disk images hold sectors only, so copy protection with unusual tracks does not work
- Disk interfaces with the TC8566AF, such as those of the MSX2+, and hard disks are not emulated
- The Philips wiring has only been tried with a test, as the free disk ROMs use the other one
- The V9938 reads its mode, blanking and sprites once per line, so changes to these in the middle of a line show from the next one
- The light pen, mouse and digitizer inputs of the V9938 are not connected

## Machines

| | MSX | MSX2 |
|---|---|---|
| CPU | Z80A, 3.579545 MHz | the same |
| Video | TMS9918A, 16 KB | V9938, 128 KB |
| Sound | AY-3-8910 | YM2149 |
| RAM | 64 KB in slot 3 | 512 KB with a mapper in slot 3-2 |
| BIOS | Slot 0 | Slot 0, sub ROM in slot 3-0 |
| Cartridges | Slots 1 and 2 | the same |

### I/O ports

```
$90-$91  Printer: strobe and busy, data
$98-$9B  VDP
$A0-$A2  PSG: register, write, read
$A8-$AB  PPI: slots, keyboard, cassette and key click
$B4-$B5  MSX2: clock
$FC-$FF  MSX2: bank of the RAM in each page
```

The secondary slot register of slot 3 is at $FFFF on the MSX2, and on the MSX with zerobas or disk
drives. Slot 3 of that one has the RAM in 3-0 and the second ROM of zerobas in 3-2. The disk
interface is in 3-1 of both.

## Cartridges

A cartridge does not say what mapper it has. `Mapper::detect` counts the writes to the bank
registers of each kind that the program contains, which tells the ones without extra hardware
apart. The others have to be chosen; there is no list of games.

A cartridge that was detected as `Ascii8` or `Ascii16` can still have a battery. Its RAM
is in the banks beyond the ROM, where a cartridge without RAM shows the ROM again. When the
program writes a byte there that differs from what it reads, the bank becomes RAM that starts
as a copy of the ROM. A program that never does this sees no difference.

| Mapper | Banks | Extra |
|--------|-------|-------|
| `Plain`, `PlainBasic` | None, up to 64 KB | |
| `Simple8`, `Simple16` | 8 or 16 KB, homebrew | |
| `Konami`, `KonamiScc`, `KonamiDac` | 8 KB | SCC, or a D/A converter |
| `Ascii8`, `Ascii8Sram2`/`8`/`32` | 8 KB | 2, 8 or 32 KB battery RAM |
| `Ascii16`, `Ascii16Sram2`/`8` | 16 KB | 2 or 8 KB battery RAM |
| `GameMaster2` | 8 KB | 8 KB battery RAM |
| `RType`, `CrossBlaim`, `HarryFox` | 16 KB, one board each | |
| `Synthesizer` | None | D/A converter |
| `SoundCartridge` | 128 KB RAM | SCC-I |

## Cassette

The motor line of the PPI moves the tape, and what the program writes while it runs is added to
the end of it, so there are no buttons. The tape starts over at its end, and a reset rewinds it.

CAS files hold the bytes and not the signal. They are played at 2400 baud, and recordings in them
are decoded. When the first file on the tape is one that BASIC can load, `src/autostart.rs` types
`CLOAD` and `RUN`, `BLOAD"CAS:",R` or `RUN"CAS:"`.

## MSX-MUSIC

The FM-PAC is a cartridge (`Mapper::FmPac`) with the YM2413, 64 KB ROM and 8 KB RAM with a battery.
The built-in ROM is that of C-BIOS. A program connects the ports 7Ch and 7Dh with bit 0 of 7FF6h;
the ROM of a built-in MSX-MUSIC has them connected always.

The YM2413 calculates each sample from the same tables as the YM2612 of the Mega Drive
(`emu_core::apu::yamaha_fm`). Checked against recordings of openMSX 19.1: pure tones are the same,
and so are envelopes of a carrier, apart from the ends of some releases. The drums and some
instruments of the ROM sound different there; the settings here are those of
Nuked-OPLL, which come from a photo of the chip. It has not been compared with a real chip or sample by sample with another emulator.

## Disks

The drives are connected when the first disk is inserted, since they take memory from BASIC. The
disk ROM is that of the BIOS in use; the user can mount another one. `src/disk.rs` lists where the
registers are in the two wirings, and finds which one a ROM uses from the addresses in it.

The WD2793 is emulated byte by byte. `emu_core::floppy::track` makes the track with its marks,
addresses and checksums from the sectors of the image, and finds the sectors again after a program
has written or formatted it.

## Testing

`cargo test -p emu_msx` runs the unit tests, the test ROM in `test_roms/msx` on both machines, and saves
a BASIC program on a tape and a disk to load it in another machine.

Checked by hand against openMSX 19.1 with the same C-BIOS in both (0.29a, the cartridges also with
0.36):

- 120 random V9938 screens (all modes, sprites and commands): the same picture and video RAM
- The time that commands and interrupts take: within 0.5 %. Where the V9938 measurements that
  openMSX published after 19.1 differ, this emulator follows those
- 105 homebrew ROMs with all common mappers: the same picture, but for random numbers and
  animation phase
- Tapes and disks: what is saved here loads there
- Sound of the PSG and SCC: the same notes, levels and spectrum

Known differences: the phase of the even/odd field flag, S#8 and S#9 after commands other than
SRCH, and the low bits of S#0 while no fifth sprite is found.

## References

- [openMSX](https://openmsx.org/): reference for comparisons, and its documents on
  [VDP command timing](https://github.com/openMSX/openMSX/tree/master/doc/internal)
- [MSX Assembly Page](https://map.grauw.nl/resources/): I/O ports, slots, V9938 and SCC documents
- *V9938 MSX-VIDEO Technical Data Book*, ASCII/Yamaha 1985
- *MSX2 Technical Handbook*, ASCII 1987
- [TMS9918A data manual](https://map.grauw.nl/resources/video/texasinstruments_tms9918.pdf)
- [C-BIOS](https://cbios.github.io/) and [zerobas](https://github.com/andete/zerobas)
- Western Digital *WD279X-02 Floppy Disk Formatter/Controller Family* data sheet
- *MSX Technical Data Book*, ASCII 1984: the signal on the tape

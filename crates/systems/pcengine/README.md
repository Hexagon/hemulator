# PC Engine / TurboGrafx-16 Implementation

The PC Engine (1987, NEC and Hudson Soft) was sold as the TurboGrafx-16 in America.
It has an 8-bit processor and a 16-bit video controller. The SuperGrafx (1989) has two
video controllers and four times the RAM.

## Current Status

🚧 In development. All chips of the consoles are emulated, dot by dot and cycle by
cycle. **Only two commercial games have been tried yet**, both HuCards.
Verified with:

- **`cargo test -p emu_pcengine`**: tests of the video controller (background, sprites,
  scrolling, interrupts, DMA, time for the program), the color encoder, the SuperGrafx,
  the cards, the pads, the mouse, backup memory, the Memory Base 128, save states and
  options.
- **`test_roms/pcengine/test.pce`**: smoke test for picture, raster interrupt, sprites,
  pad and sound.
- **SingleStepTests** for the processor, see [HuC6280](https://hemulator.56k.guru/references/huc6280/).
- **Comparison with Mednafen 1.29**: our test ROM, four public test programs for
  backgrounds and sprites, and random scenes: 22 on the PC Engine with all three dot
  clocks, and 20 on the SuperGrafx. The pictures were equal in every pixel, except that
  only the look was compared in three of the public programs. The time of accesses to the
  video chips and of the vertical blank interrupt was the same, and so were frequencies,
  volumes, noise and modulation of the sound.
- **32 examples of the HuC compiler**, five of them for the SuperGrafx, and nine other
  public programs. Those for the PC Engine looked like in Mednafen, except for one
  example that goes wrong there too, and four that measure times and give other numbers.
- **A commercial game with 2.5 MB**: its banks, two players, six buttons and save states
  work.
- **Another commercial game**, also against Mednafen: its intro and title were equal in every
  pixel in 170 samples from two minutes, after matching frames up to 12 apart, except the
  last line of the picture, which Mednafen leaves black. The sound was about 1.2 dB
  quieter, much the same over the whole spectrum. Pad and save states work.
- **The CD-ROM unit**: `test_roms/pcengine/cd` is our own disc and a stand-in for the
  system card, both written from scratch. It starts from the disc, plays CD audio, and has
  the drive load a sample that it plays. The unit tests go through all commands of the drive.
- **scsitest and okitest** from the examples of HuC, by John Brandwood, whose comments say
  what consoles do. All 16 tests of the drive run through, and the flags of the sampled
  sound were as in Mednafen, except where Mednafen differs from the notes (17-bit length,
  delay of the flag for playing).
- **Our own test program** for addresses, flags, the Arcade Card and the fader, also run in
  Mednafen. The volumes of CD and sampled sound are set after it.
- **hwdetect** from HuC, by John Brandwood: it finds the multitap with five pads, pads with
  six buttons, the mouse with its movement and buttons, and the Memory Base 128. With his
  library for it, a test of ours wrote 1 KB there and read it back.
- **Composite colors**: 510 of the 512 are equal to the palette of
  [TG16_Palette](https://github.com/Kitrinx/TG16_Palette), and the other two differ by one
  step of brightness.
- **No system card and no commercial disc have been tried yet**, nor a game that uses the
  mouse or the Memory Base 128.
- **The latch test of pcengine_testroms**: scrolling and turning the background off take
  effect within the range of dots that its author measured on a console.

Differences to Mednafen that were left, since our sources say otherwise or nothing:

| | Here | Mednafen |
|---|---|---|
| Raster interrupt | 14 dots before the end of the picture | About 10 dots later |
| Interrupt after the copy of the sprite table | After 256 words of 4 dots | About 12 dots later |
| Time for the program while the picture is drawn | Depends on the memory speed in MWR | Always as with the fastest |
| Cards with 768 KB, pages $60-$7F | The second ROM is repeated | Other layout |

## Architecture

| Part | Where | Notes |
|------|-------|-------|
| Processor, timer, interrupts | `emu_core::cpu_huc6280` | Every cycle is a call to the bus |
| Sound | `emu_core::apu::huc6280_psg` | Six channels; the SuperGrafx has the revision HuC6280A |
| Bus | `bus.rs` | Memory map, and the clock: every cycle advances all chips |
| HuC6270, video controller (VDC) | `emu_core::huc6270` | One dot at a time |
| HuC6260, color encoder (VCE) | `emu_core::huc6260` | Colors, dot clock, lines and fields, and the picture that is shown |
| HuC6202, priority controller (VPC) | `emu_core::huc6202` | SuperGrafx: mixes the dots of two VDCs |
| Cards | `card.rs` | ROM layouts, the banks of Street Fighter II', and the RAM of Populous |
| Backup memory | `backup.rs` | 2 KB, as in the CD-ROM units and the Tennokoe 2 |
| CD-ROM unit | `cd/mod.rs` | Registers, interrupts, fader, mixing and RAM |
| Its drive | `cd/drive.rs` | Commands and phases of the SCSI bus, CD audio. Reads images with `emu_core::optical` |
| Sampled sound | `cd/adpcm.rs` | 64 KB RAM around an `emu_core::apu::Msm5205` |
| Arcade Card | `cd/arcade.rs` | 2 MB RAM behind four ports |
| Pads | `pad.rs` | Two, three or six buttons, multitap |
| Mouse | `mouse.rs` | In the place of the first or second pad |
| Memory Base 128 | `memory_base.rs` | 128 KB behind the pad port, one bit at a time |
| Debugger | `debugger.rs` | Disassembly, memory regions, registers |

### Timing

Everything is counted in master clocks of 21.48 MHz, 1365 per line. A cycle of the
processor takes 3 of them, or 12 in the slow mode. A dot takes 4, 3 or 2.

- A field has 262 or 263 lines, always without interlace.
- An access to the VDC or VCE takes one cycle more. Each access to the video memory also
  waits for the last one to end, which depends on what the VDC reads at the time.
- With the memory speed 0 in register MWR, the program gets every other dot during the
  picture, with 1 and 2 one in eight, and with 3 none.
- Between the pictures the sprites of the next line are read, 4 to 16 dots for each 16
  dots of width. Those that are not ready when the picture begins are not seen.
- The scroll registers are read 24 (vertical) and 23 dots (horizontal) before the
  picture, and the next line begins 14 dots before its end. That is also when the
  raster interrupt comes.
- The vertical blank interrupt comes where the picture would begin on the first line
  after it.
- The sprite table is copied at the vertical blank, 4 dots for each word.

### Picture

The VDC decides how large the picture is. 224 lines with 256, 336 or 512 dots are always
shown, depending on the dot clock, and more if the VDC draws more than that.

The VCE has no RGB output: a table turns each color into brightness and two color
differences of 5 bits each. The option Colors shows them as a television does, or the
plain RGB values that programs choose.

## Pad Port

The port has two lines out (SEL and CLR) and four in. Everything shares them:

- **Pads**: SEL chooses directions or buttons. The multitap goes to the next pad when SEL
  rises, and to the first with CLR.
- **Mouse**: gives its movement as four nibbles in the place of the directions, one for
  each CLR. The count begins again after a pause of about 0.55 ms.
- **Memory Base 128**: sits between the console and the pads, and takes a bit from SEL at
  each rise of CLR. The byte $A8, which no game sends by reading pads, wakes it. After a
  command to read or write, with address and length, it lets the pads through again.

## Memory Map

```
Pages $00-$7F: HuCard or system card
      $40-$43: Ports of the Arcade Card, with a system card in the slot
      $68-$7F: 192 KB RAM of the Super CD-ROM², with a system card in the slot
Pages $80-$87: 64 KB RAM of the CD-ROM unit
Page  $F7:     Backup memory, 2 KB
Pages $F8-$FB: 8 KB RAM four times (SuperGrafx: 32 KB)
Page  $FF:     $0000 VDC, $0400 VCE, $0800 PSG, $0C00 timer, $1000 pads,
               $1400 interrupt controller, $1800 CD-ROM unit, $1A00 Arcade Card
SuperGrafx:    $0000 first VDC, $0008 VPC, $0010 second VDC
```

## HuCards

| Size | Layout |
|------|--------|
| 384 KB | 256 KB in pages $00-$3F, 128 KB in $40-$7F, both repeated |
| 512 KB | Pages $40-$7F have the second half, repeated |
| 768 KB | 512 KB in pages $00-$3F, 256 KB in $40-$7F, repeated |
| 2 MB, 2.5 MB | Pages $40-$7F have one of the banks of 512 KB after the first one, selected by a write to $1FF0-$1FF3 |
| Others | Repeated from the next power of two |

- A header of 512 bytes is skipped.
- Cards for the TurboGrafx-16 have their data lines in the opposite order. An image that
  is still in that order is recognized by its reset vector and turned around.
- Populous is recognized by its name in the ROM, and gets 32 KB of RAM with a battery.

## CD-ROM²

The unit is connected when a system card or a disc is mounted. A HuCard takes the slot
from the system card, and can use the unit.

- **System card**: a dump is needed, as the mount point `bios`. All versions work the same
  way, since they only hold a program. Version 3 is needed for Super CD-ROM² games.
- **Discs**: CUE sheets with BIN, ISO or WAV files (16 bits, stereo, 44.1 kHz), a CHD file, or a
  single image of the data track. A disc is recognized by the name of the console in the second
  sector of its data track, or by a track with sound before the data.
- **Time**: sectors come 75 times a second, and the drive reads four ahead. A sector close
  ahead of the head comes when it has turned there. Everything else takes 0.2 to 0.8
  seconds by distance, which is an estimate.
- **Handshake**: the drive answers at once when the program acknowledges a byte.
- **Interrupts** follow the state of the drive and of the sampled sound. Reading the flags
  does not clear them.
- **Fader**: 6 or 2.5 seconds to silence.
- **Backup memory** is always there with the unit.

## Machine Options

| Option | Values |
|--------|--------|
| Console | Automatic, PC Engine or SuperGrafx. Automatic is the SuperGrafx for files with the extension `.sgx`; nothing inside a card tells |
| Region | America or Japan. Only a bit of the pad port differs, which some American games check |
| Pads | 2, 3 or 6 buttons, for all pads. The third button is Select or Run, as with the switch on the Avenue Pad 3 |
| Turbo for button I, II | Off, slow (8 reads of the pad for a shot) or fast (4), as with the switches of the Turbo Pad, for all pads |
| Multitap | On for games with more than one player. Off, all ports read the first pad |
| Mouse | None, or in the place of the first or second pad. Not remembered for the next game |
| Backup memory | Some games save there. It is new and formatted for each game |
| Memory Base 128 | Off or on. Its contents are not in save states, since all games share them |
| Colors | RGB or composite |
| CD-ROM² memory | Arcade Card (256 KB + 2 MB), Super CD-ROM² (256 KB) or CD-ROM² (64 KB) |

## Known Limitations

- CD-ROM²: no system card and no commercial disc tried, times of seeking are estimated, no
  subchannels with text and pictures (CD+G), and
  the Games Express card, which should work as a system card, has not been tried
- Composite output: only its colors, not the blur between dots
- The same kind of pad in all five places, and one mouse at a time

## References

- HuC6270 CMOS Video Display Controller Manual, HuC6260 Video Color Encoder Manual, and
  HuC6280 manuals (Hudson Soft)
- [MAME](https://github.com/mamedev/mame): [HuC6270](https://github.com/mamedev/mame/blob/master/src/devices/video/huc6270.cpp),
  [HuC6260](https://github.com/mamedev/mame/blob/master/src/devices/video/huc6260.cpp),
  [HuC6202](https://github.com/mamedev/mame/blob/master/src/devices/video/huc6202.cpp) and the
  [cards](https://github.com/mamedev/mame/tree/master/src/devices/bus/pce) (phases, times of the interrupts, rules of the SuperGrafx, card layouts)
- [pcengine_testroms](https://github.com/rgalland/pcengine_testroms) (when the scroll registers are read, measured on a console)
- [HuC](https://github.com/pce-devel/huc), examples of John Brandwood ("elmer"): test
  programs for the CD-ROM unit and notes on its sampled sound and the Arcade Card
- MAME: [CD-ROM unit](https://github.com/mamedev/mame/blob/master/src/mame/nec/pce_cd.cpp) and
  [Arcade Card](https://github.com/mamedev/mame/blob/master/src/devices/bus/pce/pce_acard.cpp) (commands of the drive, registers)
- Pad port: MAME ([mouse](https://github.com/mamedev/mame/blob/master/src/devices/bus/pce_ctrl/mouse.cpp)),
  [notes on the Memory Base 128](https://github.com/BlockoS/mb128) of Vincent Cruz, and the
  library and hwdetect of John Brandwood in HuC
- [TG16_Palette](https://github.com/Kitrinx/TG16_Palette) of Jamie Blanks (MIT): how a
  television decodes the composite output
- [SingleStepTests huc6280](https://github.com/SingleStepTests/huc6280)
- [Mednafen](https://mednafen.github.io/) (run for comparison only)

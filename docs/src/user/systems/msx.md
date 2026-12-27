---
title: "MSX and MSX2"
seo_title: "MSX and MSX2 Emulator: Cartridges and BIOS | Hemulator"
description: "MSX and MSX2 in Hemulator: cartridges and mappers, tapes, disks, MSX-MUSIC, mouse, the built-in BIOS and BASIC, keyboard and known limitations."
parent: "Supported Systems"
nav_order: 17
---

# MSX and MSX2

**Status**: ✅ Functional

A computer of each of the first two MSX generations. The MSX has a TMS9918A, an AY-3-8910 and 64 KB RAM; the MSX2 a V9938 with 128 KB video RAM, 512 KB RAM and a clock.

## Files

`.rom`, `.bin`, `.mx1` and `.mx2`. Cartridges start an MSX2, which runs those for both generations, except `.mx1` files, which start an MSX. So do tapes in `.cas` files and disks in `.dsk` files. You can also pick the machine with **File > New Project** and mount a cartridge in it, or start with `--system msx` or `--system msx2`.

## BIOS

None is needed. The free [C-BIOS](https://cbios.github.io/) is built in and runs cartridges. Without a cartridge the MSX starts [zerobas](https://github.com/andete/zerobas), a free BASIC that is young, so not all programs run in it. Its prompt is `ZB` instead of `Ok`. Choose between them under **View → Machine → Built-in BIOS**. For BASIC on the MSX2, for cartridges written in BASIC, and for programs that zerobas does not run, mount the 32 KB BIOS of a real machine under **Mount Points > BIOS and BASIC**, and for an MSX2 also its 16 KB sub ROM.

## Tape

Open a `.cas` file, and its first program is loaded and started by itself, at the speed of a real tape. Or mount a `.cas` or `.wav` file under **Mount Points > Cassette tape**, or create a blank tape with **New...**. The tape runs while a program loads or saves, so there are no buttons to press.

- In BASIC: `CSAVE "NAME"` and `CLOAD`, `RUN"CAS:"` for programs saved as text, and `BLOAD"CAS:",R` for machine code. The tape starts over at its end, so a program is found wherever the tape is.
- What you save is added to the end of the file.

## Disks

Open a `.dsk` file, or mount it under **Mount Points > Disk in drive A** or **B**. Images of 360 and 720 KB work. The machine starts from the first disk; after that you can change disks while a program runs. **New...** makes an empty, formatted disk. What is written is saved in the file.

- In BASIC, press Enter when it asks for the date. Then use `FILES`, `RUN "NAME.BAS"`, `SAVE "NAME.BAS"` and `CALL FORMAT`.
- Disks that start by themselves, such as games and MSX-DOS 1, do so on both the MSX and the MSX2.
- **View → Machine → Disk drives** connects one, two or no drives. A few programs need the memory that a drive takes.
- The disk ROM is built in. With **Mount Points > Disk ROM** you can use that of a real interface with 16 KB that has a WD2793.

## Cartridges

Up to 4 MB. The mapper is found from the contents. If a game does not start, choose another one under **View → Machine → Mapper**: No mapper, Konami, Konami SCC, ASCII 8 KB and 16 KB (also with save RAM), Game Master 2, R-Type and others. Games that save to a cartridge with an ASCII mapper are recognized when they do so, and the saves are kept on disk. If a game does not find its save again, choose the mapper with save RAM of the right size.

## Second Slot

Mount another cartridge there, or choose a built-in one under **View → Machine → Second slot without a cartridge**:

- **FM-PAC**: MSX-MUSIC, the FM sound that many games use when they find it. Some games also save in it; mount a file under **Mount Points > Save RAM** to keep that.
- **Konami Sound Cartridge**: RAM and the SCC-I, for programs that load themselves into it.

## Settings

In **View → Machine**: the region sets the picture to 60 Hz (International, Japan) or 50 Hz (Europe), and the character set.

## Joystick

Arrow keys, Z = trigger A, X = trigger B. The arrow keys are also the cursor keys of the computer, which many games use instead, with Space to fire.

## Mouse

Choose its joystick port under **View → Machine → Mouse**, then click the picture. Ctrl+F10 releases it.

## Keyboard

Keys are mapped by position. These have other names:

| MSX key | PC key |
|---------|--------|
| GRAPH | Left Alt |
| CODE / KANA | Right Alt |
| SELECT | Page Up or End |
| STOP | Page Down or Pause |
| CLS/HOME | Home |
| BS | Backspace |
| Dead key | The key between left Shift and Z |

## Printing

A printer is always connected. Print with `LPRINT` or `LLIST` in BASIC, or from any program that prints text. A few seconds after the last character, the document is saved as a text file in `printouts/msx/` in the data folder, which **Help → Open Data Folder** shows. The log has the name of the file. Pictures are left out, and letters beyond ASCII are those of a PC.

## Known Limitations

- Copy-protected disks with unusual tracks do not work, as `.dsk` files do not have them
- No MSX2+ or turbo R

For technical details, see [crates/systems/msx/README.md](https://github.com/Hexagon/hemulator/blob/main/crates/systems/msx/README.md).

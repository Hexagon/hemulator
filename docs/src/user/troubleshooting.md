---
title: "Troubleshooting"
seo_title: "Hemulator Troubleshooting"
description: "Fixes for common problems in Hemulator: ROMs that do not load, sound problems, save states, settings and slow emulation."
parent: "User Manual"
nav_order: 8
---

# Troubleshooting

If a game still has problems after this, please send a [game report](https://github.com/Hexagon/hemulator/issues/new?template=game_report.yml). For faults in the program itself there is the [bug report](https://github.com/Hexagon/hemulator/issues/new?template=bug_report.yml).

### The window does not open on Linux

The error `No available video device` means that Hemulator found no desktop to open its window on.

- Start `hemu` from a terminal on the desktop itself. It does not work over SSH, from a text console or with `sudo`.
- `echo $DISPLAY $WAYLAND_DISPLAY` should print something, such as `:0` or `wayland-0`. If the line is empty, that terminal has no contact with the desktop. This also happens in an old `tmux` or `screen` session.
- SDL2 must be built with support for X11 or Wayland. The SDL2 packages of the common distributions are.

### ROM won't load
- Ensure the ROM is in the correct format:
  - NES: iNES, NES 2.0 (`.nes`) or UNIF (`.unf`)
  - SNES: SMC/SFC format (.smc, .sfc files) - supports 512-byte SMC headers
  - N64: Z64/N64/V64 format (.z64, .n64, .v64 files) - all byte orders supported
  - Atari 2600: Raw binary (.a26 or .bin files) up to 512K
  - Atari 400/800, XL and XE: Programs (.xex), disks (.atr, .xfd), tapes (.cas) and cartridges (.car) - no BIOS needed
  - Atari 5200: Raw dump (.a52, .bin) or CART image (.car) - no BIOS needed
  - Atari 7800: Image with a header (.a78) or raw dump (.bin) - no BIOS needed
  - Game Boy: GB/GBC format (.gb, .gbc files)
  - SMS: SMS format (.sms files)
  - Game Gear: .gg files
  - Mega Drive: .md, .gen or .smd files
  - PC Engine: HuCard images (.pce, .sgx), and discs (.cue, .chd, .iso) with a [system card](systems/pc-engine.md#bios)
  - C64: disks (.d64, .g64), tapes (.t64, .tap), programs (.prg, .p00) and cartridges (.crt) - needs the KERNAL, BASIC and character ROMs
  - ColecoVision: Cartridge format (.col or .bin files)
  - GBA: .gba files
  - Nintendo DS: .nds files - no BIOS or firmware needed
  - PS1: .cue with its .bin files, .chd or .iso - needs a PlayStation BIOS
  - Saturn: .cue with its .bin files, .chd or .iso - no BIOS needed
  - SG-1000: Cartridge format (.sg, .sc files)
  - MSX: Cartridge format (.rom, .mx1, .mx2 files) tape (.cas) or disk (.dsk)
  - Game & Watch: MAME ROM set (.zip) with program and artwork, or .gw - .mgw scripts from gw-libretro do not work
  - PC/DOS: COM/EXE format (.com, .exe files)
  - PC (64-bit): `.iso` discs and raw disk images, mounted in a [project](systems/pc-64-bit.md#install-a-system)
  - CHIP-8: CH8/C8 format (.ch8, .c8 files)
  - Starling-16: .s16 files (a game in Lua, or a ROM)
- All of these can also be in a [zip archive](getting-started.md#games-in-zip-archives). Unpack `.7z` and `.rar` files first
- Check that the file isn't corrupted
- Try a different ROM to verify the emulator works
- Check the console output (if running from terminal) for specific error messages
- For Atari 2600: Some ROM dumps may have headers that need to be removed - use headerless ROMs
- For ColecoVision: the 8 KB BIOS is required and must be mounted under **View > Mount Points**
- For SG-1000: `.sg` files start the console and `.sc` files the SC-3000 computer. If a program does not react to the controls, try the other machine with **File > New Project**
- For the Atari 400/800, XL and XE: choose another model, or turn BASIC on or off, under **View > Machine**
- For MSX: choose another mapper under **View > Machine**. Cartridges written in BASIC, and BASIC on the MSX2, need a real BIOS under **Mount Points**

### A package can't be imported
- "It was made by a newer version of Hemulator": [update Hemulator](../download.md)
- "The package refers to a file that is not in it", or another message about its files: the package is damaged or was changed by hand. Export it again
- Versions up to 0.0.45 cannot open packages. Rename the file to `.zip`, unpack it and open the `.hemu` file in it
- "BIOS not mounted" after the import: the package came without this file. Put your own copy in the project's folder under the name in the message, and open the project again

### Audio issues
- The emulator requires a working audio output device
- On Linux, ensure ALSA is properly configured
- Check your system's audio settings
- When a system runs slower than real time on your computer (the FPS counter shows less than 60/50), the sound plays slower at the same pitch instead of breaking up. It returns to normal speed once the emulation keeps up. Sound is about 0.1 s behind the picture.

### Settings not saving
- **Help → Open Data Folder** opens the [folder with the settings](configuration.md#settings-file-config-json). Check that you can write to it
- Check that `config.json` isn't marked as read-only
- Settings save automatically when changed (e.g., View → Filters, or the window size)

### Save states not working
- Ensure you've loaded a ROM first
- The `saves/` directory should be created automatically
- Check that you can write to the data folder (**Help → Open Data Folder**)

### Emulation stops or the program closes
- **Emulation stopped: ...** in the status bar means that the emulated system could not go on. It is tried again after a reset, a loaded state or another game
- **Changes to ... are not saved: another machine uses ...** means that the same disk, tape or save file is open in another machine or another Hemulator. Only the first one writes to it. Close that one, and mount the file again
- If a fault in Hemulator stops a machine, the status bar says so, and you can start the machine again. If the whole program fails, a message window says so. In both cases the details are added to `crash.log` in the data folder (**Help → Open Data Folder**). Please attach it when you report the problem

### Performance issues
- Turn off the display filter (View → Filters → None)
- Close other resource-intensive applications
- Ensure your graphics drivers are up to date

For system requirements, see the [Download & Install](../download.md#system-requirements) page.


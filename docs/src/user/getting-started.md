---
title: "Getting Started"
seo_title: "Getting Started with Hemulator: Load Your First Game"
description: "Start Hemulator, open a ROM, and see which file types work for NES, SNES, N64, Game Boy, PS1, Atari, Sega and PC, plus the command-line options."
parent: "User Manual"
nav_order: 1
---

# Getting Started

## First Run

1. **Launch the emulator**: Choose Hemulator in the Start menu on Windows (or double-click `hemu.exe` in a portable copy), or run `hemu` on Linux
2. **The library appears** with buttons to open a game or a project, and the games you used last
3. **Load a game**: Click **Open Game...** or press **Ctrl+O** to open the file browser
4. **Select your game file**:
   - `.nes`, `.unf` or `.unif` for NES
   - `.smc`/`.sfc` for SNES
   - `.z64`/`.n64`/`.v64` for N64
   - `.sms` for Sega Master System and `.gg` for Game Gear
   - `.md`/`.gen`/`.smd` for Mega Drive
   - `.pce` for PC Engine / TurboGrafx-16 and `.sgx` for SuperGrafx. `.cue`/`.chd` for CD-ROM² games, with a [system card](systems/pc-engine.md#bios)
   - `.d64`/`.g64`/`.t64`/`.tap`/`.prg`/`.p00`/`.crt` for C64 (needs the C64 ROMs)
   - `.a26`/`.bin` for Atari 2600
   - `.a52`/`.car` for Atari 5200
   - `.xex`, `.atr`, `.xfd`, `.cas` and `.car` for Atari 400/800, XL and XE
   - `.a78` or `.bin` for Atari 7800
   - `.gb`/`.gbc` for Game Boy, `.gba` for Game Boy Advance and `.nds` for Nintendo DS
   - `.cue`/`.chd`/`.iso` for PlayStation (needs a BIOS)
   - `.cue`/`.chd`/`.iso` for Saturn
   - `.ch8`/`.c8` for CHIP-8/Super-CHIP/XO-CHIP
   - `.s16` for Starling-16 (a game in Lua, or a ROM)
   - `.col` or `.bin` for ColecoVision
   - `.sg` for SG-1000 and `.sc` for SC-3000
   - `.rom`/`.mx1`/`.mx2`, `.cas` and `.dsk` for MSX and MSX2
   - `.zip` (MAME ROM set) or `.gw` for Game & Watch
   - `.com`/`.exe`/`.img`/`.vhd` for PC/DOS
5. **Start playing!** Use the controls listed in the [Controls](controls.md) section

You can also drop a game or a project file on the window (on the picture of a PC, files [go in the PC](systems/pc.md#put-files-in-the-pc)), or give the path of a ROM as an argument:
```bash
./hemu path/to/your/game.nes
```

### Games in Zip Archives

A game in a `.zip` file does not have to be unpacked. Open the archive as you would open the game, or choose it for a mount point. If it has several games or disks, Hemulator asks which one to use. This also works for discs with a `.cue` file and its `.bin` files.

A `.chd` file is a whole disc, compressed, and does not have to be unpacked either. The PlayStation, Saturn, PC Engine and PC read those made from CDs, but not those of hard disks, GD-ROMs or DVDs. Save files and save states belong to the file that was opened: if you make a `.chd` of a game that you have played from a `.cue` file, it starts without them.

- To start one of several games from the command line, give its name after the archive: `./hemu "games.zip/disk 2.d64"`. Without a name, the first is used
- The archive is never changed. When a game saves to a disk in it, the changed disk is kept in `saves/zip/` in the [data folder](configuration.md#settings-file-config-json) and used from then on. Delete that copy to get the original disk back
- Archives with a password, archives in archives, and `.7z` and `.rar` files have to be unpacked first. So do DOS programs, whose folder can then be [drive D: of a PC](systems/pc.md#use-a-folder-as-drive-d)

The emulator remembers the last files. They are in the [library](configuration.md#library), which can also show all games in your folders, and under **File > Recent Files**.

## Advanced Command-Line Options

### PC/XT Slot-Based Loading

For PC/XT emulation, you can specify disk images for specific drive slots:

```bash
# Load PC with a floppy disk in drive A:
./hemu --slot2 bootdisk.img

# Load PC with both floppy and hard drive
./hemu --slot2 boot.img --slot4 harddrive.img

# Optional: Load custom BIOS ROM (built-in BIOS used if not specified)
./hemu --slot1 custom_bios.bin --slot2 floppy.img --slot4 hdd.img
```

**Slot Mapping for PC/XT**:
- `--slot1 <file>`: BIOS ROM (optional - built-in BIOS used if not specified)
- `--slot2 <file>`: Floppy Drive A:
- `--slot3 <file>`: Floppy Drive B:
- `--slot4 <file>`: Hard Drive C:
- `--slot5 <file or folder>`: Hard Drive D:, an image or [a folder on your computer](systems/pc.md#use-a-folder-as-drive-d)

### Creating Disk Images

Create ready-to-use floppy or hard disk images (in the GUI: View → Mount Points → **New...**):

```bash
# Create a FAT12-formatted 1.44MB floppy disk
./hemu --create-blank-disk mydisk.img 1.44m

# Create a 504MB hard disk, partitioned and FAT16-formatted (usable as C: at once)
./hemu --create-blank-disk harddrive.img 504m

# Create an 8GB hard disk with FAT32
./hemu --create-blank-disk harddrive.img 8g
```

**Supported Disk Formats**:
- Floppy: `360k`, `720k`, `1.2m`, `1.44m`
- Hard disk: any size from `8m` to `127g` (rounded down to whole cylinders). FAT16 up to `2g`, FAT32 above
- Add `-raw` (e.g. `504m-raw`) for an all-zero image to set up with FDISK and FORMAT

### Other Options

- `--no-gui`: Show only the picture, without menus and panels. The [keyboard shortcuts](controls.md) work as usual, and messages go to the terminal. The program ends with an error if the game cannot be opened
- `--fullscreen` or `-f`: Start in fullscreen. With `--no-gui` the menus do not come when the mouse is at the top of the screen

```bash
# Start a game in fullscreen with nothing but the picture
./hemu --no-gui --fullscreen game.nes
```

- `--system <system>` or `-S`: Start this system, with the file if there is one
- `--bios <file>`: Use this BIOS
- `--version` or `-v`: Show the version
- `--help` or `-h`: Show all options. A mistake in an option stops the program with a message

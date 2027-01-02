---
title: "Save States"
seo_title: "Save States and Game Saves in Hemulator"
description: "How to save and load states in Hemulator, which systems support it, and where the files are stored."
parent: "User Manual"
nav_order: 4
---

# Save States

### Save States

Save states are stored in `saves/<rom_hash>/state1.json` to `state5.json` in the [data folder](configuration.md#settings-file-config-json) (**Help → Open Data Folder**):
- Each game gets its own directory based on ROM hash. A PC gets one for its project, `pc-<hash>`
- 5 slots available per game. The menu shows when each of them was saved, or that it is empty
- **Save**: **Emulation → Save State**, or **Ctrl+1** to **Ctrl+5**
- **Load**: **Emulation → Load State**, or **Ctrl+Shift+1** to **Ctrl+Shift+5**
- On the C64, SC-3000, MSX and Atari 800 hold **Right Ctrl** instead of Ctrl
- States are portable and can be backed up or transferred between systems
- **Important**: Save states do NOT include ROM/cartridge data - they only save emulator state

**Save State Support by System**:
- **All consoles, handhelds, the C64, the SC-3000, the MSX and the Atari 800**: Supported, except on the Nintendo DS and the PC (64-bit). A state holds the whole machine, so the game goes on exactly where it was saved
- States saved with version 0.0.40-2 or older cannot be loaded for NES, SNES and CHIP-8. They lacked most of the machine, so loading them broke the running game
- States saved with version 0.0.40-1 or older cannot be loaded for Game Boy and Game Boy Color, whose emulation was rewritten in 0.0.40-2
- **PC**: Supported, see [Save states on the PC](#save-states-on-the-pc)

Versions up to 0.0.40-3 kept all slots in `states.json`. It is split when the game is opened, and kept as `states.json.old`, or as `states.json.broken` if it cannot be read.

### Save States on the PC

A state of the PC holds its memory, processor and cards, but not what is on its disks. It belongs to the project, or without a project to the first disk that is mounted, and is stored in `saves/pc-<hash of that path>/`.

- **Loading a state takes the hard disk back too.** The PC remembers what was on its disk, so the disk has to be as it was at that moment: everything written to the hard disk after the state was saved is undone, on the disk image file as well. Files that you want to keep from after that moment have to be copied out first, for example to a floppy disk image or a [folder of the host](systems/pc.md#use-a-folder-as-drive-d)
- For this, what the PC writes over on the hard disk is kept in `saves/pc-<hash>/disk/` while there are states that need it. The folder grows with what has changed on the disk since the oldest state, and shrinks when a slot is saved over
- A state cannot be loaded if the disk image was changed in another way since it was saved: by another program, by another version of Hemulator, or in a project without these states. The status bar says so, and nothing is changed
- A folder of the host used as a drive is never taken back. A state is not loaded while files in the folder differ from the time of the state
- The state is only for the same machine: motherboard, processor, memory, cards and BIOS must be the same
- Another floppy disk or CD than at the time of the state stays in its drive. The PC sees it as a disk that was changed
- A call of the modem is ended, as when the line is lost. The network card is connected again, but programs lose their open connections
- The clock of the PC goes on from the time of the state. A system that reads the clock at start only, such as DOS, shows the old time until it is set
- A PC with a hard disk of 2 GB or more cannot save states
- States are not saved in the project file and do not follow a [package](configuration.md#packages-hemupack)

### Game Saves and Disks

What a game saves by itself is kept without save states, as on the real machine:

| System | Kept in |
|--------|---------|
| NES, SNES, GBA, SMS/Game Gear, Game Boy, Mega Drive, N64, Saturn, PC Engine, Nintendo DS, cartridges for MSX and C64, Atari 2600 cartridges with flash memory for scores (FA2, 28 KB), and the SaveKey of the Atari 2600 and 7800 | `saves/<rom_hash>/saveram.srm`, for games that can save. Another file (`.sav`, `.srm`) can be mounted as **Save RAM** |
| N64 Controller Paks | `saves/<rom_hash>/controller_pak1.mpk` to `controller_pak4.mpk` |
| PC Engine Memory Base 128 | `saves/pcengine/memory_base.mb128`, shared by all games |
| High Score Cart of the Atari 7800 | `saves/atari7800/high_score_cart.ram`, shared by all games |
| Settings in the clock of the MSX2 | `saves/msx2/clock.ram`, shared by all programs |
| PS1 memory card | `saves/ps1/memcard1.mcr`, shared by all games |
| Disks for PC, C64, Atari 800 and MSX, tapes for C64, SC-3000 and MSX | The mounted file itself |
| Disks and tapes in a [zip archive](getting-started.md#games-in-zip-archives) | A copy in `saves/zip/`. The archive is not changed |

In a [package](configuration.md#packages-hemupack) a game has its save file with it, and saves to that file once it is unpacked. Save states are not in packages: they stay in the data folder and belong to the game.

Changes are written within 2 seconds, and when you eject the medium, open something else or exit. If a file cannot be written, the status bar says so.

Example structure:
```
saves/
  ├── a1b2c3d4.../  (ROM hash)
  │   ├── saveram.srm
  │   ├── state1.json
  │   └── state3.json
  └── e5f6g7h8.../
      └── state1.json
```


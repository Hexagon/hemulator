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
- Each game gets its own directory based on ROM hash
- 5 slots available per game. The menu shows when each of them was saved, or that it is empty
- **Save**: **Emulation → Save State**, or **Ctrl+1** to **Ctrl+5**
- **Load**: **Emulation → Load State**, or **Ctrl+Shift+1** to **Ctrl+Shift+5**
- On the C64, SC-3000, MSX and Atari 800 hold **Right Ctrl** instead of Ctrl
- States are portable and can be backed up or transferred between systems
- **Important**: Save states do NOT include ROM/cartridge data - they only save emulator state

**Save State Support by System**:
- **All consoles, handhelds, the C64, the SC-3000, the MSX and the Atari 800**: Supported, except on the Nintendo DS. A state holds the whole machine, so the game goes on exactly where it was saved
- States saved with version 0.0.40-2 or older cannot be loaded for NES, SNES and CHIP-8. They lacked most of the machine, so loading them broke the running game
- States saved with version 0.0.40-1 or older cannot be loaded for Game Boy and Game Boy Color, whose emulation was rewritten in 0.0.40-2
- **PC/DOS**: Not supported - PC systems use **Project files** (.hemu) instead
  - **File → Save Project** saves the current VM configuration to a `.hemu` project file
  - **File → Open Project** loads a `.hemu` project file to restore all settings
  - VM files include all mounted disk images, BIOS, and boot priority settings
  - Disk state is preserved in the disk image files themselves (as in a real PC)
  - This approach matches how real PCs work - state persists on disks, not in memory snapshots

Versions up to 0.0.40-3 kept all slots in `states.json`. It is split when the game is opened, and kept as `states.json.old`, or as `states.json.broken` if it cannot be read.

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


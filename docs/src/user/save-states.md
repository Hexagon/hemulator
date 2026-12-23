---
title: "Save States"
seo_title: "Save States"
description: "How to save and load states in Hemulator, which systems support it, and where the files are stored."
parent: "User Manual"
nav_order: 4
---

# Save States

### Save States

Save states are stored in `saves/<rom_hash>/states.json`:
- Each game gets its own directory based on ROM hash
- 5 slots available per game
- **Save**: **State → Save State**, or **Ctrl+1** to **Ctrl+5**
- **Load**: **State → Load State**, or **Ctrl+Shift+1** to **Ctrl+Shift+5**. The menu shows which slots have saves
- States are portable and can be backed up or transferred between systems
- **Important**: Save states do NOT include ROM/cartridge data - they only save emulator state
- The emulator verifies that the correct ROM is loaded before allowing state load
- If you try to load a state with a different ROM mounted, you'll get an error

**Save State Support by System**:
- **NES, Game Boy, SNES, PS1, Atari 2600, Atari 5200, CHIP-8, Game & Watch, C64, Mega Drive**: Supported
- **SMS, Game Gear, SG-1000/SC-3000, ColecoVision, GBA**: Not available yet
- **N64**: Not working yet - only the CPU registers are stored, so a loaded state does not restore the game
- **PC/DOS**: Not supported - PC systems use **Project files** (.hemu) instead
  - **File → Save Project** saves the current VM configuration to a `.hemu` project file
  - **File → Open Project** loads a `.hemu` project file to restore all settings
  - VM files include all mounted disk images, BIOS, and boot priority settings
  - Disk state is preserved in the disk image files themselves (as in a real PC)
  - This approach matches how real PCs work - state persists on disks, not in memory snapshots

Example structure:
```
saves/
  ├── a1b2c3d4.../  (ROM hash)
  │   └── states.json
  └── e5f6g7h8.../
      └── states.json
```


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
- **All consoles, handhelds, the C64 and the SC-3000**: Supported. A state holds the whole machine, so the game goes on exactly where it was saved
- States saved with version 0.0.40-2 or older cannot be loaded for NES, SNES and CHIP-8. They lacked most of the machine, so loading them broke the running game
- States saved with version 0.0.40-1 or older cannot be loaded for Game Boy and Game Boy Color, whose emulation was rewritten in 0.0.40-2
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


---
title: "Configuration"
seo_title: "Configuration, Mount Points and Project Files"
description: "Hemulator settings: config.json, the Inspector debugging panel, mounting disks and cartridges, and .hemu project files."
parent: "User Manual"
nav_order: 3
---

# Configuration

## Inspector Panel

The Inspector is a dockable panel at the bottom of the window that provides debugging tools and system information. Toggle it with **View → Inspector** from the menu.

The Inspector provides several tabs with debugging information:

**Generic Tabs** (available for all systems):
- **Log**: Live message capture with level controls (error, warn, info, debug, trace)
- **Debug**: CPU state, memory viewer, disassembly (3-panel comprehensive view)
- **Memory**: Memory regions and hex dump viewer

**System-Specific Tabs** (automatically shown based on loaded ROM):
- **NES**: Tiles, Palettes, Nametables
- **PC**: BDA/EBDA (BIOS Data Area)
- Additional tabs appear for other systems as appropriate

The Inspector helps with troubleshooting compatibility issues, understanding ROM specifications, and debugging emulation behavior.

### Settings File (`config.json`)

Located in the same directory as the executable, this file stores your preferences:

```json
{
  "input": {
    "player1": {
      "a": "Z",
      "b": "X",
      "x": "A",
      "y": "S",
      "l": "Q",
      "r": "W",
      "select": "LeftShift",
      "start": "Enter",
      "up": "Up",
      "down": "Down",
      "left": "Left",
      "right": "Right"
    },
    "player2": {
      "a": "U",
      "b": "O",
      "x": "Y",
      "y": "H",
      "l": "T",
      "r": "R",
      "select": "RightShift",
      "start": "P",
      "up": "I",
      "down": "K",
      "left": "J",
      "right": "L"
    },
    "player3": {
      "a": "",
      "b": "",
      ...
    },
    "player4": {
      "a": "",
      "b": "",
      ...
    },
    "host_modifier": "RightCtrl",
    "mouse_enabled": false,
    "mouse_sensitivity": 1.0
  },
  "window_width": 512,
  "window_height": 480,
  "display_filter": "None",
  "video_backend": "software"
}
```

**Customization**: 
- Edit this file to change key bindings for any player
- Set `mouse_enabled` to `true` to enable mouse input (for compatible systems)
- Adjust `mouse_sensitivity` to control mouse movement speed (default: 1.0)
- Change `video_backend` to `"opengl"` for hardware-accelerated rendering
- Set `display_filter` to `"Scanlines"`, `"Phosphor"`, or `"CRTMonitor"` for visual effects

**Default Button Mappings**:

**Player 1** (designed for right-handed play with arrow keys):
- **Action buttons**: Z (A), X (B), A (X), S (Y)
- **Shoulder buttons**: Q (L), W (R)
- **D-pad**: Arrow keys
- **System buttons**: Left Shift (Select), Enter (Start)

**Player 2** (designed for two-player games):
- **Action buttons**: U (A), O (B), Y (X), H (Y)
- **Shoulder buttons**: T (L), R (R)
- **D-pad**: I (Up), K (Down), J (Left), L (Right)
- **System buttons**: Right Shift (Select), P (Start)

These mappings work for all systems:
- **NES/Game Boy**: Uses A, B, Select, Start, and D-pad
- **SNES**: Uses all buttons including X, Y, L, R
- **Other systems**: May use subsets of these buttons

**Gamepad and Per-System Bindings**:

The easiest way to change bindings is **View → Input Configuration...** in the emulator. It stores only your changes under `input.bindings`:

```json
{
  "input": {
    "player1": { /* keyboard mappings as above */ },
    "bindings": {
      "gamepad_enabled": true,
      "deadzone": 0.25,
      "all": [
        { "keys": { "A": ["Space"] }, "pad": { "Start": [{ "Button": "start" }] } }
      ],
      "systems": {
        "n64": [
          { "pad": { "Z": [{ "Axis": { "axis": "lefttrigger", "positive": true } }] } }
        ]
      }
    }
  }
}
```

- `all` holds overrides for all systems and `systems` overrides for one system (`"nes"`, `"snes"`, `"n64"`, `"megadrive"`, ...). Each is a list with one entry per player (index 0 = Player 1).
- Bindings are layered, later wins per button: keyboard mapping (`player1`-`player4`) and the default gamepad layout → `all` → built-in system layout (e.g. N64) → `systems`.
- Button names: `Up`, `Down`, `Left`, `Right`, `A`, `B`, `X`, `Y`, `Select`, `Start`, `L`, `R`, `Z`, `CUp`, `CDown`, `CLeft`, `CRight`, `StickUp`, `StickDown`, `StickLeft`, `StickRight`, `Num0`-`Num9`, `NumStar`, `NumPound`.
- `keys` lists key names (as in `player1`). `pad` lists gamepad inputs named after SDL's GameController layout: `{ "Button": "a" }` (`a`, `b`, `x`, `y`, `back`, `start`, `guide`, `leftshoulder`, `rightshoulder`, `leftstick`, `rightstick`, `dpup`, `dpdown`, `dpleft`, `dpright`) or `{ "Axis": { "axis": "leftx", "positive": true } }` (`leftx`, `lefty`, `rightx`, `righty`, `lefttrigger`, `righttrigger`; `lefty` negative = up).
- An empty list unbinds a button.
- Stick bindings are proportional: an axis bound to `StickUp`..`StickRight` gives an analog value (used by the N64 analog stick); a key gives full deflection.

- Empty strings ("") mean that button is unmapped
- The `x`, `y`, `l`, and `r` buttons are used for SNES controllers and may also be reused by other systems
- The `host_modifier` key (default: "RightCtrl") controls when function keys are passed to the emulator vs the PC system
- The window size is automatically saved when you resize the window
- CRT filter preference is saved automatically when you cycle filters with F11
- Emulation speed is saved automatically when you change it with F2
- Valid `crt_filter` values: "None", "Scanlines", "Phosphor", "CrtMonitor"
- Valid `emulation_speed` values: 0.0 (pause), 0.25, 0.5, 1.0, 2.0, 10.0 (or any positive number)

**Valid Key Names**: 
A-Z, Space, Enter, LeftShift, RightShift, LeftCtrl, RightCtrl, Up, Down, Left, Right, LeftBracket, RightBracket

**Backward Compatibility**: If you have an old `config.json` with a `keyboard` field instead of `input`, it will be automatically migrated to `input.player1` on first load.

### Mount Points and Project Files

**Mount Points**: The emulator supports multiple media slots per system. Each system defines mount points (e.g., NES has "Cartridge", PC has "BIOS", "FloppyA", "FloppyB", "HardDrive"). 

When you use **File → Mount Points**:
- A mount point selector always appears showing all available slots for the current system
- Select a slot (1-9) to open a file browser for that mount point
- Even single-mount systems (NES, Game Boy) show the selector for consistency

**Project Files (.hemu)**: A project file holds a complete setup, for every system:
- The system and the files in its mount points. Paths are relative to the project file, so a folder with the project and its files can be moved. Files elsewhere on the disk, with no folder in common, are written with their full path
- The machine: CPU, memory, video and boot order of the PC; controllers, TV standard and switches of the Atari 2600; model of the Game Boy; model, expansion and joysticks of the C64
- Window size and CRT filter. While a project is open, **View → CRT Filter** changes the filter of the project and not the one in `config.json`
- Input settings, if the project has its own

Open a project with **File → Open Project**, from the recent files, or with `hemu game.hemu`. **File → Save Project** saves the running system; changes are not saved by themselves. Save states and battery saves belong to the game and are not in the project.

The status bar names what could not be restored, for example a missing file or an unknown CPU. Missing files stay in the project when you save it.

**Configuration Files**:
- `config.json`: Global settings (window size, input mappings, video backend) - mount points no longer saved here
- `.hemu` files: Per-project settings (mounts, display overrides, system-specific config)
- Runtime settings (emulation speed) are not persisted to any file

If `config.json` cannot be read, Hemulator starts with the default settings and keeps the old file as `config.json.broken`.

### Save States

See [Save States](save-states.md) for the slots, the shortcuts and which systems support them.

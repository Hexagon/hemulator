---
title: "Configuration"
seo_title: "Hemulator Configuration, Mount Points and Project Files"
description: "Hemulator settings: config.json, the Inspector debugging panel, mounting disks and cartridges, and .hemu project files."
parent: "User Manual"
nav_order: 3
---

# Configuration

## The Window

![A Super Nintendo game and a PC with FreeDOS beside each other in Hemulator](/img/window-tabs.png)

- **Icons at the left edge**: the [library](#library) and the settings at the ends get the whole window. The others choose what the side panel shows: the machine, its save states, the debugger or the input configuration. The icon with the line is that of what you see. Click the icon of an open panel to close it
- **Side panel**: for the machine, it has the media and the hardware, its controllers, and measurements such as the frame rate. Click a heading to open or close that part. Drag the edge to change the width. The panel comes back when you go from the library to a machine
- **Tabs**: one for each [machine](#several-machines), and one for the settings when they are open. A tab without a machine shows the library. Drag a tab to put it beside another one
- **Search** in the menu bar (Ctrl+Shift+P): finds commands, systems, filters and recent games
- **Settings** (Ctrl+,): display, sound, input and window, with a search. **Size** makes the texts and controls of the window bigger or smaller
- **Keyboard**: F6 (with the [host key](controls.md) on computers) gives the keys to the window. Tab goes on, Enter chooses, and Esc gives the keys back to the machine

In fullscreen without menus only the picture is shown.

### Library

The library is what you see when Hemulator starts, unless the machines from the last time are opened, and in each new tab. **File → Library** (Ctrl+L) goes to it. It shows the games and projects that you used last, and those in the folders that you add to it. Click one to open it. The buttons at the top open other games and projects, and new machines.

![The library with free homebrew games](/img/window-library.png)

- **Add Folder...** looks for games in a folder and the folders in it. The system is found from the contents of each file, also for games in zip archives. Programs for DOS are left out, except when they are in a project
- **Pictures** are from the last time you played a game here. Hemulator does not download any
- The files stay where they are, and nothing is written to them. The **X** beside the name of a folder removes it from the library only
- **File → Recent Files → Clear Recent Files** also deletes the pictures
- The folders are in `config.json`, and what was found in them in `library.json`. The pictures are in `library/`

**New Machine...** lists all systems, and tells what the chosen one needs before it can start.

### Several Machines

Each game, project or system that you open gets a tab of its own. An empty tab is used first. **+** or Ctrl+T opens an empty one, with the library.

- **The machine whose tab you clicked last** gets the keyboard, the mouse and the gamepads, and it is the one you hear. The side panel, the menus and the status bar are about it
- **Side by side**: drag a tab to an edge of the picture. All machines that you can see run
- **Hidden machines**: a console pauses when its tab is hidden, and a computer goes on without sound. Right-click the tab and choose **Run when hidden** to change that for one machine
- **The same disk in two machines**: only the first one saves its changes. The other one can use the disk, and a message says that its changes are not saved
- **The next start** opens the same machines in the same tabs. They are turned on again when you first look at them, and do not go on where they were: use [save states](save-states.md) for that. Turn it off with **Open the last machines at start** in the settings. A start with a game or a project on the command line opens only that one, and leaves the list as it was

## Inspector Panel

The Inspector is a panel with debugging tools for the active machine. Show or hide it with Ctrl+J or **View → Inspector**. The icon of the debugger at the left edge brings it together with a panel that pauses the machine, goes on picture by picture and chooses a view. It is below the picture; **View → Inspector Beside the Picture** moves it to the right of it, where it gets more height.

![The Inspector beside the picture, with registers and disassembly](/img/window-inspector.png)

The Inspector provides several tabs with debugging information:

**Generic Tabs** (available for all systems):
- **Log**: Messages from the program and the machines. Choose a level (error, warn, info, debug, trace) for everything, or with **By part...** for one part, such as the CPU
- **Debug**: Registers, flags, disassembly, breakpoints and trace
- **Memory**: The memory in hexadecimal and as text. Choose a region or type an address; the mouse wheel goes on in the memory
- **Cartridge** or **Mounts**: The files of the system

**System-Specific Tabs** (automatically shown based on loaded ROM):
- **NES**: Tiles, Palettes, Nametables, Sprite 0
- **PC Engine**: Tiles, Sprites, Palettes
- **PC**: BDA/EBDA (BIOS Data Area)
- Additional tabs appear for other systems as appropriate

The Inspector helps with troubleshooting compatibility issues, understanding ROM specifications, and debugging emulation behavior.

### Settings File (`config.json`)

This file stores your preferences. It is in the data folder, together with `saves/`, `screenshots/` and `printouts/`.

**The data folder** is the first of these that can be written to:

1. The folder in the environment variable `HEMU_DATA_DIR` (an absolute path)
2. The folder with the executable, so a portable copy keeps everything in one place. Not used by a copy from the Windows installer (`.msi`)
3. The user's own, for an installed copy: `~/.local/share/hemulator` on Linux (or in `$XDG_DATA_HOME`), `%APPDATA%\Hemulator` on Windows, `~/Library/Application Support/Hemulator` on macOS
4. The folder the emulator was started from

**Help → Open Data Folder** shows it. To move from a portable copy to an installed one, copy `config.json`, `saves` and `screenshots` from the old data folder to the new one while Hemulator is closed. Settings that an older version left in the folder it was started from are taken over the first time.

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
    "player5": {
      "a": "",
      "b": "",
      ...
    },
    "host_modifier": "RightCtrl",
    "mouse_enabled": true,
    "mouse_sensitivity": 1.0
  },
  "window_width": 1100,
  "window_height": 700,
  "display_filter": "None"
}
```

**Customization**: 
- Edit this file to change key bindings for any player
- Set `mouse_enabled` to `false` to turn off mouse input
- Adjust `mouse_sensitivity` to control mouse movement speed (default: 1.0)
- Set `display_filter` to `"SonyTrinitron"` or another of the values below for visual effects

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
- Bindings are layered, later wins per button: keyboard mapping (`player1`-`player5`) and the default gamepad layout → `all` → built-in system layout (e.g. N64) → `systems`.
- Button names: `Up`, `Down`, `Left`, `Right`, `A`, `B`, `X`, `Y`, `Select`, `Start`, `L`, `R`, `Z`, `CUp`, `CDown`, `CLeft`, `CRight`, `StickUp`, `StickDown`, `StickLeft`, `StickRight`, `Num0`-`Num9`, `NumStar`, `NumPound`.
- `keys` lists key names (as in `player1`). `pad` lists gamepad inputs named after SDL's GameController layout: `{ "Button": "a" }` (`a`, `b`, `x`, `y`, `back`, `start`, `guide`, `leftshoulder`, `rightshoulder`, `leftstick`, `rightstick`, `dpup`, `dpdown`, `dpleft`, `dpright`) or `{ "Axis": { "axis": "leftx", "positive": true } }` (`leftx`, `lefty`, `rightx`, `righty`, `lefttrigger`, `righttrigger`; `lefty` negative = up).
- An empty list unbinds a button.
- Stick bindings are proportional: an axis bound to `StickUp`..`StickRight` gives an analog value (used by the N64 analog stick); a key gives full deflection.

- Empty strings ("") mean that button is unmapped
- The `x`, `y`, `l`, and `r` buttons are used for SNES controllers and may also be reused by other systems
- The `host_modifier` key (default: "RightCtrl") is held for keyboard shortcuts on systems with a keyboard: PC, C64, SC-3000, MSX and Atari 800
- The window size is automatically saved when you resize the window, unless a project is open
- The display filter is saved automatically when you change it
- `square_pixels`: `true` shows square pixels, `false` (default) the proportions of the TV or monitor of the system
- Valid `display_filter` values: "None", "PhosphorPersistence", "SonyTrinitron", "Ibm5151", "Commodore1702", "VgaMonitor", "SharpLcd", "RcaVictor", "SonyPvm", "ArcadeMonitor", "AmberMonitor", "AtariSm124", "PlasmaDisplay", "CompositeTv", "AntennaTv", "VhsTape", "GameBoy", "GameBoyPocket", "GameBoyColor", "GameGear", "DstnLaptop", "VirtualBoy"

**Valid Key Names**: 
A-Z, 0-9, F1-F12, Up, Down, Left, Right, Space, Enter, Escape, Tab, Backspace, PageUp, PageDown, LeftShift, RightShift, LeftCtrl, RightCtrl, LeftAlt, RightAlt, Comma, Period, Slash, Semicolon, Apostrophe, LeftBracket, RightBracket, Backslash, Minus, Equals, Backtick

**Backward Compatibility**: If you have an old `config.json` with a `keyboard` field instead of `input`, it will be automatically migrated to `input.player1` on first load.

### Mount Points and Project Files

**Mount Points**: The emulator supports multiple media slots per system. Each system defines mount points (e.g., NES has "Cartridge", PC has "BIOS", "FloppyA", "FloppyB", "HardDrive", "HardDrive2", "CDROM"). 

**View → Mount Points** shows the slots of the running system, with buttons to mount, create and eject files.

**Project Files (.hemu)**: A project file holds a complete setup, for every system:
- The system and the files in its mount points. Paths are relative to the project file, so a folder with the project and its files can be moved. Files elsewhere on the disk, with no folder in common, are written with their full path
- The machine: everything in **View → Machine**, such as the CPU, memory, video adapter and boot order of the PC
- Window size and display filter. While a project is open, **View → Filters** changes the filter of the project and not the one in `config.json`
- Input settings, if the project has its own
- How [Hemulator Server](../server/playing.md#how-the-picture-is-sent) sends the picture: `"stream"` is `"automatic"`, `"h264"` or `"exact"`. The menu of the server sets it in its own copy, and the program itself keeps what is there

Open a project with **File → Open Project**, from the recent files, or with `hemu game.hemu`. **File → Save Project** saves the running system; changes are not saved by themselves. Save states and battery saves belong to the game and are not in the project.

The status bar names what could not be restored, for example a missing file or an unknown CPU. Missing files stay in the project when you save it.

<a id="packages-hemupack"></a>

**Packages (.hemupack)**: A package is one file with a project and all its files. Use it to back up a machine, move it to another computer or share it. A package is never run or changed. You switch between the two forms like this:

- **File → Export as Package...** makes a package of the running system. The machine stands still while its disks are read, and goes on afterwards. The project and its files stay as they are
- **File → Import Package...** asks for a folder, unpacks the package to a new folder there and opens the project. You can also drop a package on the window, or start `hemu "My PC.hemupack"`. Go on with the unpacked project the next time, from the recent files: importing the package again gives another machine, as it was when it was exported

The files can be anywhere when you export. They are together in the new folder after the import. The dialog lists them, and you choose what goes in:

| | In the package |
|---|---|
| Settings of the machine, filter, window size and the project's own controls | Always |
| Disks, tapes, cartridges and discs. A `.cue` file brings its `.bin` files, and a disk in a zip archive comes with the changes saved to it | Yes |
| Save file of the game | Yes |
| BIOS and other ROMs of the machine | If you tick them. Otherwise Hemulator names the missing file when the project is opened |
| The folder that is drive D: of a PC | If you tick it |
| The PS1 memory card and the PC Engine Memory Base 128 that all games share | If you tick it |
| [Save states](save-states.md) | No |
| Disks that are not in a drive, but in the same zip archive as one that is, such as disk 2 of a game | Yes with up to 12 disks in the archive, and if you tick them with up to 101. No with more |
| Other disks that are not in a drive | No |

- Tick **Only the machine** to export the settings of the machine without its disks, discs, tapes, cartridges and saved games
- The other disks of a game are in a folder beside the project after the import. Insert them from there when the game asks for them
- A file marked **Missing** has to be found or unticked before you can export
- Shut down Windows or DOS programs in the machine first. A PC in a package is turned off, and a disk that was in use is like one after a power cut
- Most systems, games and BIOS files are protected by copyright, so do not share them. A disk can also hold product keys, passwords and your own files
- A package cannot reach files outside its own folder. Still, only import packages from people you trust: a program in a PC with a modem or a network card can use the internet. It cannot reach your computer or local network until you allow that for the project under **View → Machine**

A package is a zip archive, so other programs can open it too. The [format](../developer/package-format.md) is in the developer manual.

**Settings of the machine**: **View → Machine** shows what can be chosen for the running system: its model or region, controllers, switches and so on. What restarts the machine is applied with **Apply and restart**; media stay inserted. Without a project, Hemulator remembers a choice for the next game on the same system, in `machine` in `config.json`. Choices that depend on the game, such as the controllers of the Atari 2600, and the hardware of the PC are only kept in projects.

**Configuration Files**:
- `config.json`: Global settings (window size, input mappings, display filter) - mount points no longer saved here
- `.hemu` files: Per-project settings (mounts, display overrides, system-specific config)
- Runtime settings (emulation speed) are not persisted to any file

If `config.json` cannot be read, Hemulator starts with the default settings and keeps the old file as `config.json.broken`.

### Save States

See [Save States](save-states.md) for the slots, the shortcuts and which systems support them.

---
title: "Controls"
seo_title: "Controls, Gamepads and Keyboard Mapping"
description: "Default keyboard and gamepad controls for every system in Hemulator, how to remap them, and how to use national keyboard layouts in DOS."
parent: "User Manual"
nav_order: 2
---

# Controls

### Multi-Player Support

Hemulator supports up to 4 players for systems that support multiple controllers. By default, Player 1 and Player 2 are mapped to the keyboard.

#### Player 1 Controller (Default Mapping)

<a id="player-1-controller-default-mapping"></a>

| Key | Action | Notes |
|-----|--------|-------|
| Arrow Keys | D-pad | Up/Down/Left/Right |
| Z | A button | Confirm/Jump |
| X | B button | Back/Action |
| A | X button | SNES X button |
| S | Y button | SNES Y button |
| Q | L button | SNES L shoulder |
| W | R button | SNES R shoulder |
| Enter | Start | Pause menu |
| Left Shift | Select | Menu navigation |

#### Player 2 Controller (Default Mapping)

<a id="player-2-controller-default-mapping"></a>

| Key | Action | Notes |
|-----|--------|-------|
| I/J/K/L | D-pad | I=Up, K=Down, J=Left, L=Right |
| U | A button | Confirm/Jump |
| O | B button | Back/Action |
| Y | X button | SNES X button |
| H | Y button | SNES Y button |
| T | L button | SNES L shoulder |
| R | R button | SNES R shoulder |
| P | Start | Pause menu |
| Right Shift | Select | Menu navigation |

All mappings can be changed in **View → Input Configuration...** (see below) or in `config.json`.

**Note**: All Player 1 keys are on the left side of the keyboard, and all Player 2 keys are on the right side for comfortable simultaneous play. Players 3 and 4 have no keyboard keys by default; use gamepads or bind keys in the Input Configuration dialog.

### Gamepads (Xbox, PlayStation, Switch, ...)

<a id="gamepads-xbox-playstation-switch-"></a>

Gamepads work through SDL's GameController database, so Xbox, PlayStation, Switch Pro and most other USB/Bluetooth controllers use the same standard layout. Controllers are detected when plugged in (also while the emulator runs). Gamepads are assigned to players in connection order: the first gamepad is Player 1, the second Player 2, and so on. Keyboard and gamepad work at the same time.

**Default gamepad layout** (positions on an Xbox pad; same positions on other pads):

| Gamepad | NES / GB / SNES / most systems | N64 |
|---------|--------------------------------|-----|
| D-pad | D-pad | D-pad |
| Left stick | D-pad | Analog stick (proportional) |
| A (bottom) | B | A |
| B (right) | A | Z |
| X (left) | Y | B |
| Y (top) | X | C Up |
| LB / RB | L / R | L / R |
| LT / RT | L / R | Z / R |
| Right stick | - | C buttons |
| Back/View | Select | - |
| Start/Menu | Start | Start |

Some systems have their own layout, see their sections below.

### Input Configuration Dialog

Open **View → Input Configuration...** (or "Configure Buttons..." in the Controller Settings panel):

- Pick the **player** (1-4) and whether the change applies to **all systems** or **only the current system** (systems with their own layout, like N64, start on "only").
- Click a **Keyboard** or **Gamepad** cell and press the key, button, stick direction or trigger to bind. Esc cancels. While a binding is captured the press does not reach the game.
- **Clear** unbinds a button; **Reset to defaults** removes your changes for that player and scope.
- **Use gamepads** turns gamepad input off, and **Dead zone** sets how far a stick must move before it counts (default 0.25).

Changes are saved to `config.json` right away (or to the project when the input source is "Project").

### N64 Controller

| Keyboard | N64 |
|----------|-----|
| Arrow keys | Analog stick (full deflection) |
| T / F / G / H | D-pad up / left / down / right |
| Z / X | A / B |
| A | Z trigger |
| Q / W | L / R |
| I / J / K / L | C up / left / down / right |
| Enter | Start |

With a gamepad the left stick is a real analog stick (scaled to the N64 range of about ±85, with the octagonal gate of the original controller). Controller port 1 is always connected; ports 2-4 are connected when a gamepad is assigned to that player, so games see the right number of players.

### PlayStation Controller

PS1 uses a DualShock in port 1 (port 2 is connected when a gamepad is assigned to player 2). It starts in digital mode like the real controller; press **Analog** (Guide button on the gamepad) to switch to analog mode, unless the game locks the mode.

| Keyboard | Gamepad | PlayStation |
|----------|---------|-------------|
| Arrow keys | D-pad | D-pad |
| X | A (bottom) | Cross |
| Z | B (right) | Circle |
| S | X (left) | Square |
| A | Y (top) | Triangle |
| Q / W | LB / RB | L1 / R1 |
| 1 / 2 | LT / RT | L2 / R2 |
| Left Shift / Enter | Back / Start | Select / Start |
| - | Left / right stick (click) | Left / right stick (L3 / R3) |

In the input configuration dialog the face buttons use SNES names: B = Cross, A = Circle, Y = Square, X = Triangle, L/R = L1/R1.

**Mouse Support**: Mouse input is available for systems that support it (PC, and Atari 2600 games with paddles, a driving controller, a trackball or a mouse). Click the emulator screen to capture the mouse; the cursor is hidden and all movement goes to the emulated mouse. Press **Ctrl+F10** to release it (switching to another window also releases it). Mouse input can be turned off with "Mouse Input Enabled" in the Input pane (`"mouse_enabled"` in `config.json`, on by default), and the sensitivity slider (`"mouse_sensitivity"`, default 1.0) scales the movement.

### PC/DOS Keyboard Input

<a id="pcdos-keyboard-input"></a>

When running PC/DOS programs, the emulator provides full keyboard passthrough by default. This means all keyboard keys are sent directly to the emulated PC, allowing you to type and use DOS programs naturally.

#### Host Modifier Key (PC System Only)

<a id="host-modifier-key-pc-system-only"></a>

To access emulator controls while running a PC program, hold the **Right Ctrl** key (the host modifier) while pressing function keys or using shortcuts. For example:
- **Right Ctrl + F4**: Take screenshot
- **Right Ctrl + Ctrl+P**: Pause/Resume
- **Right Ctrl + Esc**: Exit the emulator

You can also click on the menu bar to access all emulator functions without using the host key.

The host modifier key can be customized in `config.json` by changing the `host_modifier` field (default: `RightCtrl`).

**Without the host modifier**: Function keys are sent to the DOS program
**With the host modifier**: Function keys control the emulator

**Note**: ESC requires the host modifier (Right Ctrl + ESC) to exit the emulator in PC mode.

**Other Systems**: NES, Game Boy, Atari 2600, SNES, and N64 do NOT require the host modifier key for function keys. Press function keys directly to control the emulator.

**Known Limitation**: Some host key + key combinations may be intercepted by your operating system before reaching the emulator. For example, on Windows, Left Ctrl + ESC opens the Start menu and cannot be captured. If you experience issues with your chosen host modifier key:
- Try using `RightCtrl` instead of `LeftCtrl` (default setting)
- Or choose a different modifier key in `config.json` (e.g., `RightAlt`)
- Some OS-level keyboard shortcuts cannot be overridden by applications

#### National Keyboard Layouts (PC)

<a id="national-keyboard-layouts-pc"></a>

Keys reach the emulated PC by their physical position, like a real keyboard. The layout is chosen inside the emulated PC, exactly as on real hardware:

- **DOS**: load KEYB, e.g. `KEYB SV` for Swedish (MS-DOS 6.22: `KEYB SV,,C:\DOS\KEYBOARD.SYS` in `AUTOEXEC.BAT`; FreeDOS: `KEYB SV`). Other layouts: `GR` German, `FR` French, `UK` British, `SU` Finnish, `NO` Norwegian, `DK` Danish, and so on.
- **Windows**: choose the keyboard layout in Setup or Control Panel.

Without KEYB, DOS uses the US layout, so for example the Swedish Å, Ä and Ö keys type `[`, `'` and `;`. AltGr combinations (`@ { [ ] } \ | $`), dead keys (´ ` ¨ ^ ~) and the `< >` key work once KEYB is loaded.

### ColecoVision Controller Input

The ColecoVision controller has a joystick, two side fire buttons and a 12-key keypad (0-9, `*`, `#`). Most games ask for a skill level on the keypad before starting.

| Key | Action | Notes |
|-----|--------|-------|
| Player 1 joystick / A / B | Joystick, left fire, right fire | Uses the Player 1 mapping (default: arrows, Z, X) |
| Player 2 joystick / A / B | Joystick, left fire, right fire | Uses the Player 2 mapping (default: I/J/K/L, U, O) |
| 0-9 (number row) | Keypad 0-9 | Player 1 keypad |
| - | Keypad `*` | Player 1 keypad |
| = | Keypad `#` | Player 1 keypad |

The Player 2 keypad is not mapped yet.

### SG-1000 and SC-3000 Input

| Key | Action | Notes |
|-----|--------|-------|
| Player 1 joystick / A / B | Joystick, left button, right button | Default: arrows, Z, X |
| Player 2 joystick / A / B | Joystick, left button, right button | Default: I/J/K/L, U, O |
| Player 1 Start | PAUSE button on the console | SG-1000 only. Default: Enter |

The SC-3000 also has its [keyboard](systems.md#sg-1000-and-sc-3000), which works at the same time as the joystick keys.

### C64 Input

| Key | Action | Notes |
|-----|--------|-------|
| Player 1 directions / A | Joystick in port 2 | Default: arrows and Z. They type instead while a program waits for text |
| Player 1 B | Space bar | Default: X |
| Player 2 directions / A | Joystick in port 1 | Default: I/J/K/L and U |

All other keys are the [keyboard of the C64](systems.md#c64-commodore-64). **View → Machine** swaps the ports.

### Game & Watch Input

| Game & Watch | Keyboard | Gamepad |
|--------------|----------|---------|
| Game A / Game B | 1 / 2 | Start / Back |
| Time / Alarm | 3 / 4 | LB / RB |
| Direction buttons | Arrow keys | D-pad, left stick |
| Action button | Z | A or B |
| Second / third action button | X / C | X / Y |
| Left hand up / down (models with four corner buttons) | W / S | D-pad, left stick |
| Right hand up / down | Up / Down | Y / A, right stick |
| ACL (restart the chip, keeps its memory) | - | - |

A press on **Game A** or **Game B** starts a game. The right side of a Micro Vs. System is played by player 2.

### Mega Drive Input

Both ports have a pad with six buttons. Older games only see the first three.

| Mega Drive | Keyboard (player 1) | Gamepad |
|------------|---------------------|---------|
| D-pad | Arrow keys | D-pad or left stick |
| A / B / C | Z / X / C | X (left) / A (bottom) / B (right) |
| X / Y / Z | A / S / D | LB / Y (top) / RB |
| Start | Enter | Start/Menu |
| Mode | Q | Back/View |

A few old games do not work with six buttons; hold **Mode** while they start, as on the real pad.

### Atari 2600 Controller Input

| Atari 2600 | Keyboard (Player 1) | Gamepad |
|------------|---------------------|---------|
| Joystick, paddle, dial or trackball | Arrow keys | D-pad or left stick |
| Fire | Z | A (bottom) or RT |
| Second button (Booster Grip, Genesis C) | X | B (right) |
| Third button (Booster Grip) | A | X (left) |
| Game Reset switch (starts most games) | Enter | Start |
| Game Select switch | Left Shift | Back |
| Keypad 0-9, `*`, `#` | 0-9, `-`, `=` | - |

- **Paddles**: click the picture to turn the first paddle with the mouse, with the left button to fire. Ctrl+F10 releases the mouse. Keys and sticks turn it at a speed that depends on how far the stick is moved. A pair of paddles belongs to players 1 and 2.
- **Trackball and mouse** (Trak-Ball, Atari ST mouse, Amiga mouse): choose it in the Machine section of the property pane, then click the picture to roll it with the mouse. The left button fires.
- **Light gun**: point at the picture with the mouse and shoot with the left button. The mouse is not captured. Light gun games are recognized automatically. If shots land beside the pointer, use the game's own calibration, if it has one.
- **Keypad**: in games with a joystick to the left and a keypad to the right (Star Raiders), both belong to player 1.
- The difficulty and black and white switches, and the kind of controller, are in the Machine section of the property pane.

### Atari 5200 Controller Input

The controller has an analog stick, two fire buttons, a 12-key keypad and Start, Pause and Reset. Many games ask you to press Start, or a keypad key, before they begin.

| Atari 5200 | Keyboard (Player 1) | Gamepad |
|------------|---------------------|---------|
| Stick | Arrow keys | Left stick (proportional), D-pad |
| Bottom fire | Z | A, RT |
| Top fire | X | B, LT |
| Start | Enter | Start |
| Pause | Left Shift | Back/View |
| Reset | S | - |
| Keypad 1 / 2 | 1 / 2 | X / Y |
| Keypad 0-9 | 0-9 (number row) | - |
| Keypad `*` / `#` | `-` / `=` | LB / RB |

Up to four controllers are supported. The keypads of players 2-4 have no keyboard keys by default; bind them in the Input Configuration dialog.

### User Interface

The emulator features a menu bar at the top and a status bar at the bottom of the window:

- **Menu Bar** (top, 24px): Access all emulator functions via clickable menus (File, Emulation, State, View, Help)
- **Status Bar** (bottom, 20px): Displays system name, pause/speed state, status messages, FPS, instruction pointer (IP), and CPU cycles

#### Menus

**File Menu:**
- Open ROM... (Ctrl+O) - Load a ROM file
- Open Project... (Ctrl+Shift+O) - Load a .hemu project file
- Save Project... (Ctrl+S) - Save current configuration as .hemu project
- Mount Points... - Manage disk/cartridge mounts (PC system)
- Exit (Esc) - Exit the emulator

**Emulation Menu:**
- Reset (Ctrl+R) - Reset the emulated system
- Pause (Ctrl+P) - Pause emulation
- Resume (Ctrl+P) - Resume emulation
- Speed options: 25%, 50%, 100%, 200%, 400%

**State Menu:**
- Save State Slot 1-5 (Ctrl+1-5) - Save state to slots
- Load State Slot 1-5 (Ctrl+Shift+1-5) - Load state from slots

**View Menu:**
- Take Screenshot (F4) - Capture current frame to PNG
- Inspector - Toggle Inspector panel with debugging tools
- CRT Filter (F11) - Cycle through CRT filter options
- Start/Stop Logging - Enable/disable debug logging to log.txt

**Help Menu:**
- Help (F1) - Show help overlay
- About - Display version info

#### Keyboard Shortcuts

Modern keyboard shortcuts for common actions:

| Shortcut | Action |
|----------|--------|
| Ctrl+O | Open ROM |
| Ctrl+Shift+O | Open Project |
| Ctrl+S | Save Project |
| Ctrl+R | Reset System |
| Ctrl+P | Pause/Resume (toggle) |
| Ctrl+1-5 | Save State (slots 1-5) |
| Ctrl+Shift+1-5 | Load State (slots 1-5) |
| F1 | Help Overlay |
| F4 | Screenshot |
| F11 | CRT Filter |
| Esc | Exit/Close |

**Note on Host Key (PC System Only)**: When running PC/DOS programs, you must hold **Right Ctrl** (or your configured host modifier key) while pressing function keys. This allows function keys to pass through to the DOS program when the host key is not held. Other systems (NES, Game Boy, etc.) do not require the host key for function keys.

### Emulation Speed Control

Access speed control through the **Emulation** menu or press **Ctrl+P** to pause/resume.

Available speed options in the Emulation menu:
- **25%**: Quarter speed for analyzing difficult sections
- **50%**: Half speed for practicing tricky maneuvers
- **100%**: Default speed (typically ~60 FPS for NTSC, ~50 FPS for PAL)
- **200%**: Double speed for skipping slow parts
- **400%**: Ultra fast for grinding or replaying sections quickly

The selected speed is automatically saved and restored when you restart the emulator.

### CRT Filters (F11)

<a id="crt-filters-f11"></a>

Press **F11** to cycle through different CRT (Cathode Ray Tube) display filters that simulate the appearance of classic CRT monitors and TVs. These filters add visual effects to make the emulator output look more authentic to the original hardware experience.

#### Available Filters

**1. None (Default)**
- **Description**: Raw pixel output with no processing
- **Use Case**: When you want sharp, unfiltered pixels
- **Performance**: No overhead

**2. Scanlines**
- **Description**: Simulates the horizontal raster scan lines visible on CRT displays
- **Implementation**: 
  - Darkens every other horizontal line (odd rows)
  - Reduces brightness to 60% on affected rows
  - Even rows remain at full brightness
- **Visual Effect**: Creates horizontal dark lines across the screen
- **Use Case**: For a classic CRT TV look
- **Example**:
  ```
  Row 0: ████████████████ (Full brightness)
  Row 1: ▓▓▓▓▓▓▓▓▓▓▓▓▓▓▓▓ (60% brightness - scanline)
  Row 2: ████████████████ (Full brightness)
  Row 3: ▓▓▓▓▓▓▓▓▓▓▓▓▓▓▓▓ (60% brightness - scanline)
  ```

**3. Phosphor**
- **Description**: Simulates the phosphor glow and color bleeding of CRT screens
- **Implementation**:
  - Blends each pixel with its horizontal neighbors
  - 15% blend ratio with left neighbor (if exists)
  - 15% blend ratio with right neighbor (if exists)
  - Creates soft horizontal glow
- **Visual Effect**: Softens edges and creates a subtle glow between pixels
- **Use Case**: For a softer, more authentic CRT appearance without harsh scanlines
- **Example**: Sharp edges become blurred horizontally, colors bleed slightly into adjacent pixels

**4. CRT Monitor (Full Effect)**
- **Description**: Combines multiple CRT characteristics for the most authentic look
- **Implementation**:
  1. First applies phosphor effect (horizontal color bleeding)
  2. Then applies scanlines with 70% darkness (less aggressive than scanlines-only)
  3. Boosts brightness on non-scanline rows by 5% for contrast
- **Visual Effect**: 
  - Horizontal color bleeding from phosphor
  - Visible but not harsh scanlines
  - Enhanced contrast between scanlines and active rows
- **Use Case**: For the most authentic CRT monitor simulation
- **Performance**: Most intensive filter (processes buffer twice)

#### Technical Details

**Color Processing**:
- All filters work in RGB color space (0xRRGGBB format)
- Filters use floating-point math for blending, then convert back to u8
- Uses `saturating_add` for brightness adjustments to prevent overflow

**Performance Characteristics**:
- **None**: Zero overhead (no processing)
- **Scanlines**: O(n) single pass, simple arithmetic
- **Phosphor**: O(n) single pass, with neighbor lookups and blending
- **CRT Monitor**: O(2n) two passes (phosphor + enhanced scanlines)

Where n = width × height (typically 256 × 240 = 61,440 pixels for NES)

**Filter Application**:
- Filters are applied after frame rendering but before display
- Filters do NOT affect overlays (help, debug, slot selector)
- Filters modify the buffer in-place for efficiency
- Selected filter persists across sessions via config.json

The selected filter is automatically saved and restored when you restart the emulator.

### Video Processing Backends

Hemulator supports two video processing backends that can be selected based on your system capabilities:

#### Software Renderer (Default)

<a id="software-renderer-default"></a>
- **Description**: CPU-based rendering using traditional software algorithms
- **Availability**: Always available, no GPU required
- **CRT Filters**: Implemented in software, applied to frame buffer in memory
- **Performance**: Suitable for all systems, including those without GPU acceleration
- **Compatibility**: Maximum compatibility across all platforms
- **Configuration**: Set `"video_backend": "software"` in `config.json`

#### OpenGL Renderer (Optional)

<a id="opengl-renderer-optional"></a>
- **Description**: GPU-accelerated rendering using OpenGL and GLSL shaders
- **Availability**: Only available in builds compiled with `--features opengl`
- **CRT Filters**: Implemented as GLSL shaders, executed on GPU
- **Performance**: Better performance on systems with capable GPUs, especially for high-resolution displays
- **Shader Effects**:
  - All CRT filters (None, Scanlines, Phosphor, CRT Monitor) implemented as fragment shaders
  - Dynamic shader compilation based on selected filter
  - Real-time switching without restart
- **Configuration**: Set `"video_backend": "opengl"` in `config.json`
- **Requirements**: 
  - OpenGL 3.3+ compatible GPU
  - Proper graphics drivers installed
  - Build compiled with OpenGL support

#### Choosing a Backend

**Use Software Renderer if:**
- You want maximum compatibility
- Your system doesn't have a GPU or has limited GPU support
- You're running on older hardware
- You're experiencing issues with OpenGL drivers

**Use OpenGL Renderer if:**
- Your system has a capable GPU
- You want better performance, especially at higher resolutions
- You're interested in future shader-based enhancements
- Your build includes OpenGL support

**Switching Backends:**
1. Exit the emulator
2. Open `config.json` in a text editor
3. Change `"video_backend"` to either `"software"` or `"opengl"`
4. Save the file
5. Restart the emulator

The video backend setting is independent of the CRT filter selection - all filters work with both backends, though the OpenGL backend implements them as shaders for better performance.

### Screenshots (F4)

<a id="screenshots-f4"></a>

Press **F4** at any time to capture the current frame and save it as a PNG image.

Screenshots are automatically saved to:
```
screenshots/<system-name>/YYYYMMDDHHMMSSRRR.png
```

Where:
- `<system-name>` is the emulated system (e.g., `nes`, `atari2600`, `gameboy`, `pc`)
- `YYYYMMDDHHMMSS` is the current date and time (Year, Month, Day, Hour, Minute, Second)
- `RRR` is a random 3-digit number (000-999) to prevent filename collisions

**Examples:**
- `screenshots/nes/20231215143022456.png` - NES screenshot from Dec 15, 2023 at 2:30:22 PM
- `screenshots/atari2600/20231215143025789.png` - Atari 2600 screenshot from Dec 15, 2023 at 2:30:25 PM

The `screenshots` directory will be created automatically in the same folder as the emulator executable.

### Window Management

The emulator window can be resized freely by dragging the window edges or maximizing the window. The window maintains the correct aspect ratio while stretching to fill the available space. The window size is automatically remembered between sessions.


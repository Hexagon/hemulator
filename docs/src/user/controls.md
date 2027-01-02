---
title: "Controls"
seo_title: "Hemulator Controls, Gamepads and Keyboard Mapping"
description: "Default keyboard and gamepad controls for every system in Hemulator, how to remap them, and how to use national keyboard layouts in DOS."
parent: "User Manual"
nav_order: 2
---

# Controls

### Multi-Player Support

Hemulator supports up to 4 players for systems that support multiple controllers, and 5 on the PC Engine. By default, Player 1 and Player 2 are mapped to the keyboard.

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

**Note**: Players 3 to 5 have no keyboard keys by default; use gamepads or bind keys in the Input Configuration.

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

### Input Configuration

Click the icon with the gamepad at the left edge, or choose **View → Input Configuration...**. The panel beside the picture opens, so you can try the buttons in the game at once:

- Pick the **player** (1-5) and whether the change applies to **all systems** or **only the current system** (systems with their own layout, like N64, start on "only").
- Click a **Keyboard** or **Gamepad** cell and press the key, button, stick direction or trigger to bind. Esc cancels. While a binding is captured the press does not reach the game.
- The **X** unbinds a button; **Reset to defaults** removes your changes for that player and scope.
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

**Light gun**: choose **Light gun (GunCon)** under **View → Machine → Controller 1**, and only for games made for it. Point at the picture with the mouse and shoot with the left button. L1 shoots beside the screen, which loads the gun in most games. Start and Cross are its two side buttons.

In the input configuration the face buttons use SNES names: B = Cross, A = Circle, Y = Square, X = Triangle, L/R = L1/R1.

**Mouse Support**: Mouse input is available for systems that support it (PC, Atari 2600 games with paddles, a driving controller, a trackball or a mouse, the C64 with a mouse or paddles, the MSX and the PC Engine with a mouse, the Atari 800 with paddles, the Atari 5200 with a trackball, the NES with an Arkanoid controller, the Atari 7800 with paddles, a trackball, a driving controller or a mouse, the ColecoVision with a steering wheel or a Roller Controller, and the Master System with a paddle; choose it under **View → Machine**). Click the emulator screen to capture the mouse; the cursor is hidden and all movement goes to the emulated mouse. Press **Ctrl+F10** to release it (switching to another window also releases it). Mouse input can be turned off with "Mouse Input Enabled" under **View → Controller Settings** (`"mouse_enabled"` in `config.json`, on by default), and the sensitivity slider (`"mouse_sensitivity"`, default 1.0) scales the movement. The speed does not depend on the size of the window. In Windows and other systems on the PC, 1.0 is about right for a mouse with 800 counts to the inch (DPI): lower it for one with more, and raise it for one with less. Windows can also speed up fast movements by itself, which its Control Panel turns off.

### PC/DOS Keyboard Input

<a id="pcdos-keyboard-input"></a>

When running PC/DOS programs, the emulator provides full keyboard passthrough by default. This means all keyboard keys are sent directly to the emulated PC, allowing you to type and use DOS programs naturally.

To send **Ctrl+Alt+Delete** without the host operating system intercepting it, choose **Emulation → Send Ctrl+Alt+Delete**, or find the same command in the command palette. It sends a press and release of the keys to the active PC; the guest operating system decides what to do. If the machine is paused, resume it to process the input.

#### Host Modifier Key (Computers)

<a id="host-modifier-key-pc-system-only"></a>

Computers with a keyboard get every key press. To use a [keyboard shortcut](#keyboard-shortcuts) while one is running, hold **Right Ctrl** (the host modifier) in place of **Ctrl**. For example:
- **Right Ctrl + F4**: Take a screenshot
- **Right Ctrl + P**: Pause or resume
- **Right Ctrl + S**: Save the project

The menus show the keys that work for the running system, and everything can be reached from the menus as well.

The host modifier key can be changed in `config.json` with the `host_modifier` field (default: `RightCtrl`).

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

The SC-3000 also has its [keyboard](systems/sg-1000.md#sc-3000-keyboard), which works at the same time as the joystick keys.

### MSX Input

| Key | Action | Notes |
|-----|--------|-------|
| Player 1 joystick / A / B | Joystick in port 1, trigger A, trigger B | Default: arrows, Z, X |
| Player 2 joystick / A / B | Joystick in port 2, trigger A, trigger B | Default: I/J/K/L, U, O |

The [keyboard](systems/msx.md#keyboard) works at the same time. The arrow keys are also the cursor keys.

### Atari 400/800, XL and XE Input

| Key | Action | Notes |
|-----|--------|-------|
| Player 1 joystick / A | Joystick in port 1, fire | Default: arrows, Z or left Alt |
| Player 2 joystick / A | Joystick in port 2, fire | Default: I/J/K/L, U |
| F2 / F3 / F4 | OPTION / SELECT / START | On a gamepad: B, Back, Start |
| F5 | RESET | |

The 400 and 800 have four ports. The [keyboard](systems/atari-800.md#keyboard) works at the same time.

### C64 Input

| Key | Action | Notes |
|-----|--------|-------|
| Player 1 directions / A | Joystick in port 2 | Default: arrows and Z. They type instead while a program waits for text |
| Player 1 B | Space bar | Default: X |
| Player 2 directions / A | Joystick in port 1 | Default: I/J/K/L and U |

All other keys are the [keyboard of the C64](systems/c64.md#keyboard). **View → Machine** swaps the ports.

With a **1351 mouse** or **paddles** in a port (**View → Machine → Control port 1** and **2**), click the picture to
move them with your mouse, and press Ctrl+F10 to release it:

- **Mouse**: both buttons work. The player's directions move it too, and A and B are its buttons.
- **Paddles**: your mouse turns the first paddle, with the left button to fire. Directions left and right turn it at a speed that depends on how far a stick is moved, and A fires. A pair of paddles belongs to two players.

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

On the handhelds by Konami and Tiger, **Game A** is Start, **Game B** is Select or Pause, **Time** turns the power off and **Alarm** the sound. Where those by Konami have two sticks, the action buttons are the right one. Some by Tiger have a fourth action button, the one of a pad that is Y.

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

### Saturn Controller Input

| Saturn | Keyboard (player 1) | Gamepad |
|--------|---------------------|---------|
| D-pad | Arrow keys | D-pad |
| A / B / C | Z / X / C | X (left) / A (bottom) / B (right) |
| X / Y / Z | A / S / D | LB / Y (top) / RB |
| L / R | Q / W | LT / RT |
| Start | Enter | Start/Menu |
| Analog stick | - | Left stick |

Port 1 has a control pad with digital buttons. The first time you move the left stick, it becomes a 3D Control Pad with analog stick and triggers, until you open the game again. Leave the stick alone in games that do not support it. Port 2 is connected when a gamepad is assigned to player 2.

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
- **Trackball and mouse** (Trak-Ball, Atari ST mouse, Amiga mouse): choose it under **View → Machine**, then click the picture to roll it with the mouse. The left button fires.
- **QuadTari**: an adapter for two joysticks in a port, for homebrew games with up to four players. Players 1 and 2 are on the left one. Games that name it are recognized; choose it under **View → Machine** for others.
- **Light gun**: point at the picture with the mouse and shoot with the left button. The mouse is not captured. Light gun games are recognized automatically. If shots land beside the pointer, use the game's own calibration, if it has one.
- **Keypad**: in games with a joystick to the left and a keypad to the right (Star Raiders), both belong to player 1.
- The difficulty and black and white switches, and the kind of controller, are under **View → Machine**.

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

Up to four controllers are supported. The keypads of players 2-4 have no keyboard keys by default; bind them in the Input Configuration.

### Atari 7800 Controller Input

| Atari 7800 | Keyboard (Player 1) | Gamepad |
|------------|---------------------|---------|
| Joystick | Arrow keys | D-pad or left stick |
| Left button (fire) | Z | A (bottom) |
| Right button | X | B (right) |
| Reset (starts most games) | Enter | Start |
| Select | Left Shift | Back |
| Pause | A | Y (top) |

Choose either port's controller under **View → Machine**. Each pair of paddles counts as two players; turn with left/right and fire with the first button. Click the picture to turn the first paddle with the mouse (Ctrl+F10 releases it). For a keypad use the number row, with Minus for * and Equals for #; bind separate keys in Controller Settings for two keypads. Reset, Select and Pause are on the console and belong to player 1.

### PC Engine Controller Input

| PC Engine | Keyboard (Player 1) | Gamepad |
|-----------|---------------------|---------|
| D-pad | Arrow keys | D-pad or left stick |
| I / II | Z / X | B (right) / A (bottom) |
| Select | Left Shift | Back |
| Run (starts most games) | Enter | Start |
| III / IV | S / A | X (left) / Y (top) |
| V / VI | Q / W | LB / RB |

Buttons III to VI need the pads with six buttons, under **View → Machine**. With 3 buttons, III is Select or Run.

Up to five pads are supported. Players 3 to 5 have no keys by default; use gamepads, or bind keys in the Input Configuration.

With the **mouse** (**View → Machine → Mouse**), click the picture to move it with yours, and press Ctrl+F10 to release it. The left button is II, the right one I. Run and Select are those of the pad that it replaces.

### PC Joystick

A gamepad is a joystick on the game port of the PC. The keyboard belongs to the PC, so the joystick has no keys by default; bind some in the Input Configuration if you want to.

| PC | Gamepad |
|----|---------|
| Joystick | Left stick or D-pad |
| Button 1 | A (bottom) or right trigger |
| Button 2 | B (right) or left trigger |
| Button 3 | X (left) |
| Button 4 | Y (top) |

The second gamepad is joystick 2, which has two buttons. It takes the place of buttons 3 and 4 of the first one. Many DOS games ask you to calibrate the joystick before you play.

### User Interface

The window has a menu bar at the top and a status bar at the bottom. [The Window](configuration.md#the-window) describes the rest.

- **Menu Bar**: The menus File, Emulation, View and Help, and a search field for commands, systems, filters and recent games
- **Status Bar**: Messages, [how the system is emulated](systems/emulation-methods.md) (point at it for details), and FPS

#### Menus

**File Menu:**
- New Project - Start a system, or **Auto Detect from ROM...** (Ctrl+O) to open a game file
- New Machine... - Choose a system and its settings before it starts
- New PC... - Set up a [PC for DOS or Windows](systems/pc.md#set-up-a-pc), with a hard disk
- Library (Ctrl+L) - Recent games, and those in your folders
- New Tab (Ctrl+T) - A tab for another machine
- Close Machine - Close the active machine
- Recent Files - Games and projects opened before
- Open Project... (Ctrl+Shift+O) - Load a .hemu project file
- Save Project... (Ctrl+S) - Save the current configuration as a .hemu project
- Import Package... - Unpack a [package](configuration.md#packages-hemupack) and open its project
- Export as Package... - Save the machine and its files as one file
- Settings (Ctrl+,) - Display, sound, input and window
- Exit - Exit the emulator

**Emulation Menu:**
- Reset (Ctrl+R) - Reset the emulated system
- Send Ctrl+Alt+Delete (PC only) - Send the combination straight to the guest keyboard
- Press Power Button (PC only) - Ask the operating system to shut down, if it uses ACPI
- Pause / Resume (Ctrl+P)
- Step - Run one frame while paused
- Eject Cartridge - For systems with a single slot
- Speed - 25%, 50%, 100%, 200% or 400%
- Sound - Volume, and Mute (Ctrl+M). Both are remembered. All systems play about equally loud at the same volume
- Save State - Slot 1-5 (Ctrl+1 to Ctrl+5)
- Load State - Slot 1-5 (Ctrl+Shift+1 to Ctrl+Shift+5)

**View Menu:**
- Scaling - Original, Fit or Stretch. Fit gives the picture the proportions it had on a TV or monitor, unless **Square Pixels** in the same menu is on
- Filters - Look of an old screen (F11 for the next one)
- Fullscreen, and Fullscreen with GUI - Without or with the menus. Without them only the picture is shown; press Ctrl+F11 to leave, or move the mouse to the top of the screen to reach the menus. If the emulated computer has the mouse, press Ctrl+F10 first
- Command Palette... (Ctrl+Shift+P) - Search for a command, a system, a filter or a recent game, and press Enter
- Use the Window with the Keyboard (F6) - Give the keys to the window instead of the machine
- Side Panel (Ctrl+B) - The panel to the left of the picture: the machine, its save states, the debugger or the input configuration
- Inspector (Ctrl+J) - Panel with debugging tools
- Inspector Beside the Picture - Put it to the right of the picture instead of below
- Mount Points, Machine, Controller Settings and Metrics - Parts of the side panel. A mark shows the open ones
- Input Configuration... - Keys and gamepad buttons
- Screenshot (F4) - Save the picture as PNG

**Help Menu:**
- User Manual (F1) - Open this manual in the browser
- Open Data Folder - The folder with settings, saved games, screenshots and printouts
- About - Version information

#### Keyboard Shortcuts

<a id="keyboard-shortcuts"></a>

| Shortcut | Action |
|----------|--------|
| Ctrl+O | Open a game |
| Ctrl+Shift+O | Open a project |
| Ctrl+S | Save the project |
| Ctrl+R | Reset |
| Ctrl+P | Pause or resume |
| Ctrl+M | Mute |
| Ctrl+Shift+P | Command palette |
| Ctrl+B | Show or hide the side panel |
| Ctrl+J | Show or hide the inspector |
| F6 | Use the window with the keyboard: Tab goes on, Enter chooses, Esc gives the keys back to the machine |
| Ctrl+, | Settings |
| Ctrl+L | Library |
| Ctrl+T | New tab |
| Ctrl+Page Down, Ctrl+Page Up | Next machine, previous machine |
| Tab (hold) | Run at 400% |
| Ctrl+1 to Ctrl+5 | Save state in slot 1-5 |
| Ctrl+Shift+1 to Ctrl+Shift+5 | Load state from slot 1-5 |
| F1 | User manual |
| F4 | Screenshot |
| F11 | Next filter |
| Ctrl+F11 | Fullscreen with menus, without menus, off. Works on every system, with either Ctrl key |
| Esc | Leave fullscreen without menus. On systems with a keyboard Esc goes to the emulated computer: use Ctrl+F11 |

On the PC, C64, SC-3000, MSX and Atari 800 hold **Right Ctrl** (the host modifier) instead of Ctrl, also for F1 and F4, and together with Tab. There F11 goes to the emulated computer; pick filters in the View menu.

### Emulation Speed Control

Access speed control through the **Emulation** menu or press **Ctrl+P** to pause/resume. Hold **Tab** to run at 400% for as long as you like, unless Tab is bound to a button of the game.

Available speed options in the Emulation menu:
- **25%**: Quarter speed for analyzing difficult sections
- **50%**: Half speed for practicing tricky maneuvers
- **100%**: Default speed (typically ~60 FPS for NTSC, ~50 FPS for PAL)
- **200%**: Double speed for skipping slow parts
- **400%**: Ultra fast for grinding or replaying sections quickly

The emulator always starts at 100%, and resumes at the speed it had before a pause.

### Display Filters (F11)

<a id="crt-filters-f11"></a>

Press **F11** for the next filter, or pick one under **View → Filters**. The filters imitate old screens:

| Filter | Look |
|--------|------|
| None (default) | Raw pixels |
| Phosphor Persistence | Light fades out over a few frames like on a CRT. Reduces flicker of sprites that are drawn every other frame |
| Sony Trinitron | Sharp color CRT with scan lines, vertical phosphor stripes and vivid colors |
| Sony PVM | Studio monitor: very sharp, with clear dark gaps between the lines and neutral colors |
| Commodore 1702 | Softer color CRT monitor with scan lines and dots of phosphor |
| VGA Monitor | PC monitor of the 1990s: small text stays readable, with a fine phosphor mask, a weak glow and hardly any scan lines |
| Arcade Monitor | Bright color CRT of an arcade cabinet, with a coarse slot mask, vivid colors and a weak glow |
| IBM 5151 | Green monochrome PC monitor with a long afterglow |
| Amber Monitor | Amber monochrome PC monitor of the 1980s with a short afterglow |
| Atari SM124 | Sharp black and white monitor of the Atari ST |
| Plasma Display | Orange gas plasma screen of an early portable PC, with dark gaps between the pixels |
| Composite TV | Color TV on the yellow cable: colors bleed, and dots crawl along their edges |
| Antenna TV | Color TV with a weak signal: soft picture, snow and a ghost to the right |
| VHS Tape | Worn video tape: smeared colors, noise, unsteady lines and a torn edge at the bottom |
| RCA Victor | Blurred black and white TV with clear scan lines and dark corners |
| Sharp LCD | Early black and white LCD: slow, with low contrast and gaps between the pixels |
| Game Boy | Slow LCD with four shades of green. Pictures with more shades get dot patterns |
| Game Boy Pocket | Four shades of grey, faster and with more contrast |
| Game Boy Color | Pale color LCD without light. Also for the first Game Boy Advance |
| Game Gear | Slow and slightly blurred color LCD with backlight |
| DSTN Laptop | Color laptop of the 1990s: slow and pale, with faint shadows above and below things |
| Virtual Boy | Red LEDs on pure black |

The selected filter is automatically saved and restored when you restart the emulator.

The GPU draws the filters at the resolution of the window. Scan lines and phosphor need room: they show best when each pixel of the game is at least three pixels of the window, so use a large window or fullscreen. In a small window they fade out. They are also weaker in the brightest parts of the picture, as on a real tube.

The filters of TVs and of the Game Boy suit consoles. Small text of a PC is hard to read with them, as it was then.

Without a filter the picture has sharp pixels. In a window that is not a whole multiple of the picture, the edges between pixels are blended so that all pixels look equally large.

**View → Metrics** shows the GPU after **Display**. If it says `llvmpipe` or another program that draws on the CPU, install the driver of your graphics card.

### Screenshots (F4)

<a id="screenshots-f4"></a>

Press **F4** (**Right Ctrl + F4** on the PC, C64, SC-3000, MSX and Atari 800) to capture the current frame and save it as a PNG image. Without a filter the image has the resolution of the system. With a filter it looks as in the window and has the same size.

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

The `screenshots` folder is in the [data folder](configuration.md#settings-file-config-json), and is created automatically. **Help → Open Data Folder** opens it.

### Window Management

The emulator window can be resized freely by dragging the window edges or maximizing the window. The picture fills the available space with the proportions it had on a TV or monitor. **View → Scaling** has other choices: Square Pixels, Original (one pixel of the window for each pixel of the system) and Stretch. The window size is remembered between sessions. An open project has a window size of its own, which **File → Save Project** saves.


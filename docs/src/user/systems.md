---
title: "Supported Systems"
seo_title: "Hemulator Supported Systems and Compatibility"
description: "Status, file formats and known limitations of all 19 systems in Hemulator, from NES, SNES and N64 to PS1, Atari 5200, SC-3000 and PC/DOS."
parent: "User Manual"
nav_order: 5
---

# Supported Systems

This emulator supports 19 different retro gaming systems. **NES, SMS, Game Gear, Game Boy, CHIP-8, Atari 2600, Atari 5200 and SG-1000 emulation are fully working**; Game Boy Color, GBA, SNES, ColecoVision, C64, MSX, Mega Drive, N64, PS1, Game & Watch and PC/DOS are functional. The Atari 7800 is in development.

If a game does not run as it should, please [report it](https://github.com/Hexagon/hemulator/issues/new?template=bug_report.yml).

*Status last reviewed: December 24, 2026.*

| System | Status | What Works | What's Missing | Recommended For |
|--------|--------|------------|----------------|-----------------|
| **NES** | ✅ Fully Working | Cycle-accurate CPU/PPU/APU, 54 mappers, 84/92 accuracy test ROMs | A few PPU/DMA edge cases | Playing NES games |
| **Atari 2600** | ✅ Fully Working | Cycle-accurate CPU, TIA and RIOT, nearly all cartridge types incl. Pitfall II, Supercharger and ARM-based homebrew (DPC+, CDF), joysticks, paddles, keypads, driving controller, light gun, trackball, NTSC/PAL, save states | A few rare boards and controllers | Playing Atari 2600 games |
| **Atari 5200** | ✅ Fully Working | Cycle-accurate CPU, ANTIC, GTIA and POKEY (Acid5200 47/47), all common cartridge types, analog sticks, keypads, 4 players, save states; no BIOS needed | Trackball | Playing Atari 5200 games |
| **Atari 7800** | 🚧 In Development | 6502C, MARIA with all graphics modes, TIA and POKEY sound, common cartridge types, two-button joysticks, NTSC and PAL, save states; no BIOS needed | Not yet checked with games; High Score Cart, light gun and other controllers, boards of recent homebrew | Trying Atari 7800 games |
| **CHIP-8** | ✅ Fully Working | CHIP-8, CHIP-48, SUPER-CHIP, XO-CHIP | - | Playing CHIP-8 programs |
| **Game Boy** | ✅ Fully Working | Cycle-accurate CPU, PPU and APU (Mooneye and blargg tests for this model pass); MBC1/2/3/5/7, MMM01, HuC1, HuC3, camera cartridge; saves and clock on disk, save states | Link cable, MBC6, TAMA5, Super Game Boy | Playing GB games |
| **Game Boy Color** | ✅ Functional | Same core with double speed, HDMA, colour palettes for games of both kinds, saves and clock on disk, save states | Link cable, infrared port | Playing GBC games |
| **GBA** | ✅ Functional | ARM7TDMI CPU, PPU (all 6 modes), sound, DMA, timers, sprites, blending, save states | Link cable | Most games playable |
| **Game & Watch** | ✅ Functional | 79 Nintendo and Elektronika handhelds from MAME ROM sets, `.gw` files, melodies, save states | Case artwork, colors of panorama and tabletop games | Playing Game & Watch games |
| **SMS** | ✅ Fully Working | Z80 CPU, VDP, PSG, ROM banking, save states | Some edge cases | Playing SMS games |
| **Game Gear** | ✅ Fully Working | SMS core, 160×144 viewport, 12-bit CRAM, stereo sound, GG I/O ports, save states | Some edge cases | Playing Game Gear games |
| **ColecoVision** | ✅ Functional | Z80, TMS9918A, SN76489 audio, keypad, MegaCart, save states; games run with real BIOS | Player 2 keypad, expansion modules, special controllers; BIOS required | Playing ColecoVision games |
| **C64** | ✅ Functional | Cycle-accurate CPU, VIC-II, SID (6581/8580) and CIAs; 1541 disk drive (D64, G64), tapes (TAP, WAV), cartridges incl. freezers and EasyFlash, REU, GeoRAM, keyboard, joysticks, paddles, 1351 mouse, five PAL/NTSC models, save states | C64 ROMs required; second drive, some cartridge types | Playing C64 software |
| **SG-1000 / SC-3000** | ✅ Fully Working | Joysticks, PAUSE, cartridge RAM and banked homebrew; SC-3000 computer with keyboard and tape (BASIC loads and saves), save states | Disk station, printer, pen for the graphic board | Playing SG-1000 games, SC-3000 BASIC |
| **MSX / MSX2** | ✅ Functional | Z80A, TMS9918A or V9938, AY-3-8910, Konami SCC and Sound Cartridge, MSX-MUSIC (FM-PAC), 19 cartridge mappers, save RAM on disk, two cartridge slots, 512 KB RAM and clock in the MSX2, keyboard, 2 joysticks, mouse, tapes (CAS, WAV), two disk drives (DSK), BASIC on the MSX, three regions, save states; no BIOS needed | Printer; BASIC on the MSX2 needs a real BIOS | Playing MSX cartridges, tapes, disks and homebrew |
| **Mega Drive** | ✅ Functional | 68000, Z80, VDP, YM2612 and PSG on one master clock; pads with 3 and 6 buttons, save RAM on disk, bank switching, NTSC and PAL, save states | EEPROM saves, multitap, light guns, Master System mode, Mega-CD and 32X | Playing Mega Drive games and demos |
| **SNES** | ✅ Functional | CPU, all PPU modes 0-7, sprites, DMA/HDMA, clock-accurate SPC700+S-DSP stereo audio, Super FX (GSU) | SA-1 and other enhancement chips | Playing most games with audio |
| **N64** | ✅ Functional | LLE CPU, RSP, pixel-accurate RDP, audio, controllers (keyboard + analog gamepad), cartridge and Controller Pak saves on disk, save states; CPU/RSP JIT; n64-systemtest 3721/3721 | Full speed in heavy scenes on slower computers, VI filters, Rumble/Transfer Pak | Playing N64 games on a fast computer |
| **PS1** | ✅ Functional | MIPS R3000A CPU, GTE and GPU checked with Amidog's and krom's test programs, picture drawn line by line, DMA, timers, CD-ROM (CUE/BIN/ISO), pad/DualShock, memory cards, SPU audio with CD-DA/XA, MDEC video decoder, save states, PS-X EXE side-loading; BIOS required | Not every game runs yet; no multitap, mouse or light guns, XA emphasis, rumble | Games, demos and homebrew |
| **PC/DOS** | ✅ Functional | 8086–80386 CPU (protected mode, paging, virtual-8086 mode), CGA/EGA/VGA, keyboard with national layouts (å/ä/ö via KEYB), serial mouse, floppy controller, IDE hard disk and CD-ROM drive, PC speaker, disk images created and saved from the GUI; MS-DOS 6.22, FreeDOS, EMM386, Windows 3.1 (standard and 386 enhanced mode), Small Linux, Windows 95 (Setup and desktop) | Sound cards, 256-color Super VGA | Running DOS, Windows 3.1, Windows 95, early Linux |

## Emulation Methods

How each system is emulated. **LLE** (low-level): the hardware is modelled and the original code and firmware run on it. **HLE** (high-level): the emulator implements a component's behaviour or firmware itself. **Stub**: not emulated yet. **Interpreter / JIT**: how guest code is executed (JIT recompiles hot code to native code). The GUI shows the same information for the running system in the status bar (hover for details) and under Metrics in the property pane.

| System | CPU execution | Emulated at low level | High level / not yet emulated |
|--------|---------------|-----------------------|-------------------------------|
| **NES** | Interpreter | 2A03 CPU (cycle-accurate), PPU, APU, mappers | – |
| **Game Boy / Game Boy Color** | Interpreter | LR35902, PPU (dot by dot), APU, timer, DMA, bank controllers | HLE boot ROM (sets the state after it, no logo) unless a real one is mounted |
| **GBA** | Interpreter | ARM7TDMI, PPU, APU, DMA | HLE BIOS (SWI calls implemented by the emulator) |
| **CHIP-8** | Interpreter | CHIP-8 VM (no real hardware) | – |
| **SMS / Game Gear** | Interpreter | Z80, VDP, SN76489 | Real BIOS optional; built-in HLE BIOS otherwise |
| **Game & Watch** | Interpreter | SM500, SM5A, SM510, SM511 or SM512 with divider, buzzer or melody generator; LCD segments | – |
| **ColecoVision** | Interpreter | Z80, TMS9918A, SN76489, real BIOS (required) | – |
| **SG-1000 / SC-3000** | Interpreter | Z80, TMS9918A, SN76489AN, 8255 PPI (SC-3000) | – |
| **MSX / MSX2** | Interpreter | Z80A, TMS9918A or V9938 (with its commands), AY-3-8910 or YM2149, 8255 PPI, RP5C01 clock, cartridge mappers, Konami SCC, cassette, YM2413, WD2793 disk interface; built-in C-BIOS and zerobas or a real BIOS | – |
| **Atari 2600** | Interpreter | 6507, TIA, RIOT (cycle-accurate), cartridge hardware incl. DPC and the ARM7TDMI of DPC+/CDF | HLE Supercharger BIOS (loads are instant) and DPC+/CDF driver |
| **Atari 5200** | Interpreter | 6502C, ANTIC, GTIA, POKEY (cycle-accurate), BIOS (built-in Altirra replacement ROM or a real one) | – |
| **Atari 7800** | Interpreter | 6502C, MARIA, TIA sound, RIOT, POKEY on cartridges, real BIOS (optional) | Without a BIOS, cartridges start at once |
| **C64** | Interpreter | 6510, VIC-II, SID, CIAs (cycle-accurate), 1541 with its own 6502, real KERNAL, BASIC and character ROMs (required) | HLE disk loading (first program only) without a 1541 ROM |
| **Mega Drive** | Interpreter | 68000 (with prefetch), Z80, VDP (each memory access in its slot), YM2612, SN76489, pads with three and six buttons | – |
| **SNES** | Interpreter | 65C816, PPU, SPC700, S-DSP, Super FX (GSU) | HLE: DSP-1; Stub: SA-1 CPU |
| **N64** | JIT for CPU and RSP (Cranelift, x86-64/AArch64), interpreter on other hosts | VR4300, RSP running game microcode, pixel-accurate RDP, VI, AI | HLE PIF boot (IPL1/IPL2); the cartridge's IPL3 runs |
| **PS1** | Interpreter | R3000A, GTE, GPU, SPU, MDEC, real BIOS (required for discs) | HLE CD-ROM controller (command-level model of its firmware) |
| **PC/DOS** | Interpreter (keeps decoded instructions on the 386 and later) | 8086–80386, CGA/EGA/VGA, chipset (PIC, PIT, DMA, FDC, KBC, RTC), IDE with an ATAPI CD-ROM drive | HLE BIOS and video BIOS (a real BIOS ROM can be mounted), built-in XMS/DPMI host |

### NES (Nintendo Entertainment System)

<a id="nes-nintendo-entertainment-system"></a>

**Status**: ✅ Fully Working  
**Coverage**: most NES games (54 mappers); 84 of 92 text-reporting test ROMs from nes-test-roms pass

The emulator supports these cartridge boards:

| Mapper | Board |
|--------|-------|
| 0 | NROM, Family BASIC |
| 1, 155 | MMC1 (SxROM) |
| 2, 94, 180 | UxROM and its variants |
| 3, 185 | CNROM, also with copy protection |
| 4, 118, 119 | MMC3 (TxROM, TxSROM, TQROM) |
| 5 | MMC5 (ExROM), with its sound |
| 7 | AxROM |
| 9, 10 | MMC2 and MMC4 |
| 11, 144 | Color Dreams |
| 13 | CPROM |
| 21, 22, 23, 25 | Konami VRC2 and VRC4 |
| 24, 26 | Konami VRC6, with its sound |
| 30 | UNROM 512 (homebrew; saving to flash is missing) |
| 34 | BNROM |
| 66, 140 | GxROM, Jaleco JF-11 and JF-14 |
| 69 | Sunsoft FME-7 (the sound of the 5B is missing) |
| 70, 152 | Bandai 74161/32 |
| 71, 232 | Camerica, Quattro |
| 72, 86, 87, 92, 101 | Jaleco boards with simple logic (samples that some play are missing) |
| 73, 75 | Konami VRC3 and VRC1 |
| 76, 88, 95, 154, 206 | Namco 108 family |
| 78, 97 | Irem and Jaleco boards with simple logic |
| 79, 113, 146, 148 | NINA-03/06, HES, Sachen |
| 89, 93, 184 | Sunsoft-1 and Sunsoft-2 |

A cartridge with another board is refused with a message that names its mapper.

**ROM Format**: iNES (.nes files) - automatically detected

**Features**:
- Full PPU (video) and APU (audio) emulation
- Save states (**State** menu)
- Battery saves for cartridges whose header has the battery flag, kept in `saves/<rom_hash>/saveram.srm`
- NTSC and PAL timing modes (auto-detected)
- Controller support with customizable key mappings

**Known Limitations**:
- **Timing Model**: CPU, PPU and APU are cycle-accurate (NMI hijacking, OAM DMA alignment, DMC). Background/sprite content is still fetched per scanline, so mid-scanline scroll or bank changes show on the next line
- **Remaining test ROM failures**: OAMDATA reads during sprite evaluation, DMC DMA bus conflicts, odd-frame dot skip edge case (see TODO.md)
- **Unsupported boards**: games with, for example, Namco 129/163, Konami VRC7, Bandai FCG, Taito or Irem G-101/H3001 boards do not start

### Atari 2600

**Status**: ✅ Fully Working  
**Coverage**: Nearly all games

**ROM Format**: Raw binary (.a26, .bin). The cartridge type is found by looking at the contents.

**Features**:
- CPU, TIA and RIOT emulated clock by clock, so effects made while the line is drawn come out right
- Sound with both channels
- Cartridges: 2-4 KB, F8/F6/F4 with and without RAM, FA, FA2, FE, E0, E7, F0, EF, DF, BF, 3F, 3E, 3E+, CommaVid, DPC (Pitfall II), Supercharger tape images, multicarts, several rare boards, and the ARM-based DPC+, CDF, CDFJ and CDFJ+ of newer homebrew games
- Joystick, paddles, keypad, driving controller, Booster Grip, Genesis pad, light gun, trackball, Atari ST and Amiga mouse
- NTSC and PAL, chosen by the number of lines the game draws
- Save states (**State** menu)

**Settings**: The Machine section of the property pane (View menu) has the controllers, the television standard, the difficulty switches and the black and white switch. Paddles, keypads and light guns are recognized automatically in almost all games; choose them there if a game does not react. Trackballs and mice must always be chosen. Reset and Select are buttons, see [Controls](controls.md#atari-2600-controller-input).

**Known Limitations**:
- A few rare boards (4A50, CTY, TVBoy, ELF, BUS, MovieCart) do not work
- Light gun shots can land a few pixels beside the pointer
- No SaveKey or voice units
- Flickering objects are how the games work: the console can only show a few at a time. The **Phosphor Persistence** display filter blends the frames like an old television

### CHIP-8

**Status**: ✅ Fully Working  
**Coverage**: CHIP-8 of the COSMAC VIP (also with two pages, 64x64), CHIP-48, SUPER-CHIP and XO-CHIP

**Program Format**: .ch8 or .c8 files, up to 65,024 bytes

**Features**:
- The right interpreter for each program. The members of the CHIP-8 family treat some instructions differently, and programs depend on it. Known programs are looked up in the [CHIP-8 database](https://github.com/chip-8/chip-8-database), which also gives their speed; for others, the instructions they use decide
- SUPER-CHIP: 128x64 pixels, scrolling, 16x16 sprites, large digits
- XO-CHIP: four colors, 64 KB of memory, sampled sound with variable pitch
- Save states (**State** menu)

**Controls**: Arrow keys, Space and Enter, or a gamepad, press the keys that the program uses for directions and buttons. For programs that are not in the database, they are 5, 7, 8, 9 (directions), 6 and 4. The whole hexadecimal keypad is at the left of the keyboard, and everything can be changed in [Input Configuration](controls.md#input-configuration-dialog):
```
CHIP-8 Keypad:     Keyboard Mapping:
1 2 3 C            1 2 3 4
4 5 6 D      →     Q W E R
7 8 9 E            A S D F
A 0 B F            Z X C V
```

**Known Limitations**:
- Programs for the Mega-CHIP are not supported
- Machine code of the COSMAC VIP inside a program (instruction 0NNN) is not run
- The interpreter runs a number of instructions per frame, whatever each of them would take on the original machine

For more technical information, see [crates/systems/chip8/README.md](https://github.com/Hexagon/hemulator/blob/main/crates/systems/chip8/README.md).

### Game Boy / Game Boy Color

<a id="game-boy--game-boy-color"></a>

**Status**: Game Boy ✅ Fully Working, Game Boy Color ✅ Functional  
**Coverage**: Passes the Mooneye and blargg test ROMs; nearly all cartridge types work

**ROM Format**: GB/GBC (.gb, .gbc files) - automatically detected

**Features**:
- CPU, picture, sound, timer and DMA run in step, cycle by cycle. Effects that change scrolling, window or colours in the middle of a line work
- **Model**: chosen from the cartridge. Games with colours run on a Game Boy Color, others on a Game Boy. Choose **Model** in the property pane to run a game on the other one; a Game Boy Color gives colours to old games as the real one does
- **Game Boy Color**: double speed, HDMA, 32 KB work RAM, 16 KB video RAM, 8 + 8 palettes
- **Cartridges**: without controller, MBC1 (also multicarts), MBC2, MBC3 with clock, MBC5, MBC7 with tilt sensor, MMM01, HuC1, HuC3, Game Boy Camera (sees a test pattern)
- **Saves**: save RAM and clock are kept in `saves/<rom_hash>/saveram.srm`, and the clock goes on while the emulator is closed. Another file (`.sav`, `.srm`) can be mounted
- **Boot ROM** (optional): mount one to see the logo; not needed
- Save states

**Known Limitations**:
- No link cable, infrared port or printer, so no trading or games for two
- Rumble cartridges work, but the gamepad does not shake
- MBC6 and TAMA5 cartridges do not work
- No Super Game Boy borders or colours

**Controls**:
- Arrow keys or left stick = D-pad
- Z = A button
- X = B button
- Enter = Start
- Left Shift = Select
- Left stick = tilt, for games with a tilt sensor (Kirby Tilt 'n' Tumble)

### GBA (Game Boy Advance)

<a id="gba-game-boy-advance"></a>

**Status**: ✅ Functional  
**Coverage**: Most games working; CPU, PPU, DMA, timers, sound, cartridge ID, and debugger implemented

**ROM Format**: GBA (.gba files) - extension-based detection with full header parsing

**Features**:
- **ARM7TDMI CPU**: Complete ARM and Thumb instruction sets
  - All ARM data processing, multiply, branch, load/store, block transfer instructions
  - Full Thumb compressed instruction set
  - 7 processor modes with banked registers
  - Hardware interrupt support
- **PPU**: Full 240×160 scanline-based rendering
  - All 6 background modes (0–5)
  - Text backgrounds with 4bpp/8bpp tiles, scroll, flip, mosaic
  - Affine backgrounds with rotation/scaling
  - Bitmap modes (direct color, paletted, double-buffered)
  - 128 hardware sprites (normal and affine)
  - Layer compositing with priority system
  - Window system (WIN0, WIN1, OBJ window)
  - Color effects (alpha blending, brightness increase/decrease)
- **Battery saves**: EEPROM, SRAM and Flash, kept in `saves/<rom_hash>/saveram.srm`
- **Cartridge Identification**: Full ROM header parsing
  - Game title, game code, maker code with publisher lookup
  - Region detection (Japan, USA, Europe, etc.)
  - Nintendo logo and header checksum validation
  - Save type auto-detection (EEPROM, SRAM, Flash 64K/128K)
- **Debugger**: Full debug introspection (via `--debug-dump-pc` / `--debug-dump-cycles`)
  - ARM and Thumb disassembly
  - All CPU registers (R0–R15, CPSR) and flags (N/Z/C/V/I/F/T)
  - Complete memory map (BIOS, EWRAM, IWRAM, I/O, Palette, VRAM, OAM, ROM, SRAM)
- **Hardware Timers**: All 4 timers fully implemented
  - Configurable prescaler (F/1, F/64, F/256, F/1024)
  - Cascade mode (count overflows from previous timer)
  - Timer overflow IRQ support
  - Reload on overflow
- **DMA Controller**: All 4 DMA channels fully implemented
  - Immediate, VBlank, and HBlank start timing
  - 16-bit and 32-bit transfer modes
  - Source/destination address control (increment, decrement, fixed, increment/reload)
  - Repeat mode with word count and destination reload
  - DMA completion IRQ support
  - Hardware priority ordering (DMA0 highest)

**Known Limitations**:

- **Serial**: Link cable / serial not implemented

For detailed technical information, see [crates/systems/gba/README.md](https://github.com/Hexagon/hemulator/blob/main/crates/systems/gba/README.md).

### SMS (Sega Master System)

<a id="sms-sega-master-system"></a>

**Status**: ✅ Fully Working  
**Coverage**: ~90% game compatibility — Z80 CPU, VDP, PSG, and ROM banking fully implemented

**ROM Format**: SMS (.sms files) - automatically detected via TMR SEGA header or file size

**Features**:
- **Z80 CPU**: Complete instruction set (~586 opcodes)
  - All base instructions (8080-compatible)
  - Extended instruction sets (CB, DD, ED, FD prefixes)
  - Bit operations, indexed addressing, block transfers
  - Interrupt modes (IM 0, IM 1, IM 2)
  - Shadow registers and special operations
- **VDP (Video Display Processor)**: Full tilemap-based rendering
  - 256×192 resolution (standard SMS display)
  - 64 sprites with 8 sprites per scanline limit
  - Hardware sprite collision detection
  - Background and sprite rendering
  - VRAM (16KB) and CRAM (32 bytes color RAM)
  - I/O ports: 0xBE (data), 0xBF (control)
- **SN76489 PSG (Programmable Sound Generator)**: Full audio emulation
  - 3 tone channels (square wave generators)
  - 1 noise channel with 16-bit LFSR (Sega variant)
  - Proper volume curve and attenuation
  - I/O port: 0x7F (write-only)
- **Memory System**:
  - ROM banking for cartridges >48KB
  - 8KB work RAM (mirrored in upper address space)
  - Banking registers at 0xFFFC-0xFFFE
  - Cartridge RAM, kept in `saves/<rom_hash>/saveram.srm`
  - I/O port mapping (VDP, PSG, controllers)
- **Controller Support**: 2 controller ports
  - I/O ports: 0xDC (port A/B), 0xDD (port B/misc)
  - Full button mapping (Up, Down, Left, Right, Button 1, Button 2)
- **PAL/NTSC Support**: NTSC, and PAL for files whose name has a European region tag, such as `(Europe)`
  - NTSC: 59.92 Hz, 3.579545 MHz, 262 scanlines
  - PAL: 49.70 Hz, 3.546894 MHz, 313 scanlines
  - Frame-based timing with proper cycle counts

**Known Limitations**:
- **Timing Model**: Frame-based rendering (not cycle-accurate) - suitable for most games
- **Special Peripherals**: Light Phaser and paddle controllers not supported

**Controls**: SMS controller mapped to same keyboard layout as NES:
- Arrow keys = D-pad
- X = Button 1
- Z = Button 2
- Enter = Pause button (console)
- Left Shift = Not used (SMS has no Select button)

**ROM Loading**: 
- ROMs with TMR SEGA header (offset 0x7FF0) are auto-detected as SMS
- Headerless ROMs of exactly 48KB are detected as SMS
- Larger ROMs (64KB+) default to SNES unless header is present

**Technical Details**:
- Z80 clock speed: ~3.58 MHz (NTSC colorburst frequency)
- VDP frame rate: ~60 Hz (59.922 Hz actual)
- Cycles per frame: 59736 (Z80 cycles)
- Display resolution: 256×192 pixels
- Color depth: 6-bit RGB (64 total colors: 2 bits per channel)
- Audio sample rate: 44100 Hz (mixed from PSG channels)

**Recommended Test Games**:
- Commercial SMS ROMs with TMR SEGA header
- Games using standard ROM banking (most cartridge games)
- Games not requiring special peripherals (Light Phaser, paddle controllers)

### ColecoVision

**Status**: ✅ Functional  
**Coverage**: Games run with the real BIOS: VDP NMI, correct I/O port decoding, keypad, RAM mirror and MegaCart bank switching

**ROM Format**: COL (.col files) - automatically detected

**Features**:
- **Z80 CPU**: Complete instruction set implementation (reused from `emu_core`)
  - All base instructions (8080-compatible)
  - Extended instruction sets (CB, DD, ED, FD prefixes)
  - Interrupt modes (IM 0, IM 1, IM 2)
  - 3.579545 MHz clock speed (NTSC)
- **TMS9918A VDP (Video Display Processor)**: Full tilemap-based rendering
  - 256×192 resolution (standard display)
  - 16-color palette
  - 16 KB VRAM
  - 4 graphics modes:
    - Graphics I: 256×192, 8×8 tiles, 2 colors per 8 patterns
    - Graphics II: 256×192, 8×8 tiles, 2 colors per pattern row (most common)
    - Text: 40×24 characters, 6×8 font
    - Multicolor: 64×48 blocks, 4×4 pixels per block
  - 32 hardware sprites:
    - 8×8 or 16×16 pixels
    - 1× or 2× magnification
    - 4 sprites per scanline limit
    - Sprite collision detection
  - Frame interrupts at 60 Hz
- **SN76489 PSG (Programmable Sound Generator)**: Full audio implementation
  - 3 square wave tone generators (10-bit frequency)
  - 1 noise generator (white/periodic noise)
  - 4-bit volume control per channel
  - Reuses the SN76489 implementation from `emu_core`
- **Memory System**:
  - 8 KB BIOS ROM (required, must be provided separately)
  - 1 KB work RAM (mirrored in upper address space)
  - Up to 32 KB cartridge ROM
  - I/O port mapping (VDP, PSG, controllers)
- **Controller Support**: 2 controller ports
  - Standard joystick with fire buttons
  - Full button mapping (Up, Down, Left, Right, Fire 1, Fire 2)

**Known Limitations**:
- **BIOS Required**: Must provide 8 KB BIOS ROM separately (not included)
- **Player 2 keypad**: Not mapped in the frontend yet (Player 2 joystick and fire buttons work)
- **Timing Model**: Frame-based rendering (not cycle-accurate) - suitable for most games
- **No Expansion Modules**: Super Game Module and other expansions not supported
- **Controllers**: Limited to standard joystick (no Super Action Controllers, spinners, etc.)

**Controls**: The ColecoVision controller has a joystick, 2 fire buttons, and a 12-key numeric keypad.

**Player 1:**
- Arrow keys = Joystick (Up/Down/Left/Right)
- Left Shift = Fire Button A (left side)
- Enter = Fire Button B (right side)
- 1,2,3,Q,W,E,A,S,D,Z,X,C = Numeric keypad (keys 1-9, *, 0, #)

**Player 2:**
- I/J/K/L = Joystick (I=Up, K=Down, J=Left, L=Right)
- Right Shift = Fire Button A (left side)
- P = Fire Button B (right side)
- Numeric keypad: not mapped yet

See the [Controls](controls.md#colecovision-controller-input) page for detailed keypad layout.

**ROM Loading**: 
- ROMs with .col extension are auto-detected as ColecoVision
- The BIOS is found by itself if it is next to the game as `coleco.rom`, `coleco.bin`, `bios.rom` or `bios.bin`; otherwise use `--bios <file>` or mount it
- Cartridges up to 32 KB supported

**Technical Details**:
- Z80 clock speed: 3.579545 MHz (NTSC colorburst frequency)
- VDP frame rate: 60 Hz
- Display resolution: 256×192 pixels
- Color depth: 4-bit RGB (16 total colors)
- Audio sample rate: 44100 Hz (when connected)

**Recent Improvements** (January 2026):
- Sprite collision detection now uses dedicated sprite buffer
- Sprite overflow handling properly persists across scanlines
- Corrected sprite Y position offset (-1)
- Added array bounds checking for sprite table accesses
- PSG state now properly resets on system reset
- Fixed sprite enable logic

For detailed technical information, see [crates/systems/colecovision/README.md](https://github.com/Hexagon/hemulator/blob/main/crates/systems/colecovision/README.md).

### SG-1000 and SC-3000

> Guide: [SC-3000 BASIC, tapes and SG-1000 cartridges](../guides/sega-sc-3000-emulator.md)

**Status**: ✅ Fully Working  
**Coverage**: The SG-1000 console and the SC-3000 home computer: Z80 CPU, TMS9918A video, SN76489AN sound, joysticks, keyboard and cassette tape.

**ROM Format**: `.sg` starts an SG-1000 and `.sc` an SC-3000. No BIOS is needed. You can also pick the machine with **File > New Project** and mount any cartridge in it, or start with `--system sg1000` or `--system sc3000`.

**Cartridges**: up to 48 KB, with RAM where the cartridge has it (such as BASIC Level III, The Castle and Othello), games on the Taiwanese MSX adapter, and banked homebrew up to 4 MB. The hardware is recognized from the contents.

**SG-1000 controls** (can be changed in the input settings):
- Arrow keys = joystick
- Z = left button, X = right button
- Enter = PAUSE button on the console

**SC-3000 keyboard**: keys are mapped by position, so symbols are where the SC-3000 has them: Shift+8 gives `(` and the key right of L gives `;`. Letters are upper case, and lower case with Shift.

| SC-3000 key | PC key |
|-------------|--------|
| FUNC | Tab |
| CTRL | Ctrl |
| GRAPH | Left Alt |
| ENG DIER'S | Page Down |
| π | Page Up |
| INS/DEL | Backspace |
| HOME/CLR | Home |
| BREAK | Escape |
| RESET | Pause |

The arrow keys and buttons for the joystick work at the same time.

**SC-3000 tape**: mount a tape under **Mount Points > Cassette tape**, or create a blank one with **New...**. The tape runs by itself while a program loads or saves, so there are no buttons to press.
- `.wav` files can be loaded and recorded to. Recordings are saved in the file.
- `.bit` files can only be loaded.
- In BASIC: `SAVE "NAME"` and `LOAD`. The tape starts over at its end, so a program is found wherever the tape is.

**Settings**: **View → Machine** switches between NTSC (60 Hz) and PAL (50 Hz).

**Known Limitations**:
- The pen of the Terebi Oekaki graphic board is emulated but cannot be moved yet
- No SF-7000 disk station or printer, and no menus of multi-game cartridges

For detailed technical information, see [crates/systems/sg1000/README.md](https://github.com/Hexagon/hemulator/blob/main/crates/systems/sg1000/README.md).

### MSX and MSX2

**Status**: ✅ Functional  
**Coverage**: A computer of each of the first two MSX generations. The MSX has a TMS9918A, an AY-3-8910 and 64 KB RAM; the MSX2 a V9938 with 128 KB video RAM, 512 KB RAM and a clock.

**ROM Format**: `.rom`, `.bin`, `.mx1` and `.mx2`. Cartridges start an MSX2, which runs those for both generations, except `.mx1` files, which start an MSX. So do tapes in `.cas` files and disks in `.dsk` files. You can also pick the machine with **File > New Project** and mount a cartridge in it, or start with `--system msx` or `--system msx2`.

**BIOS**: none is needed. The free [C-BIOS](https://cbios.github.io/) is built in and runs cartridges. Without a cartridge the MSX starts [zerobas](https://github.com/andete/zerobas), a free BASIC that is young, so not all programs run in it. Its prompt is `ZB` instead of `Ok`. Choose between them under **View → Machine → Built-in BIOS**. For BASIC on the MSX2, for cartridges written in BASIC, and for programs that zerobas does not run, mount the 32 KB BIOS of a real machine under **Mount Points > BIOS and BASIC**, and for an MSX2 also its 16 KB sub ROM.

**Tape**: open a `.cas` file, and its first program is loaded and started by itself, at the speed of a real tape. Or mount a `.cas` or `.wav` file under **Mount Points > Cassette tape**, or create a blank tape with **New...**. The tape runs while a program loads or saves, so there are no buttons to press.

- In BASIC: `CSAVE "NAME"` and `CLOAD`, `RUN"CAS:"` for programs saved as text, and `BLOAD"CAS:",R` for machine code. The tape starts over at its end, so a program is found wherever the tape is.
- What you save is added to the end of the file.

**Disks**: open a `.dsk` file, or mount it under **Mount Points > Disk in drive A** or **B**. Images of 360 and 720 KB work. The machine starts from the first disk; after that you can change disks while a program runs. **New...** makes an empty, formatted disk. What is written is saved in the file.

- In BASIC, press Enter when it asks for the date. Then use `FILES`, `RUN "NAME.BAS"`, `SAVE "NAME.BAS"` and `CALL FORMAT`.
- Disks that start by themselves, such as games and MSX-DOS 1, do so on both the MSX and the MSX2.
- **View → Machine → Disk drives** connects one, two or no drives. A few programs need the memory that a drive takes.
- The disk ROM is built in. With **Mount Points > Disk ROM** you can use that of a real interface with 16 KB that has a WD2793.

**Cartridges**: up to 4 MB. The mapper is found from the contents. If a game does not start, choose another one under **View → Machine → Mapper**: No mapper, Konami, Konami SCC, ASCII 8 KB and 16 KB (also with save RAM), Game Master 2, R-Type and others. For a game that saves to its cartridge, choose the mapper with save RAM; the saves are then kept on disk.

**Second slot**: mount another cartridge there, or choose a built-in one under **View → Machine → Second slot without a cartridge**:

- **FM-PAC**: MSX-MUSIC, the FM sound that many games use when they find it. Some games also save in it; mount a file under **Mount Points > Save RAM** to keep that.
- **Konami Sound Cartridge**: RAM and the SCC-I, for programs that load themselves into it.

**Mouse**: choose its joystick port under **View → Machine → Mouse**, then click the picture. Ctrl+F10 releases it.

**Settings** (**View → Machine**): the region sets the picture to 60 Hz (International, Japan) or 50 Hz (Europe), and the character set.

**Joystick** (can be changed in the input settings): arrow keys, Z = trigger A, X = trigger B. The arrow keys are also the cursor keys of the computer, which many games use instead, with Space to fire.

**Keyboard**: keys are mapped by position. These have other names:

| MSX key | PC key |
|---------|--------|
| GRAPH | Left Alt |
| CODE / KANA | Right Alt |
| SELECT | Page Up or End |
| STOP | Page Down or Pause |
| CLS/HOME | Home |
| BS | Backspace |
| Dead key | The key between left Shift and Z |

**Known Limitations**:
- Copy-protected disks with unusual tracks do not work, as `.dsk` files do not have them
- No printer
- The settings in the clock chip of the MSX2 are lost when the emulator closes
- No MSX2+ or turbo R

For detailed technical information, see [crates/systems/msx/README.md](https://github.com/Hexagon/hemulator/blob/main/crates/systems/msx/README.md).

### SNES (Super Nintendo Entertainment System)

<a id="snes-super-nintendo-entertainment-system"></a>

**Status**: ✅ Functional  
**Coverage**: Complete CPU, comprehensive PPU with all modes 0-7, full DMA/HDMA, SPC700+DSP audio, complete Super FX (GSU) coprocessor (krom GSU test suite: 31/31 instruction tests pixel-exact, plot/line/polygon demos match; Doom runs in-game)

**ROM Format**: SMC/SFC (.smc, .sfc files) - automatically detected

**Features**:
- ✅ **65C816 CPU** - Complete 16-bit CPU (256/256 opcodes, 100% complete)
- ✅ **PPU Rendering** - All modes 0-7 fully implemented:
  - Mode 0: 4 BG layers, 2bpp (most flexible)
  - Mode 1: 2 BG layers 4bpp + 1 BG layer 2bpp (most common in games)
  - Mode 2-6: Advanced features (offset-per-tile, hi-res 512px)
  - Mode 7: Full rotation/scaling with matrix transformation
- ✅ **Sprites** - 128 sprites, 4bpp, hardware-accurate overflow limits
- ✅ **NTSC and PAL** - European cartridges run at 50 Hz, with 224 or 239 lines
- ✅ **Advanced Graphics**:
  - Window masking (2 independent windows with combination logic)
  - Color math (sub-screen blending, add/subtract/half modes)
  - Mode 7 rotation and scaling
  - Offset-per-tile scrolling (Modes 2, 4, 6)
  - Hi-res 512px modes (Modes 5-6), pseudo hi-res and interlace
  - Mosaic
  - Effects that change between lines: Mode 7 floors, split screens in several modes, palette changes
- ✅ **DMA/HDMA** - Complete 8-channel implementation, all transfer modes
- ✅ **SPC700 APU + DSP** - Full audio implementation:
  - Complete SPC700 instruction set
  - 64KB audio RAM (ARAM)
  - IPL boot ROM with upload protocol
  - Clock-accurate S-DSP (bit-exact against blargg's SPC_DSP) with BRR playback, Gaussian interpolation, echo/FIR, noise and pitch modulation
  - Stereo output
  - 8-voice synthesis with ADPCM (BRR) sample support
  - Audio output working — games play sound!
- ✅ **Cartridge Support**:
  - LoROM, HiROM, and ExHiROM auto-detection
  - Battery saves (also Super FX and SA-1 boards), kept in `saves/<rom_hash>/saveram.srm`
  - Enhancement chips: DSP-1 (partial), Super FX (Mario Chip 1, GSU-1, GSU-2: complete, cycle-driven, with instruction cache, pixel caches and IRQ)
- ✅ **Controller** - Full 12-button support with auto-joypad read
- ✅ **Save States** - through the **State** menu

**Known Limitations**:
- **Audio**: S-DSP reworked to be clock-accurate (December 2026)
- **Enhancement Chips**: 
  - DSP-1 partially implemented (missing some math operations)
  - SA-1, S-DD1, CX4, and others not yet implemented
- **Forced blank via HDMA**: VRAM DMA under such a table loses writes
- **Graphics**: a line is drawn at once, so changes in the middle of a line are seen from the next one

**Recommended For**:
- Playing most SNES games — Super Mario World runs well
- Games using Modes 0-1 (vast majority of commercial titles)
- Testing enhancement chip games (DSP-1, Super FX)

**See Also**: [SNES Implementation README](https://github.com/Hexagon/hemulator/blob/main/crates/systems/snes/README.md) for technical details

### N64 (Nintendo 64)

<a id="n64-nintendo-64"></a>

**Status**: ✅ Functional (playable, heavy 3D scenes need a fast computer)  
**Coverage**: Passes n64-systemtest completely (3721/3721). Picture, sound, controls and saves work in games, and homebrew and demos run. A ROM with a wrong checksum in the file does not start, as on a real console

**ROM Format**: Z64/N64/V64 (.z64, .n64, .v64 files) - automatically detected with byte-order conversion

**Features**:
- VR4300 CPU with TLB, caches and FPU; hot code is recompiled to native code (JIT) on x86-64 and AArch64
- Memory bus (8MB RDRAM with Expansion Pak + PIF + SP memory + RDP/VI registers)
- **PIF (Peripheral Interface)** - joybus like hardware: the command list is latched on SI write and run on every SI read (libultra only reads after the first setup), empty ports answer "no device"
  - 4 controller ports; port 1 always connected, ports 2-4 when a gamepad is assigned
  - All 14 buttons plus the analog stick (proportional from a gamepad, octagonal ±85 range)
- **RSP (Reality Signal Processor)** - Low-level emulation
  - Scalar + vector unit running the game's own microcode (graphics and audio); scalar code is recompiled to native code (JIT) on x86-64 and AArch64
  - SP DMA, semaphore, signal bits, pipeline timing model
- **RDP (Reality Display Processor)** - pixel-accurate software rasterizer (no GPU needed)
  - Triangles, rectangles, textures (all formats, TLUT, filtering, LOD), combiner, blender, anti-aliasing, Z buffer
  - Draws straight into emulated RDRAM, like the real hardware
  - Rasterizes on worker threads (identical output); `HEMU_N64_RDP_THREADS=0` keeps it on the emulation thread
- VI (Video Interface) with display configuration registers
- ROM loading with automatic byte-order detection and conversion
- Output: 640x480 picture, scaled by the VI from the game's framebuffer (usually 320x240)

**Controller Mapping**: Keyboard: arrows = analog stick, T/F/G/H = D-pad, Z = A, X = B, A = Z trigger, Q/W = L/R, I/J/K/L = C buttons, Enter = Start. Gamepad: left stick = analog stick, A = A, X = B, LT/B = Z, LB/RB = L/R, right stick/Y = C buttons. Change it in View → Input Configuration (see [Controls](controls.md)).

**Known Limitations**:
- **Graphics**: The RDP is low-level and pixel-accurate; remaining gaps are minor (1-cycle LOD fraction, chroma key, unsupported TMEM load combinations). VI output filters (anti-alias, divot, dither, gamma) are not applied.
- **Speed**: CPU and RSP are recompiled to native code on x86-64 and AArch64 (interpreters elsewhere), and the RDP rasterizes on worker threads. Simple scenes run at full speed on a 4-core computer, but heavy 3D scenes fall to about 35 fps on a slow one (2.1 GHz)
- **RSP**: Low-level emulation (scalar + vector unit, SP DMA, DPC command interface)
  - Runs game microcode directly; passes the RSP/SP part of n64-systemtest
  - Single-step mode not implemented
- **Audio**: Audio Interface modelled after hardware (DMA FIFO, DAC timing); audio microcode runs on the RSP
- **Save System**: EEPROM, SRAM, Flash RAM and Controller Pak (controller 1) are emulated. Saves are stored per game: the cartridge in `saves/<rom hash>/saveram.srm`, the Controller Pak in `saves/<rom hash>/controller_pak1.mpk`. Save files from other emulators can be mounted as Cartridge Save (512 bytes to 128 KB, big-endian) and `.mpk` files as Controller Pak. Which kind of save chip a cartridge has is found out from how the game uses it. No Rumble Pak or Transfer Pak
- **Input**: Standard controller with all buttons and analog stick; Rumble Pak and Transfer Pak not emulated
- **Timing**: The CPU runs the full 1,562,500 cycles per frame, but is stepped per video line; the RCP is not cycle-accurate
- **CPU**: Overflow, alignment and TLB exceptions behave like hardware; stalls for cache misses and memory are estimates, and the separate timing builds of n64-systemtest still fail a few tests

### PS1 (Sony PlayStation)

<a id="ps1-sony-playstation"></a>

**Status**: ✅ Functional (games, demos and homebrew run, but not every game does yet)  
**Coverage**: Amidog's CPU, exception and GTE register and timing tests and krom's CPUTest (31/31) report no errors, and the rasterizer matches VRAM dumps from real hardware (JaCzekanski's ps1-tests). The SCPH-1001 BIOS boots discs. Not every game runs yet: some stop after their first screens.

**File Formats**:
- PS-X Executables: .exe, .psexe files (auto-detected by "PS-X EXE" header)
- Disc images: .cue (with one or more BIN files, data and audio tracks), raw 2352-byte .bin/.img, 2048-byte .iso
- BIOS: .bin, .rom files (512KB, required)

**Features**:
- **MIPS R3000A CPU** (33.8688 MHz) with full MIPS I instruction set; Amidog's `psxtest_cpu` and `psxtest_cpx` report no errors
  - 32-bit registers, HI/LO multiply/divide registers
  - Branch delay slots and load delay slots (old value visible in the delay slot, a write in the slot wins over the load, LWL/LWR merge with a load in flight)
  - COP0 system control processor (exceptions incl. bus errors, coprocessor and user-mode checks, hardware breakpoints)
  - COP2 GTE (Geometry Transformation Engine) with all commands and their execution times (all timings in Amidog's `psxtest_gte` pass)
  - Address translation (KUSEG/KSEG0/KSEG1 segments)
  - Cache isolation support
  - Unaligned memory access (LWL/LWR/SWL/SWR)
- **GPU** with 1MB VRAM (1024×512, 16-bit pixels)
  - Software rasterizer that matches real-hardware VRAM dumps pixel for pixel (JaCzekanski gpu tests): flat/Gouraud/textured triangles and quads with the hardware fill rule and fixed-point interpolation, rectangles with texture flip, lines and polylines with the hardware stepping
  - Textures: 4/8/15-bit, CLUTs with the CLUT cache, the 2 KB texture cache, texture window, raw and modulated texturing, texel STP bit
  - Dithering as on hardware (Gouraud and texture-blended polygons, all lines; never rectangles)
  - VRAM transfers: CPU↔VRAM (honours mask bits), VRAM↔VRAM (line-buffered like hardware)
  - The picture is drawn line by line, so changes of the display registers in the middle of a frame are visible
  - GP1 display control: resolution (256-640), interlace, PAL/NTSC, 24-bit color
  - Texture window, draw area, mask bit settings
  - Semi-transparency modes (average, add, subtract, add quarter)
- **DMA Controller** (7 channels)
  - Burst, block (SyncMode 1) and linked-list modes, chopping, DPCR priorities and device request lines
  - Transfers run over time: the CPU is held off the bus during each burst and runs between blocks, list nodes and chopping windows (timing within about 5-10 % of hardware in JaCzekanski's dma/chopping test)
  - MDEC, GPU, CD-ROM, SPU, PIO, OTC channels
  - Interrupt handling (DICR register, per-block interrupts)
- **GPU timing**: 16-word command FIFO, per-pixel render time (fill, flat, semi-transparent, textured, VRAM copy) and GPUSTAT busy/FIFO/DMA-request bits; within 5 % of hardware in JaCzekanski's gpu/bandwidth test
- **3 Root counters** with all clock sources (system clock, dot clock, HBlank, system clock/8), sync modes, target/overflow IRQs, one-shot/repeat and pulse/toggle modes
- **Video timing**: 3412.5 (NTSC) / 3405 (PAL) video clocks per line, 263/314 lines (59.83 / 49.76 frames per second); the video crystal follows the region of the BIOS; Amidog's Tajmiing accepts the timing of an NTSC console, HBlank and VBlank from the programmed display ranges, GPUSTAT even/odd line bit
- **CPU timing**: 4 KB instruction cache, RAM/BIOS/I/O access delays, 4-entry write queue, MULT/DIV latency
- **Interrupt Controller** (I_STAT/I_MASK) with VBlank, GPU, timer, DMA, CD-ROM IRQs
- **SPU**: 24 ADPCM voices with Gaussian interpolation, ADSR envelopes, volume sweeps, pitch modulation, noise, reverb (22.05 kHz with the hardware FIR resampler), capture buffers, IRQ address, manual/DMA transfers and the CD audio input
- **MDEC** movie decoder: run-length decoding, quant/scale tables, IDCT, 4/8-bit mono and 15/24-bit colour output, input/output FIFOs and decode time, DMA0/DMA1 paced by the MDEC's data requests (either order), 16x16 macroblock re-ordering on DMA1; output matches real-hardware dumps (4-bit exact, 8/15-bit within one step)
- **CD audio**: CD-DA playback and XA-ADPCM (4/8-bit, mono/stereo, 37.8/18.9 kHz, zigzag resampling to 44.1 kHz) through the CD volume matrix, Mute/Demute and ADPCM mute
- **Controllers and memory cards** (SIO0): digital pad and DualShock (digital and analog mode, configuration commands, Analog button), two memory card slots with Read/Write/Get ID, byte timing from the baud rate and /ACK interrupts
- **CD-ROM** controller: all retail commands (Setloc, ReadN/ReadS, SeekL/P, Play with reports (position and peak level) and auto-pause, Pause/Stop/Init, GetlocL/P, GetTN/TD, GetID with region, Test, ReadTOC...), INT1-INT5 sequencing with an interrupt queue, single/double speed (75/150 sectors/s), 2048/2340-byte sector modes, XA filter; disc images are read lazily through the shared `emu_core::optical` module (also usable by the PC CD-ROM)
- **Memory Map**: 2MB RAM, 512KB BIOS ROM, 1KB scratchpad, I/O registers
- **PS-X EXE side-loading**: with a BIOS, the executable is injected when the BIOS starts its shell (kernel initialised); without a BIOS it starts directly (bare-metal test programs only). BSS is cleared and `$gp`/`$sp` set from the header
- **Debug TTY**: BIOS putchar and the expansion-2 DUART are captured (used by test programs)
- The frame shows the part of the picture a television shows, at the resolution of the display mode

- **Save states**: the whole machine (CPU, GTE, caches, RAM, VRAM, SPU RAM and every chip's internal state); about 0.7 MB per state. The BIOS, the disc image and memory card contents are not stored, so loading a state never rolls back memory card saves

**Mount Points**:
- **BIOS** (required): 512KB PlayStation BIOS ROM (.bin/.rom)
- **Disc** (optional): Game disc image or PS-X EXE (.cue/.bin/.img/.iso/.exe/.psexe)
- **Memory Card 1 / 2** (optional): raw 128 KB card images (.mcr/.mcd/.mc). Without a mounted card, slot 1 uses `saves/ps1/memcard1.mcr` (created formatted), shared by all games like a real card; writes are saved within 2 seconds

**Usage**:
```bash
# Boot a disc (CUE sheet with its BIN files) through the BIOS
hemu --bios scph1001.bin game.cue

# Load a PS-X EXE with BIOS
hemu --bios scph1001.bin game.exe

# Bare-metal test program without a BIOS
hemu test_roms/ps1/test.exe

# Load via GUI: File → New Project → PS1, then mount BIOS and disc
```

**Known Limitations**:
- **Audio**: SPU sound RAM transfers run without the hardware's per-word timing details; XA emphasis and "sound map" (ADPCM from RAM) are not implemented
- **CD-ROM**: seek time is approximate; no multi-session or subchannel data beyond Q
- **Timing**: DMA and GPU timings are fitted averages; the CPU is fully stalled during DMA bursts (hardware keeps running from cache); memory delays are fixed defaults, not taken from the memory control registers
- **Controllers**: no multitap, mouse or light guns; DualShock rumble is not passed to the gamepad
- **GPU**: a command starts only when the one before it is done (Amidog's `pipe_line` needs a fill and a rectangle at the same time)
- **MDEC**: decode time per block is an estimate; IDCT rounding differs from hardware by one step for some samples

For more technical information, see [crates/systems/ps1/](https://github.com/Hexagon/hemulator/tree/main/crates/systems/ps1/).

### PC/DOS (IBM PC/XT)

<a id="pcdos-ibm-pcxt"></a>

> Guide: [Run Windows 95 and Windows 3.1](../guides/windows-95-3.1-emulator.md)

**Status**: ✅ Functional (DOS and Windows run; no sound card)  
**Coverage**: MS-DOS 6.22 (installs and boots from hard disk), FreeDOS, EMM386 (EMS and upper memory), Windows 3.1 in standard mode (`WIN /S`) and 386 enhanced mode (`WIN /3`, Program Manager and full-screen MS-DOS Prompt), Small Linux 0.8.1 (boots to a shell) and Windows 95 OSR2 (Setup from a hard-disk copy of the WIN95 folder, first-run configuration and the desktop). Swedish å/ä/ö verified with FreeDOS KEYB. Not yet: sound cards. Games have PC speaker sound only

**File Formats**: 
- Executable: COM/EXE (.com, .exe files)
- BIOS: Binary ROM (.bin, .rom files)
- Floppy disks: Disk images (.img, .ima files)
- Hard drives: Disk images (.img, .vhd files)

**Features**:
- **8086/80186/80286/80386 CPU core** with comprehensive instruction set
  - **8086/8088**: All base instructions (MOV, arithmetic, logical, control flow, stack, flags)
  - **80186/80188**: PUSHA/POPA, BOUND, PUSH immediate, IMUL immediate, INS/OUTS, ENTER/LEAVE
  - **80286/80386**: Protected mode (descriptor tables, protection checks, interrupt/call gates, privilege levels, exceptions, task switching), 32-bit segments, paging and virtual-8086 mode (EMM386 works)
  - **Decoded instructions are kept** for the 386 and later models, which makes the Pentium models usable at or near their real speed. How fast a program runs depends on the chosen model: choose a slower one if an old DOS game runs too fast
  - **486/Pentium models**: Selectable; the 386 core with the clock counts of those processors (pairs of simple instructions on the Pentium), the added integer instructions, an x87 floating point unit (not on the SX models) and MMX on the Pentium MMX
  - **80386**: Full 32-bit register support with operand size override (0x66 prefix)
    - **32-bit Registers**: EAX, EBX, ECX, EDX, ESI, EDI, EBP, ESP, EIP, EFLAGS
    - **32-bit Addressing**: SIB (Scale-Index-Base) byte support for complex addressing modes
    - **32-bit Instructions**: MOV, ADD, SUB, AND, OR, XOR, TEST, CMP with 32-bit operands
    - MOVSX/MOVZX, BSF/BSR, BT/BTS/BTR/BTC, SETcc (bit manipulation and conditional operations)
  - CPU model selection support for running software with different instruction set requirements
  - Maintains full backward compatibility - 16-bit operations work on low 16 bits of 32-bit registers
  - See [AGENTS.md](https://github.com/Hexagon/hemulator/blob/main/AGENTS.md) for full instruction set details
- **Memory bus** (configurable conventional + extended memory, 128KB VRAM, 256KB ROM)
  - **Conventional memory**: 256KB-640KB (PC/XT compatible, visible to all software)
  - **Extended memory**: Above 640KB (accessible via XMS, for protected mode or extended software)
  - **Total memory**: Configurable from 256KB (minimum) to much larger (e.g., 16MB+)
  - INT 12h reports conventional memory (max 640KB)
  - INT 15h AH=88h reports extended memory (above 1MB equivalent)
- **Custom BIOS** with POST screen
  - 64KB BIOS ROM with traditional PC BIOS POST (Power-On Self-Test) screen
  - Displays on boot: BIOS version, CPU type, memory test, disk drives, boot priority
  - Updates dynamically when disks are mounted/unmounted
  - INT 13h disk services (FULLY IMPLEMENTED - all standard and extended functions including FAT32 support)
    - Standard functions: Reset (00h), Get Status (01h), Read (02h), Write (03h), Verify (04h), Format (05h), Get Drive Parameters (08h)
    - Extended functions: Get Disk Type (15h), Disk Change Status (16h), Check Extensions (41h)
    - **Extended INT 13h (EDD) for FAT32/large disks**: Extended Read LBA (42h), Extended Write LBA (43h), Extended Verify (44h), Get Extended Drive Parameters (48h)
    - Complete CHS (Cylinder/Head/Sector) to LBA translation
    - LBA (Logical Block Addressing) support for drives >8GB
    - Full read/write access to all mounted disk images
    - **Supports DOS with FAT12, FAT16, and FAT32 filesystems** via real DOS running in emulator
  - Source: `test_roms/pc/bios.asm`
  - Build script: `test_roms/pc/build.sh` (requires NASM)
  - Replaceable via BIOS mount point
- **Modular mount point system**:
  1. **BIOS** (Slot 1) - Custom or replacement BIOS ROM (`.bin`, `.rom`)
  2. **Floppy A** - Floppy disk drive A: (`.img`, `.ima`)
  3. **Floppy B** - Floppy disk drive B: (`.img`, `.ima`)
  4. **Hard Drive C** - Hard disk drive C: (`.img`, `.vhd`)
  5. **CD-ROM** - CD image (`.iso`, `.bin`, `.img`, or `.cue` for discs with audio tracks)
- **Disk controller** with INT 13h support (fully implemented)
  - Floppies of 160, 180, 320, 360 and 720 KB, 1.2, 1.44, 1.68 and 2.88 MB, with or without DOS on them
  - Hard drive geometry from the image (boot sector or partition table); new disks up to 2 GB
  - Guest writes are saved to the image file within 2 seconds, and on eject, remount, system/project switch and exit
  - Diskette change line (INT 13h AH=15h/16h), so DOS notices swapped floppies
  - LBA (Logical Block Address) calculation
  - Read/write operations to disk images (fully functional)
  - Boot sector loading with boot priority (floppy first, hard drive first, etc.)
- **IDE controller** (80286 and later models)
  - The hard disk is the first drive of the primary channel (ports 1F0h-1F7h, IRQ 14) and shares its image with INT 13h
  - An ATAPI CD-ROM drive is the first drive of the secondary channel (ports 170h-177h, IRQ 15). DOS needs a driver for it: any ATAPI driver in `CONFIG.SYS` and `MSCDEX` in `AUTOEXEC.BAT`
  - Discs can have audio tracks, which are heard together with the PC speaker
  - Data moves through the processor (PIO); there is no DMA
- **CGA, EGA and VGA video** (planar VGA with all standard BIOS modes)
- **Keyboard input** by physical key position; national layouts (å/ä/ö) through the guest's KEYB
- **8254 PIT**, 8259 PIC pair, CMOS/RTC, 8042 keyboard controller, 16550A serial ports, 82077AA floppy controller with 8237 DMA
- **Virtual Machine State Saving**: PC systems use File → Save Project to save VM configuration
  - Instead of save states, PC mode saves the current VM configuration to a `.hemu` project file
  - Includes all mounted disk images, BIOS, boot priority settings, CPU model, memory size, and video mode
  - Use File → Save Project to open a save dialog and choose where to save the VM file
  - Load the VM file later via File → Open Project to restore all mount points and configuration
  - Disk state is preserved in the disk image files themselves (as in a real PC)

**Virtual PC Configuration (.hemu files)**:

The `.hemu` project file format allows you to configure all aspects of the virtual PC. All fields except `version` and `system` are optional and will use defaults if not specified.

Example configuration file:
```json
{
  "version": 2,
  "system": "pc",
  "mounts": {
    "FloppyA": "dos622_boot.img",
    "HardDrive": "freedos.img"
  },
  "machine": {
    "boot_priority": "FloppyFirst",
    "cpu_model": "Intel8086",
    "memory_kb": 640,
    "video_mode": "CGA"
  }
}
```

**Configuration Options** in `machine` (files of version 1 have them beside `mounts`, which also works):

- **`cpu_model`** (optional, default: "Intel8086")
  - Valid values: `"Intel8086"`, `"Intel8088"`, `"Intel80186"`, `"Intel80188"`, `"Intel80286"`, `"Intel80386"`, `"Intel80486"`, `"Intel80486SX"`, `"Intel80486DX2"`, `"Intel80486SX2"`, `"Intel80486DX4"`, `"IntelPentium"`, `"IntelPentiumMMX"` (Windows 95 needs at least `"Intel80386"`)
  - Controls which CPU instruction set is available
  - Intel8086/8088: Original IBM PC/XT instruction set
  - Intel80186/80188: Adds PUSHA/POPA, BOUND, IMUL immediate, etc.
  - Intel80286: Adds protected mode
  - Intel80386: Adds 32-bit operations (MOVSX, MOVZX, BSF, BSR, etc.)

- **`memory_kb`** (optional, default: 640)
  - Specifies total system memory in KB
  - If memory_kb <= 640: All memory is conventional (PC/XT compatible)
  - If memory_kb > 640: 640KB conventional + remainder as extended memory
  - From 64 KB to 256 MB (262144)
  - Common configurations:
    - 256KB: Early PC/XT (all conventional)
    - 512KB: Typical PC/XT (all conventional)
    - 640KB: Maximum conventional memory (DOS limit)
    - 1024KB (1MB): 640KB conventional + 384KB extended
    - 16384KB (16MB): 640KB conventional + 15.75MB extended
  - INT 12h BIOS call reports conventional memory (max 640KB)
  - INT 15h BIOS call (AH=88h) reports extended memory
  - Most DOS software requires at least 512KB conventional memory

- **`video_mode`** (optional, default: "CGA")
  - Valid values: `"CGA"`, `"EGA"`, `"VGA"`
  - What each of them can do is under **Display** below

- **`boot_priority`** (optional, default: "FloppyFirst")
  - Valid values: `"FloppyFirst"`, `"HardDriveFirst"`, `"FloppyOnly"`, `"HardDriveOnly"`
  - Controls the boot device order
  - FloppyFirst: Try floppy A first, then hard drive C (default)
  - HardDriveFirst: Try hard drive C first, then floppy A
  - FloppyOnly: Only boot from floppy A
  - HardDriveOnly: Only boot from hard drive C

**Creating .hemu Files**:

1. **Manual Creation**: Create a text file with the JSON structure above
2. **Save from GUI**: Use File → Save Project while running a PC system to save current configuration
3. **Edit Existing**: Open any .hemu file in a text editor and modify the settings

**Loading .hemu Files**:

1. Use File → Open Project in the emulator
2. Select your `.hemu` file
3. All disks will be mounted and configuration will be applied
4. System will reset and boot with the configured settings

An unknown value is replaced by the default, and the status bar says so. Other systems have project files too, see [Configuration](configuration.md#mount-points-and-project-files).


**Mount Point Usage**:

There are two ways to mount disk images and BIOS:

1. **GUI Method** (View → Mount Points):
   - Open View → Mount Points
   - Press Mount next to the slot (BIOS, Floppy A:, Floppy B:, Hard Drive C: or CD-ROM) and choose the file, or **New...** to create a disk
   - Eject saves any changes the guest made back to the image file

2. **Command-Line Method** (Recommended for quick loading):
   - Use `--slot1` through `--slot4` to load files directly
   - See "Advanced Command-Line Options" section for examples
   - Example: `./hemu --slot2 boot.img --slot4 hdd.img`

**Creating Disk Images**:
- GUI: View → Mount Points, then **New...** next to Floppy A:, Floppy B: or Hard Drive C:. Pick a size, save the file, and it is mounted.
- New hard disks are ready to use as C: (MBR, one active FAT16 partition, like FDISK + FORMAT). Boot DOS from a floppy and C: works at once; run `SYS C:` or an OS setup to make it bootable. Untick "Partition and format" for a blank disk.
- 504 MB is a good size for Windows 95; FAT16 allows up to 2 GB.
- Command line: `./hemu --create-blank-disk hdd.img 504m` (floppies: `360k`, `720k`, `1.2m`, `1.44m`; add `-raw` for an unformatted image)

**Hardware**:
- **View → Machine** has the CPU, memory, video adapter and boot order. Pick new values and press **Apply and restart**: the PC restarts with them, and inserted disks stay (with unsaved changes). Saved in the `.hemu` project.

**Keyboard Input**:
- All keyboard keys are passed through to the emulated PC by physical position
- National layouts (Swedish å/ä/ö etc.) come from the guest: load `KEYB SV` (or your layout) in DOS, see "National Keyboard Layouts" in the controls guide
- Use **Right Ctrl** as host modifier for the keyboard shortcuts of the emulator
- See "PC/DOS Keyboard Input" section for details

**Known Limitations**:
- **Video BIOS in virtual-8086 mode**: pixel writes and text output in graphics modes (INT 10h AH=0Ch, teletype in modes 04h-13h) still go straight to display memory instead of through the CPU, so a V86 monitor that virtualizes video memory does not see them
- **BIOS Interrupts**: 
  - INT 10h (Video): Extensive implementation with teletype, cursor control, scrolling, character I/O and all standard mode sets
  - INT 13h (Disk): **FULLY IMPLEMENTED** ✅ - All standard and extended functions work
    - AH=00h (Reset), AH=01h (Get Status), AH=02h (Read), AH=03h (Write)
    - AH=04h (Verify), AH=05h (Format), AH=08h (Get Params)
    - AH=15h (Get Disk Type), AH=16h (Change Status), AH=41h (Check Extensions)
    - **Supports count=0 reads/writes** (used by DOS to check disk readiness) ✅
  - INT 15h (Extended Services): **Core functions implemented** ✅
    - AH=88h (Get Extended Memory), AH=C0h (Get System Configuration) ✅
    - AH=E801h/E820h (Extended Memory Detection) ✅
    - AH=41h (Wait on External Event) - returns "not supported" ✅
  - INT 09h/16h (Keyboard): AT BIOS keyboard handler with the state in the BIOS Data Area; INT 16h 00h-03h, 05h, 09h, 0Ah and 10h-12h. Works with KEYB (verified with FreeDOS KEYB SV). The Pause key does not pause yet
  - INT 1Ah (Time/Date Services): **Time/Date and PCI BIOS functions implemented** ✅
    - AH=00h-05h (Time/Date): Read/Set system clock, RTC time/date ✅
    - AH=B1h (PCI BIOS): Returns "not present" for PC/XT (no PCI bus) ✅
      - AL=01h (Installation Check), AL=02h (Find Device), AL=03h (Find Class)
      - AL=08h-0Dh (Read/Write Configuration Space) all return appropriate errors
      - This allows CD-ROM drivers and other PCI-aware software to gracefully handle absence of PCI
  - INT 21h (DOS): **Use Real DOS for File Operations** 
    - Character I/O fully functional (AH=01h, 02h, 06h, 07h, 08h, 09h, 0Ah, 0Bh)
    - File I/O stubs present - fallback handler supports device names (CON, NUL, PRN, AUX, etc.) for standalone programs
    - **Device Support**: INT 21h AH=3Dh recognizes DOS device names (CON, NUL, PRN, AUX, COM1-4, LPT1-3) ✅
      - Returns appropriate standard file handles (0=stdin, 1=stdout, 3=stdaux, 4=stdprn)
      - Allows DOS CON driver initialization to succeed
    - **For filesystem access**: Boot real DOS from a disk image - DOS will handle FAT12/FAT16 filesystems
    - System functions (INT 21h AH=25h, 35h, 4Ch) are functional
  - INT 29h (Fast Console Output): **Implemented** ✅
    - Used by DOS for fast character output
    - Redirects to INT 10h teletype output for display
  - INT 2Fh (Multiplex): **Installation checks implemented** ✅
    - AH=11h (Network Redirector Check) - returns "not installed" ✅
    - AH=16h (DPMI), AH=43h (XMS) - installation checks functional
- **DOS Compatibility**: **Improved** ✅
  - **MS-DOS 3.3**: Now boots successfully with INT 15h AH=C0h support
  - **FreeDOS**: Boots successfully with reduced stub warnings (INT 2Fh AH=11h)
  - **MS-DOS 6.21**: Boots successfully with INT 13h count=0 support
  - DOS can detect system configuration and extended memory properly
  - Network redirector checks return proper "not installed" status
  - **CD-ROM drivers**: ATAPI drivers find the drive on the secondary IDE channel. Works with four drivers of different makers and MSCDEX
- **DOS Filesystem Support**:
  - ✅ **Full filesystem support available via real DOS - FAT12, FAT16, and FAT32**
  - Mount a DOS boot disk (.img file with DOS installed)
  - DOS boots and provides INT 21h file services using its own FAT12/FAT16/FAT32 code
  - INT 13h provides complete sector-level access to all mounted disk images (both CHS and LBA)
  - **Extended INT 13h (EDD) support enables FAT32 and large disk support (>8GB)**
  - DOS can read, write, create, delete files on mounted floppy and hard drive images
  - **Supports large drives**: LBA addressing allows drives up to 2TB (limited by 32-bit LBA)
  - **How to use**:
    1. Create or download a DOS boot disk image with FAT32 support (FreeDOS 1.2+, MS-DOS 7.1+, Windows 98 DOS)
    2. Mount it via `--slot2 dos_boot.img` or under View → Mount Points
    3. Mount data disks (including large FAT32 drives) to FloppyB or HardDrive as needed
    4. Boot the system - DOS will load from the boot disk
    5. Use DOS commands (DIR, COPY, etc.) to access files on all mounted disks
    6. **FAT32 drives work if DOS supports FAT32** (FreeDOS, MS-DOS 7.x, Windows 95 OSR2+)
  - **Standalone COM/EXE programs**: Can run directly without DOS but have limited file I/O
- **Display**: CGA, EGA and VGA, emulated at the level of their registers and memory
  - **CGA**: text with 40 or 80 columns and a blinking cursor, 320x200 with four colors from both palettes (and the cyan, red and white one), 640x200 with two colors. The picture is made line by line, so colors, modes and scrolling can change in the middle of it, and the 6845 can be programmed for other formats
  - **EGA**: 256 KB of memory in four planes and an Enhanced Color Display: text with 14-line characters, 320x200, 640x200 and 640x350 with 16 of 64 colors, and the modes of the CGA
  - **VGA**: all of its BIOS modes, 256 colors among them, and modes that programs make by setting the registers. Smooth scrolling, split screens and palette changes in the middle of the picture work
  - Light pens and monochrome monitors are not emulated
- **Input**: Keyboard through the 8042 and the AT BIOS handler (see INT 09h/16h above)
  - Mouse: a Microsoft serial mouse on COM1 (and the built-in INT 33h driver). Click the screen to capture the mouse, Ctrl+F10 releases it
  - No parallel port emulation
- **Audio**: The PC speaker with tones and digitized sound; AdLib and Sound Blaster are not emulated
- **Timing**: Frame-based execution; the 8254 PIT (all modes, read-back, GATE inputs) drives INT 08h - not cycle-accurate
- **Chipset**: 8259 PIC pair, MC146818 CMOS/RTC and 8042 keyboard controller (A20 gate, CPU reset) are emulated. BIOS interrupt vectors can be hooked by DOS and TSRs. With the VGA adapter, all standard BIOS modes (text 00h-03h/07h, CGA 04h-06h, EGA/VGA 0Dh-12h and 256-color 13h) work, including programs that program the VGA registers directly. COM1/COM2 are 16550A UARTs (IRQ 4/3, INT 14h) with a Microsoft serial mouse on COM1. An 82077AA floppy controller with 8237 DMA serves protected-mode floppy drivers. MS-DOS 6.22 installs and boots from the hard disk, and Windows 3.1 installs and runs in standard mode (`WIN /S`) and 386 enhanced mode (`WIN /3`, including the full-screen MS-DOS Prompt); EMM386 runs DOS in virtual-8086 mode with EMS and upper memory. Video BIOS calls made from virtual-8086 mode perform their VGA register and font/clear accesses as real IN/OUT and memory instructions, so V86 monitors such as Windows' VDDVGA can trap them
- **Hard disks**: The CHS geometry comes from the image (FAT boot sector, partition table, or 63 sectors/16 heads), so existing images up to about 500 MB work, and disks created by hemulator (LBA-assisted geometry) up to 2 GB. MS-DOS 6.22 installs from its floppies and boots from C:
- **386 code**: 32-bit operand and address-size forms work in real and 16-bit protected mode; HIMEM.SYS, DOS=HIGH and SMARTDRV from MS-DOS 6.22 load. 32-bit protected-mode code with paging runs: Small Linux 0.8.1 (Linux 2.0) boots from its two floppies to a shell



### Atari 5200

> Guide: [Play Atari 5200 games without a BIOS file](../guides/atari-5200-emulator.md)

**Status**: ✅ Fully Working  
**Coverage**: Cartridge games, prototypes and homebrew run. All 47 tests of the Acid5200 hardware test suite pass.

The Atari 5200 (1982) is a console built from the chips of the Atari 400/800 home computers.

**ROM Format**: Raw dumps (.a52, .bin) and images with a `CART` header (.car). Files named .bin or .rom are recognized by their contents.

**BIOS**: Not needed. The free 5200 OS from the Altirra emulator is built in; an original 2 KB BIOS can be mounted instead.

**Features**:
- **CPU**: 6502C @ 1.79 MHz (NTSC) with undocumented instructions, decimal mode and the exact bus cycles of each instruction
- **ANTIC**: All display list modes, scrolling, display list and vertical blank interrupts, WSYNC, and the DMA cycles taken from the CPU
- **GTIA**: Players and missiles with collisions, priorities, the 9- and 16-color modes, and register changes in the middle of a line
- **POKEY**: Four sound channels with all distortions, 16-bit and high-pass modes, timers, keypad scanning and analog sticks
- **Cartridges**: 4, 8, 16 (one or two chips), 32 and 40 KB (Bounty Bob), and Super Cart 64-512 KB
- **Controllers**: Up to four, with analog stick, two fire buttons and keypad
- **Debugger** and **save states**
- 336×240 picture, including the border

**Known Limitations**:
- The trackball controller is not emulated as such; games that use it can be controlled with an analog stick
- The expansion port and light pen are not emulated (no released 5200 product used them)

**Controls**: See [Atari 5200 Controller Input](controls.md#atari-5200-controller-input).

---

### Atari 7800

**Status**: 🚧 In Development  
**Coverage**: The hardware that games use is emulated, but it has only been checked with small test programs so far. Please [report](https://github.com/Hexagon/hemulator/issues/new?template=bug_report.yml) how games run.

The Atari 7800 ProSystem (1986) is a console with a video chip, MARIA, that draws large numbers of moving objects, and the sound chip of the Atari 2600.

**ROM Format**: Images with a header (.a78). The header names the cartridge type and the television standard. Raw images work with the .a78 extension or `--system atari7800`; their cartridge type is guessed from the size.

**BIOS**: Not needed. An original BIOS (4 KB NTSC or 16 KB PAL) can be mounted or chosen with `--bios`. It shows the logo and refuses cartridges without a valid signature, which includes some homebrew.

**Features**:
- **CPU**: 6502C @ 1.79 MHz with undocumented instructions, and slower access to the TIA and RIOT
- **MARIA**: Display lists, 160A/B and 320A/B/C/D modes, indirect mode, holey DMA, kangaroo mode, display list interrupts, WSYNC, and the time that DMA takes from the CPU
- **Sound**: TIA, and POKEY on cartridges
- **Cartridges**: Up to 52 KB flat, SuperGame (with RAM or a ninth bank), Activision and Absolute boards
- **Controllers**: Two joysticks with two buttons, and the console's Reset, Select and Pause
- **NTSC and PAL**, chosen by the cartridge
- Difficulty switches, in **View → Machine**
- **Debugger** and **save states**
- 320×240 picture (PAL: 320×288)

**Known Limitations**:
- Atari 2600 cartridges do not run in this system; open them as Atari 2600 games instead
- The High Score Cart and SaveKey are not emulated, so high scores are not kept
- Light gun, paddles, trackball, keypad and driving controller are not emulated
- No YM2151 sound, and no Souper, Banksets or HALT-banked RAM cartridges (recent homebrew)

**Controls**: See [Atari 7800 Controller Input](controls.md#atari-7800-controller-input).

---

### Game & Watch

<a id="game--watch"></a>

**Status**: ✅ Functional

Nintendo's Game & Watch handhelds (1980–1991) and the Elektronika games made in the Soviet Union. All of them run on a small Sharp microcontroller with a watch crystal.

**Hardware**:
- **CPU**: Sharp SM500, SM5A, SM510, SM511 and SM512, 4-bit @ 32.768 kHz
- **Display**: LCD segments, on one or two screens
- **Audio**: piezo buzzer; the SM511 and SM512 play melodies from their own ROM

**Supported files**:
- **`.zip`**: a MAME ROM set such as `gnw_popeye.zip`, with the program and the `.svg` artwork. 79 games are known: 59 by Nintendo and 20 by Elektronika. Use sets that hold all files of the game (merged or non-merged)
- **`.gw`**: files made by LCD-Game-Shrinker, in all its variants (LZ4, ZLIB, LZMA, JPEG background). These also cover games from other makers

`.mgw` files from gw-libretro are not supported. They contain a simulation of the game in a script, not the program of the original chip. Hemulator says so when you open one.

**What works**:
- All CPUs (SM500, SM5A, SM510, SM511, SM512), with picture and sound
- Button wiring for every known game, including two-player Micro Vs. System models
- LCD response time, so there is no flicker
- Save states and the debugger

**Known limitations**:
- MAME's separate artwork archives with backdrops and cases are not used, so panorama and tabletop games lack their colors
- Raw program dumps without artwork are not supported

**Controls**: See [Game & Watch Input](controls.md#game-watch-input).

---

### Mega Drive

**Status**: ✅ Functional

Sega Mega Drive / Genesis (1988) — one of the defining 16-bit home consoles.

**Files**: `.md`, `.gen`, `.bin` and `.smd` (undone while loading). No BIOS is needed.

**Hardware**:
- **Main CPU**: Motorola 68000 @ 7.67 MHz (NTSC)
- **Sound CPU**: Zilog Z80 @ 3.58 MHz (NTSC)
- **VDP**: 315-5313 — 64KB VRAM, two planes, window, 80 sprites
- **FM Synth**: Yamaha YM2612 (6 FM channels, one of which can play samples)
- **PSG**: SN76489 (4 channels, integrated in VDP)

**What Works**:
- All chips run on one master clock. The VDP does each memory access in its slot, so effects in the
  middle of a line, DMA speed and the FIFO behave as on the console
- Shadow and highlight, interlace with double height, all scroll modes
- YM2612 incl. LFO, SSG-EG, CSM and the converter of the first model
- Pads with three and six buttons in both ports
- Save RAM, kept in `saves/<rom_hash>/saveram.srm`. Another file (`.srm`, `.sav`) can be mounted
- Bank switching (SSF2 mapper) for ROMs above 4 MB
- NTSC and PAL; the ROM header decides, or **View → Machine**, which also has the kind of pads
- Save states, debugger, tile and palette viewer

**Known Limitations**:
- No saves on serial EEPROM, no multitap, light guns or mouse
- No Master System mode, Mega-CD or 32X

**Controls**: See [Mega Drive Input](controls.md#mega-drive-input).

### C64 (Commodore 64)

<a id="c64-commodore-64"></a>

**Status**: ✅ Functional

The Commodore 64 (1982) is one of the best-selling home computers of all time, known for its
VIC-II graphics and SID sound.

**ROMs (required)**: KERNAL (8 KB), BASIC (8 KB) and character ROM (4 KB), and for disks the ROM of
the 1541 drive (16 KB). Put them next to the program, or in a folder `roms` or `bios` there: they are
found by their contents, whatever their names are. They can also be mounted one by one under Mount
Points. Cartridges for the Ultimax memory map run without ROMs.

**File formats**:

| Files | Kind | Start |
|-------|------|-------|
| `.prg`, `.p00`, `.t64` | Program | Loaded and run |
| `.d64`, `.g64` | Disk for the 1541 | `LOAD"*",8,1` and `RUN` are typed. Changes are written to the file within 2 seconds |
| `.tap`, `.wav` | Tape | `LOAD` and `RUN` are typed. Programs can also be saved on a tape |
| `.crt`, `.bin` | Cartridge | At power on |

New, empty disks and tapes are made with **New...** under Mount Points. A disk is swapped by ejecting it and
mounting the next one, without a reset.

**What Works**:
- Five models: C64 and C64C, each in PAL and NTSC, and the early NTSC machine with 64 cycles per line
- VIC-II with all graphics modes and the effects that depend on exact timing: open borders, FLD, FLI, line crunch, sprite multiplexing and stretching, light pen
- SID 6581 and 8580 with combined waveforms and filters
- 1541 with its own processor and a magnetic disk surface, so that fast loaders work
- Cartridges: standard and Ultimax, Ocean, Magic Desk, Simons' BASIC, Epyx FastLoad, Warp Speed, Zaxxon, Dinamic, Fun Play, Super Games, C64 Game System, RGCD, Pagefox, Final Cartridge III, Action Replay, Atomic Power, Retro Replay, Nordic Replay and EasyFlash
- Memory expansions: REU (128 KB to 16 MB) and GeoRAM
- Joysticks, paddles and the 1351 mouse, in either control port

**Machine settings** (**View → Machine**): model, memory expansion, what is plugged into the
control ports, the port of the first joystick, what the
joystick keys do, and the freeze button of the cartridge.

**Keyboard**: keys are where they are on the C64, whatever is printed on yours.

| C64 | Your keyboard |
|-----|---------------|
| RUN/STOP | Esc |
| RESTORE | Page Up |
| Commodore key | Left Ctrl |
| CTRL | Tab |
| CLR/HOME, INST/DEL | Home, Backspace |
| Arrow left | Key left of 1 |
| Arrow up | Delete |
| £ | Insert |
| + - | The two keys to the right of 0 |
| @ * | The two keys to the right of P |
| : ; | The two keys to the right of L |
| = | End, or the key next to Enter |

**Joysticks**: the first player is in port 2, which most games use. The keys bound to it (arrows and Z)
type while a program waits for text, and are the joystick otherwise. **Machine → Keys bound to the joystick**
changes that. The second button (X) is the space bar. Some games read port 1:
swap the ports with **Machine → First joystick in**.

**Mouse and paddles**: choose them with **Machine → Control port 1** and **Control port 2**. Programs with a
mouse nearly always want it in port 1. If the mouse of a program does not move, reset, as
some look for it only when they start. Click the picture to move the mouse or the first paddle with yours; see
[Controls](controls.md#c64-input).

**Known Limitations**:
- One disk drive. No 1571 or 1581, and no NIB or P64 images
- No printer or user port
- Not all cartridge types: Super Snapshot, GMOD2, Final Cartridge I, KCS Power, Comal 80 and others are refused with a message


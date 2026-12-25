# TODO

## Game Boy
- [ ] **Commercial games**: the rewritten core has been checked with test ROMs, random programs and against Gambatte, but Tomb Raider (Game Boy Color) is the only commercial game compared so far. — `crates/systems/gb/`
- [ ] **Link cable**: the serial port behaves as if nothing is connected; connect two instances. The infrared port could use the same connection. — `crates/systems/gb/src/serial.rs`
- [ ] **MBC6 and TAMA5**: controllers of a few Japanese games. — `crates/systems/gb/src/cartridge/mod.rs`
- [ ] **Rumble**: `GbSystem::is_rumbling()` is not sent to the gamepad. — `crates/frontend/gui/src/main.rs`
- [ ] **Game Boy Camera picture**: the sensor sees a pattern; let the user mount a picture. — `crates/systems/gb/src/cartridge/camera.rs`
- [ ] **More models**: Super Game Boy (borders, palettes), Game Boy Pocket, Game Boy Advance in Game Boy mode and the first revisions of each differ in start state and timing. — `crates/systems/gb/src/lib.rs`
- [ ] **DMG window race**: LCDC writes that turn the window or the sprites off or on in the dot after the window starts differ from Gambatte. — `crates/systems/gb/src/ppu.rs`

## N64

### High
- [ ] **VR4300 timing/cycle tests**: n64-systemtest `timing`/`cycle`/`cop0hazard` builds fail 5 tests (when COP0 Random starts to count after a write, CTC1 exception timing). — `crates/core/src/cpu_vr4300/`
- [ ] **RSP recompiler: vector unit**: COP2 computational instructions and LWC2/SWC2 still call the interpreter's vector unit from compiled code (the multiply instructions are branchless and vectorized; ~10 % of the emulation thread left). Compiling them to Cranelift SIMD (i16x8) is the remaining step. — `crates/systems/n64/src/rsp/jit.rs`, `crates/systems/n64/src/rsp/vu.rs`
- [ ] **VR4300 recompiler: remaining instructions**: the block engine and Cranelift recompiler (`block.rs`, `jit.rs`) compile integer ALU, branches, cached loads/stores (also LWC1/LDC1/SWC1/SDC1) and moves to and from the FPU; COP1 arithmetic, compares and conversions, multiply/divide, unaligned loads/stores (LWL/LWR...) and TLB-mapped accesses still call the interpreter. Registers live in memory (no register allocation across instructions) to keep compile time low. In Donkey Kong 64's level demo MUL.S and ADD.S were the most common of those calls; they need the exact FCR31 flags and exceptions. Test with `cargo test -p emu_core --features vr4300-jit` (without the feature the recompiler is not built and its tests only check the interpreter). — `crates/core/src/cpu_vr4300/`
- [ ] **Below full speed in heavy 3D scenes**: Donkey Kong 64's level demos (frames 1200-4200 after skipping the intro) run at about 35 fps headless on a slow 4-core cloud VM (2.1 GHz) with both recompilers and the threaded RDP. Of each frame the CPU takes about half and the RSP a third. Profile that part, not only the intro (`N64_STATE_IN` of `n64_headless` starts there). — `crates/systems/n64/`
- [ ] **RSP single-step**: SP_STATUS single-step bit is stored but not executed. — `crates/systems/n64/src/rsp/mod.rs`

### Medium
- [ ] **PI BSD domain timing**: PI DMA/IO busy durations follow ares (RCP clocks); per-domain latency/pulse/page/release timing from BSD registers is stored but not used. Reads with timings too fast for a ROM (latency and pulse width 2) also succeed; the MGC 2011 demo expects them to fail and otherwise writes "FAIL". — `crates/systems/n64/src/pi.rs`
- [ ] **RDP 1-cycle LOD_FRAC**: in 1-cycle mode the combiner's LOD_FRAC is computed with the 2-cycle LOD path (parallel-rdp leaves it undefined; krom captures show it is computed). Hardware value for non-trivial LODs unverified. — `crates/systems/n64/src/rdp/raster.rs`
- [ ] **RDP unsupported TMEM loads**: LOAD_* with mismatched texture-image/tile sizes, 4bpp images or non-RGBA 32-bit tiles are ignored (hardware produces garbage). — `crates/systems/n64/src/rdp/texture.rs`
- [ ] **RDP chroma key**: SET_KEY_R/GB are stored but the key test is not applied in the blender. — `crates/systems/n64/src/rdp/raster.rs`
- [ ] **VI filters**: VI scanout implements geometry/scaling/interlace but not anti-aliasing, divot, dither filter or gamma. — `crates/systems/n64/src/vi.rs`
- [ ] **Rumble Pak / Transfer Pak**: The accessory slot only has a Controller Pak variant; add `Accessory::RumblePak` (answer 0x80 at 0x8000, motor on writes to 0xC000, host rumble via SDL) and Transfer Pak. — `crates/systems/n64/src/accessory.rs`
- [ ] **Controller Pak on controllers 2-4**: only controller 1 has a pak (one `ControllerPak1` mount point / save file); multi-bank (>32 KB) paks are not supported. — `crates/systems/n64/src/lib.rs`

### Low
- [ ] **Games with a cartridge clock** (Animal Forest): the real-time clock on the joybus is not emulated. — `crates/systems/n64/src/pif.rs`
- [ ] **RDP thread count in the GUI**: the threaded RDP's worker count is only set by `HEMU_N64_RDP_THREADS` or `N64System::set_rdp_threads`; add a setting to `config.json`/the GUI. — `crates/systems/n64/src/bus.rs` (`default_rdp_threads`)
- [ ] **RDP front-end cost**: in threaded mode the emulation thread still spends ~8 % of its time parsing commands and running TMEM loads (gather over all 2048 TMEM words per load); a direct-copy fast path for simple loads would cut it. — `crates/systems/n64/src/rdp/texture.rs`
- [ ] **Memory and RDP timing are estimates**: cache fills, write-backs, uncached reads, waiting for the RDP's memory traffic and the RDP's own drawing time use typical values; load interlocks, a full CPU write buffer and DMA traffic are not counted. krom's `MenWithoutHats-SafetyDance` and `ResidentEvil2` videos, which draw without waiting for the RSP, sometimes show an unfinished lower edge. Measure on a console if possible. — `crates/core/src/cpu_vr4300/mod.rs`, `crates/systems/n64/src/rdp/timing.rs`, `crates/systems/n64/src/bus.rs` (`RDP_MEMORY_WAIT`)
- [ ] **CIC-6105 challenge**: the PIF answers the challenge (command bit 1), but no game here has asked for it yet, so the answers are unverified; it also answers when the cartridge has another CIC. — `crates/systems/n64/src/pif.rs`

## Game & Watch

### Medium
- [ ] **Test more games with real ROMs**: Only Popeye (SM5A) has been compared with MAME in full. The SM510, SM511 and SM512 are checked with generated programs, but no game for them has been run. — `crates/systems/gameandwatch/src/games.rs`

### Low
- [ ] **Case artwork**: MAME's optional artwork archives (backdrop and case) are not used; panorama and tabletop games lack their colors. — `crates/systems/gameandwatch/src/mame.rs`
- [ ] **Other LCD handhelds**: The chips also cover Tiger, Konami and Gakken games. They need entries in the game table. — `crates/systems/gameandwatch/src/games.rs`
- [ ] **Two special Elektronika models**: `elbaskb` (LED display) and `uchitari` (calculator keypad) are not in the game table. — `crates/systems/gameandwatch/src/games.rs`

## GBA

### High
- [ ] **Affine ref point writes via DMA**: Verify HBlank DMA correctly updates PPU affine reference points for Mode 7 games (F-Zero, Mario Kart)
- [ ] **Medal of Honor white screen**: HBlank polling loop — verify HBlank timing fix resolves the issue

## Nintendo DS

### High
- [ ] **3D engine**: geometry commands, polygons, textures. Most games draw part of their picture in 3D (Mario in New Super Mario Bros., all of Mario Kart DS). — `crates/systems/nds/src/gpu.rs`
- [ ] **Touch screen and SPI**: the touch screen, firmware (user settings) and power management on the ARM7's SPI bus. — `crates/systems/nds/src/io.rs`

### Medium
- [ ] **Sound**: 16 channels and capture, on the ARM7. — `crates/systems/nds/src/lib.rs`
- [ ] **Windows, blending, mosaic** in the 2D engines. — `crates/systems/nds/src/gpu.rs`
- [ ] **RTC**: the clock on the ARM7 (Pokémon). — `crates/systems/nds/src/arm7.rs`
- [ ] **Save states and debugger**. — `crates/systems/nds/src/lib.rs`

### Low
- [ ] **Save chip kind**: without a save file it is guessed from the game's first write. — `crates/systems/nds/src/backup.rs`

## PS1

### Medium
- [ ] **DMA/GPU timing details** — DMA bursts hold the CPU off the bus completely (hardware lets it keep running from the cache and scratchpad); burst costs are fitted averages (Jakub dma/chopping within about 5 %); the GPU render time is per pixel only (no per-line or texture-cache cost; gpu/bandwidth within 5 %) and commands never overlap (Amidog pipe_line draws a rectangle while a fill still runs). — `crates/systems/ps1/src/bus.rs`, `crates/systems/ps1/src/gpu/mod.rs`
- [ ] **MDEC timing and IDCT rounding** — The decode time per block is an estimate; the IDCT's intermediate rounding is unknown, so about one sample in six differs by 1 from hardware (Jakub mdec/8bit). After the last manual 1F801820h read the output-empty flag is set, so Jakub's mdec/frame-15bit (non-DMA read loop) hangs on its last stripe. — `crates/systems/ps1/src/mdec.rs`
- [ ] **XA emphasis and sound map** — XA-ADPCM emphasis (subheader bit 6) and CD-ROM "sound map" playback (ADPCM written by the CPU to 1F801801.1) are not implemented. — `crates/systems/ps1/src/xa.rs`, `crates/systems/ps1/src/cdrom.rs`
- [ ] **Gran Turismo stops after its notice screens** — Gran Turismo (Europe) goes black after the NOTICE screen: the CPU stays in the kernel interrupt handler while the drive reads 2340-byte XA-filtered sectors (Setmode E8h) near LBA 254000 with an INT1 pending. Not retried since DICR, the GPU interrupt and CPU interrupt timing were corrected (no copy of the game available). — `crates/systems/ps1/src/cdrom.rs`

- [ ] **CPU: remaining timing** — Memory delays are fixed defaults instead of the MEMCTRL delay registers (the 4-entry write queue is modelled, but I/O store costs are assumed equal to loads); no load-use interlocks. — `crates/core/src/cpu_mips_r3000a.rs`, `crates/systems/ps1/src/bus.rs`

### Low
- [ ] **CD-ROM seek model and sound map** — Seek time is linear in distance (0.1 s + 100 cycles/sector); the drive does not hover around the target while paused (GetlocP differs slightly from hardware); sound-map (ADPCM from RAM) registers are ignored. — `crates/systems/ps1/src/cdrom.rs`
- [ ] **GUI reads whole disc images for hashing** — Opening a .bin loads the full file to compute the save-state hash before the disc is opened lazily. — `crates/frontend/gui/src/loader.rs`
- [ ] **SIO0 details** — JOY_STAT baud timer bits, RX/TX interrupt modes and DualShock rumble output to the frontend are not implemented; no multitap, mouse, Guncon or neGcon. — `crates/systems/ps1/src/sio.rs`, `crates/systems/ps1/src/pad.rs`

## NES

Test-ROM status (christopherpow/nes-test-roms, 84/92 text-reporting ROMs pass; harness: `cargo test -p emu_nes --release testrom_harness -- --ignored` with `NES_TESTROMS=<rom>`).

### Medium
- [ ] **Unused APUs in the core** (#953): `Rp2a03Apu` and `Rp2a07Apu` are not used by any system and lack the sweep units. Move the APU of the NES there or remove them. — `crates/core/src/apu/`
- [ ] **OAMDATA ($2004) reads during sprite evaluation**: $FF on dots 1–64 is implemented; dots 65–256 should return the OAM byte being evaluated and dots 257–340 $FF. — `crates/systems/nes/src/ppu.rs`
- [ ] **DMA/DMC bus conflicts**: DMC DMA is clocked after each instruction and always takes 4 cycles, so the halted CPU's repeated $2007/$4016 reads (dmc_dma_during_read4) and the shorter DMC DMA during OAM DMA (sprdma_and_dmc_dma) are not emulated. Needs DMC clocking in the bus access path. — `crates/systems/nes/src/lib.rs`, `crates/systems/nes/src/bus.rs`
- [ ] **Odd-frame dot skip timing** relative to enabling BG (ppu_vbl_nmi 10-even_odd_timing, test 3: a PPUMASK write a few dots after the skip point should still cause the skip). — `crates/systems/nes/src/ppu.rs`
- [ ] **Scanline rendering granularity**: background/sprite content is rendered per scanline at dot 0 (palette and mask are per dot), so mid-scanline scroll/bank changes take effect on the next line. — `crates/systems/nes/src/ppu.rs`
- [ ] **Sound of the Sunsoft 5B** and the samples of the Jaleco boards 72, 86 and 92: the registers are ignored. — `crates/systems/nes/src/mappers/board/`
- [ ] **Flash memory of UNROM 512 (30)**: homebrew that saves to the cartridge cannot. — `crates/systems/nes/src/mappers/board/latch.rs`

## SNES

### High
- [ ] **Super FX: verify with commercial games**: GSU core passes all krom GSU tests, but Star Fox, Stunt Race FX, Yoshi's Island and Doom have not been run yet. — `crates/systems/snes/src/coprocessors/superfx/`
- [ ] **VRAM DMA under forced blank**: DMA to VRAM while an HDMA table blanks some lines loses writes (krom GSU 8bpp demos show a split image although GSU RAM is correct). — `crates/systems/snes/src/ppu.rs`
- [ ] **Offset-per-tile in mode 6**: how the columns and offsets count in high resolution is a guess; the reference emulators do not agree. — `crates/systems/snes/src/ppu/render.rs`

### Medium
- [ ] **SPC700 per-access timing**: The SPC700 core executes instructions atomically, so all I/O accesses of an instruction are treated as happening on its last cycle. Exact for the usual `MOV dp,A`/`MOV A,dp` patterns, but read-modify-write or multi-access instructions on $F0-$FF can be off by a cycle or two. — `crates/core/src/cpu_spc700.rs`, `crates/core/src/apu/spc700.rs`

## Atari 2600

### Medium
- [ ] **Flash memory with two banks**: the LPC2104-2106 on DPC+/CDF cartridges with 128 KB read two banks of flash memory at the same time. The model has one bank, as in the LPC2103, so ARM code waits a few clocks too long after some branches there. — `crates/systems/atari2600/src/cartridge/flash.rs`
- [ ] **Paddles that the detection misses**: Canyon Bomber and Tacscan look at a paddle once per frame, and some games read them only after a menu, so they must be chosen in the GUI. — `crates/systems/atari2600/src/controller.rs`
- [ ] **Light gun and what it sees**: the sensor reacts to the beam wherever it is, also where the picture is black. — `crates/systems/atari2600/src/controller.rs`
- [ ] **More controllers**: SaveKey/AtariVox, QuadTari, MindLink, KidVid, CompuMate. — `crates/systems/atari2600/src/controller.rs`

### Low
- [ ] **Rare boards**: 4A50, CTY, TVBoy, ELF, BUS and MovieCart. — `crates/systems/atari2600/src/cartridge/mod.rs`
- [ ] **FA2 flash memory**: the 256 bytes that can be kept in flash are not saved. — `crates/systems/atari2600/src/cartridge/mod.rs`
- [ ] **Supercharger tape as sound**: loads are instant from decoded images; WAV recordings and the original BIOS are not supported. — `crates/systems/atari2600/src/cartridge/supercharger.rs`
- [ ] **Player 2 keypad keys**: a second keypad (Basic Programming, Brain Games) has no default keys. — `crates/frontend/gui/src/input.rs`

## Atari 400/800, XL and XE

### High
- [ ] **Check with games**: only test programs (Acid800, our own) and programs made with cc65 have been run, all with the built-in OS. Compare games, demos and the original ROMs with another emulator or a computer. — `crates/systems/atari800/src/`

### Medium
- [ ] **Protected disks**: `.atx` images, with the position of each sector, double and missing sectors. The drive then has to turn. — `crates/systems/atari800/src/disk.rs`
- [ ] **Turbo tapes**: the chunks `pwms`, `pwmc`, `pwmd` and `pwml` are refused. — `crates/systems/atari800/src/tape.rs`
- [ ] **PAL colors**: the palette is that of NTSC. — `crates/core/src/atari8/gtia.rs`

### Low
- [ ] **Recording on tape**: the serial output goes nowhere while the motor runs. — `crates/systems/atari800/src/serial.rs`
- [ ] **High-speed drives**: commands of the Happy, Speedy and US Doubler, and other speeds than 19200 bits per second. — `crates/systems/atari800/src/serial.rs`
- [ ] **Rare cartridges**: AST, aDawliah, The!Cart and Atrax boards with swapped address lines. Also the flash memory of Atarimax and others, which cannot be written. — `crates/systems/atari800/src/cartridge.rs`
- [ ] **Artifact colors**: only pairs of pixels are looked at, not the signal. — `crates/systems/atari800/src/system.rs`
- [ ] **Light pen, printer, 850 interface**. — `crates/core/src/atari8/antic.rs`, `crates/systems/atari800/src/serial.rs`

## Atari 7800

### High
- [ ] **Check with games**: only our own test ROM and unit tests have been run. Compare homebrew and commercial games with another emulator or a console, above all the DMA timing. — `crates/systems/atari7800/src/maria.rs`

### Medium
- [ ] **High Score Cart and SaveKey**: high scores are not kept. The cart has 2 KB of battery RAM at $1000 and a ROM at $3000; the SaveKey is an I2C EEPROM on port 2. — `crates/systems/atari7800/src/cartridge.rs`
- [ ] **Controllers**: light gun, paddles, trackball, keypad, driving controller. The header (bytes 55 and 56) names them; the Atari 2600 crate has most of them. — `crates/systems/atari7800/src/controller.rs`
- [ ] **Boards of recent homebrew**: Souper, Banksets and HALT-banked RAM are refused, and the YM2151 is silent. — `crates/systems/atari7800/src/cartridge.rs`

### Low
- [ ] **Atari 2600 mode**: a real console also runs 2600 cartridges, when the BIOS finds no signature. — `crates/systems/atari7800/src/bus.rs`
- [ ] **Inspector tabs**: palettes and display lists, as for the other systems. — `crates/frontend/gui/src/egui_ui/inspector_tabs.rs`

## SG-1000 / SC-3000

### Low
- [ ] **Graphic board pen in the GUI**: `Sg1000System::set_pen` takes the pen position, but the frontend does not send the mouse position. `TabManager::emulator_pointer` has it. — `crates/frontend/gui/src/main.rs`
- [ ] **SF-7000 disk station**: 64 KB RAM, a 765 floppy controller, a second 8255 in strobed mode and an 8251 UART. — `crates/systems/sg1000/src/bus.rs`
- [ ] **8255 modes 1 and 2**: only plain input and output (mode 0) is implemented. — `crates/core/src/ppi_8255.rs`
- [ ] **Multi-game cartridges**: cartridges with their own bank registers (such as the Survivors multicart) are not recognized. — `crates/systems/sg1000/src/cartridge.rs`

## MSX / MSX2

### Medium
- [ ] **Recognize save RAM**: the mappers with a battery must be chosen by hand. A program that selects a bank beyond its ROM and writes there has it. — `crates/systems/msx/src/cartridge.rs`

### Low
- [ ] **Clock RAM**: the 26 half bytes that BASIC keeps its settings in are not saved to disk. — `crates/systems/msx/src/bus.rs`
- [ ] **Disk images with whole tracks**: DMK files, for copy-protected disks. `FloppyDrive` works with raw tracks but stores sectors only. — `crates/core/src/floppy/drive.rs`
- [ ] **Printer**: port 91h goes nowhere; it says that it is busy. — `crates/systems/msx/src/bus.rs`

## Mega Drive / Genesis

### Medium
- [ ] **Commercial games not tested**: Verified with homebrew demos against BlastEm and Genesis Plus GX only. — `crates/systems/megadrive/src`
- [ ] **EEPROM saves**: Cartridges with a serial EEPROM (type `$40` in the header, and those that do not declare it) cannot save. — `crates/systems/megadrive/src/cartridge.rs`

### Low
- [ ] **Mode 4**: The picture of the Master System mode is not drawn. — `crates/systems/megadrive/src/vdp/render.rs`
- [ ] **Other controllers**: Multitap (Team Player, 4 Way Play), light guns, mouse. — `crates/systems/megadrive/src/pad.rs`
- [ ] **Other cartridge hardware**: Sonic & Knuckles lock-on, the SVP chip, unlicensed mappers with protection. — `crates/systems/megadrive/src/cartridge.rs`
- [ ] **Late Overdrive 2 scenes**: A few hundred pixels at the left border differ from BlastEm from frame 8250 on; which one is right is not known. — `crates/systems/megadrive/src/vdp`
- [ ] **TMSS**: Consoles from 1990 on lock the VDP until the program writes "SEGA"; this one is the first model. — `crates/systems/megadrive/src/bus.rs`
- [ ] **Mega-CD and 32X**

## Saturn

### High
- [ ] **Check with commercial games**: sixteen homebrew programs and demos look and sound as in another emulator, but hardly any commercial games have been tried. — `crates/systems/saturn/`
- [ ] **SH-2 cache contents and bus conflicts**: the cache only decides how long an access takes. Programs that depend on stale lines differ, and the CPUs do not wait for each other or for SCU DMA. — `crates/core/src/cpu_sh2.rs`, `crates/systems/saturn/src/bus.rs`

### Medium
- [ ] **Speed**: a frame takes up to 12 ms on a slow cloud computer with both CPUs busy. Skip idle loops, cache decoded instructions, and draw the VDP2 lines in another thread. — `crates/core/src/cpu_sh2.rs`, `crates/systems/saturn/src/vdp2.rs`
- [ ] **Cartridges**: a 4 MB RAM cartridge is always inserted. Add the 1 MB one, backup memory and ROM cartridges, and a choice. — `crates/systems/saturn/src/bus.rs`
- [ ] **Controllers**: mouse, racing wheel, Mission Stick, light gun, keyboard and multitap. — `crates/systems/saturn/src/smpc.rs`

### Low
- [ ] **Replacement BIOS: font**: the BIOS leaves its font in the memory of the VDP2, and some homebrew uses it. — `crates/systems/saturn/src/bios.rs`
- [ ] **SH-2 pipeline stalls**: using a value right after its load costs no extra cycle. — `crates/core/src/cpu_sh2.rs`
- [ ] **SCSP slot timing and MIDI output**: all slots are computed at once for a sample, and MIDI output only accepts bytes. — `crates/core/src/apu/scsp.rs`
- [ ] **MPEG card** and R-W subcode. — `crates/systems/saturn/src/cdblock.rs`
- [ ] **Inspector tabs** for the VDP1 command list, the VDP2 screens and the SCSP slots. — `crates/frontend/gui/src/egui_ui/inspector_tabs.rs`

## Commodore 64

### Medium
- [ ] **Few commercial games tested**: Besides the VICE project's test programs, only a handful of games (one tape with a turbo loader, one disk, two single programs) have been started and played for a while, none to the end. Fast loaders on disk are covered by about thirty demos, but games with copy protection, and games on cartridge, are untested. — `crates/systems/c64/src`
- [ ] **Flash memory of the GMod2**: Tools that write games to the cartridge do not work. Saves in its EEPROM do. — `crates/systems/c64/src/cartridge/writable.rs`
- [ ] **More cartridge types**: Dela EP64, Rex EP256, Silverrock, Kingsoft, StarDOS, MMC Replay and the clock port are missing. — `crates/systems/c64/src/cartridge/mod.rs`

### Low
- [ ] **Mode changes within a character**: Changes of the graphics mode in $D011/$D016 differ from the real chip by a few pixels (VICII/videomode, modesplit). — `crates/systems/c64/src/vic.rs`
- [ ] **VSP bug**: Memory is not corrupted as on some machines when a program scrolls with DMA delay (VICII/vsp-tester). — `crates/systems/c64/src/vic.rs`
- [ ] **SID noise written back by combined waveforms**: Differs from the chips in some transitions (SID/wb_testsuite). — `crates/core/src/apu/mos_6581.rs`
- [ ] **CIA serial port corner cases**: The interrupt flag is off by a cycle in one test (cia-sdr-icr test 2). — `crates/core/src/mos_6526.rs`
- [ ] **Second drive, 1571 and 1581**: Only a 1541 as device 8. — `crates/core/src/commodore/drive_1541.rs`
- [ ] **P64 and NIB images**: Only D64 and G64. — `crates/core/src/commodore/disk.rs`
- [ ] **Head inertia of the 1541**: Steps take effect at once (drive/inertia). — `crates/core/src/commodore/drive_1541.rs`
- [ ] **Typing by character**: Keys are mapped by position only. — `crates/systems/c64/src/keyboard.rs`

## PC

### Medium
- [x] **PIT reload value 0**: ~~A reload of 0 should mean 65536, but in mode 3 the counter reloads to 0 and fires an interrupt on every PIT tick.~~ Modes 2 and 3 now wrap through 0xFFFF; IRQ 0 runs at 18.2 Hz. — `crates/systems/pc/src/pit.rs`
- [x] **Timer IRQ bypasses IVT**: ~~The hardware timer calls the emulated tick handler and far-calls INT 1Ch directly instead of vectoring through the INT 08h entry in the IVT (no FLAGS pushed, DOS/TSR hooks on INT 08h never run).~~ IRQs go through the 8259 PIC and the IVT/IDT; BIOS handlers are hookable ROM code. — `crates/systems/pc/src/cpu.rs`
- [x] **Hardware task switching**: ~~JMP/CALL to a TSS or task gate, task gates in the IDT and IRET with NT set raised #GP.~~ 286 and 386 TSS switches, task gates and nested-task IRET work. — `crates/core/src/cpu_8086/task.rs`
- [ ] **Segment limit checks**: Memory operands are not checked against segment limits/rights in protected or real mode (descriptor loads, gates and control transfers are). A word access at offset FFFFh in real mode should raise #GP/#SS (13/12); this is most of the remaining SingleStepTests 80386 real-mode failures. — `crates/core/src/cpu_8086/pmode.rs`
- [ ] **LOCK prefix #UD**: LOCK on instructions that cannot be locked (or with a register destination) should raise #UD. — `crates/core/src/cpu_8086.rs`
- [ ] **386 SIB quirk and undefined flags**: With SIB index 100b the 386 still scales the base; undefined flags after shifts, BTx, BSF/BSR, MUL/DIV and #DE differ from the real chip. Visible with `SST386_STRICT=1`. — `crates/core/src/cpu_8086/op386.rs`
- [x] **Windows 95 first boot**: ~~Looped on INT 5 (BOUND ignored segment overrides) and jumped to 0000:0000 on INT 68h (unused vectors were zero).~~ Fixed: BOUND decoding, all unused vectors point at the BIOS IRET. — `crates/systems/pc/src/cpu.rs`
- [ ] **IDE: DMA and more drives**: There is one hard disk and one CD-ROM drive, and data moves with PIO only. Packet commands for changers and multisession discs are missing. — `crates/core/src/ata/`, `crates/systems/pc/src/bus.rs`
- [x] **PIT counter latch**: ~~A latched count was only released in latch access mode, so later latches/read-backs returned a stale value (hung Windows 95 hardware detection).~~ Replaced by the complete `emu_core::pit_8254`. — `crates/core/src/pit_8254.rs`
- [x] **Paging and 32-bit segments**: ~~CR0.PG/CR3 unused; D/B bit ignored.~~ Two-level paging with TLB, #PF/CR2, accessed/dirty bits, CR0.WP and INVLPG; CS.D and SS.B select 32-bit defaults. Linux 2.0 boots. — `crates/core/src/cpu_8086/paging.rs`
- [x] **Floppy disk controller and DMA**: ~~No FDC or 8237 DMA.~~ `emu_core::fdc_82077` (3F0h-3F7h, IRQ 6) and two `emu_core::dma_8237` controllers with page registers; Linux's floppy driver loads Small Linux's root disk. — `crates/systems/pc/src/bus.rs`
- [ ] **x86 core: faster still**: `Cpu8086::run` hands x87, MMX, CMPXCHG/XADD, IRET, POPF and privilege changes to `step`, one at a time (3D programs in Windows 95 spend most of the time on that), and joins only 32-bit CMP/TEST with the jump after it. A recompiler (Cranelift, as for the VR4300) or hardware virtualization would be the next step if games need more than a Pentium 166. — `crates/core/src/cpu_8086/fast/`
- [ ] **Coprocessor for the 8086 to 486SX**: The x87 FPU (`emu_core::x87`) is on with the 486DX and Pentium models. `Cpu8086::set_fpu_fitted` can add it to the others, but the machine settings do not offer it, and it always behaves as a 387 (the 8087 and 287 have projective infinity and other small differences). — `crates/systems/pc/src/lib.rs`, `crates/core/src/x87/`
- [ ] **FDC: deleted data marks, scan commands, data rates**: READ/WRITE DELETED behave like the normal commands, SCAN EQUAL/LOW/HIGH return invalid, and the data rate is not checked against the medium. — `crates/core/src/fdc_82077.rs`
- [x] **Virtual-8086 mode**: ~~IRETD to VM=1 and V86 interrupt handling are not implemented.~~ IRETD/task switch into V86, IOPL-sensitive instructions, the ring 0 frame with the V86 segments and BIOS services called from V86 work. EMM386 4.49 runs DOS 6.22 in V86 (EMS, UMBs, DOS=HIGH). — `crates/core/src/cpu_8086/pmode.rs`
- [x] **Video BIOS port I/O from V86 mode**: ~~INT 10h programmed the VGA directly, so Windows 3.1's VDDVGA never saw mode sets it ran in a VM ("Video initialization failed" from `WIN /3`).~~ Port and font/clear accesses are recorded and, when the I/O bitmap traps them, replayed by the ROM runner as CPU instructions. Windows 3.1 runs in 386 enhanced mode. — `crates/systems/pc/src/bios_io.rs`
- [ ] **Video BIOS graphics-mode output from V86 mode**: Pixel writes (INT 10h AH=0Ch) and text drawn in graphics modes still write the planes directly instead of through the CPU, invisible to a V86 monitor that virtualizes video memory (windowed DOS graphics under Windows). — `crates/systems/pc/src/vga_int10.rs`
- [ ] **Pentium virtual mode extensions (CR4.VME/PVI)**: Not implemented; V86 monitors fall back to plain 386 V86 (only matters for the Pentium CPU models). — `crates/core/src/cpu_8086/pmode.rs`
- [ ] **HIMEM cannot control A20 after a reset from protected mode**: After EMM386 crashed into a triple fault, the warm boot that followed showed "Unable to control A20 line" (seen before the INT 15h AH=87h fix, not reproduced since). Check what a CPU-only reset leaves in the 8042 output port, port 92h and the HMA. — `crates/systems/pc/src/bus.rs`
- [x] **386 operand/address-size coverage**: ~~Many instructions ignored 0x66/0x67, `0F 80-8F` was missing, unknown 0F opcodes were skipped.~~ `cpu_8086/op386.rs` covers the 32-bit forms and the 386 0F integer instructions; undefined 0F opcodes raise #UD. HIMEM.SYS loads. — `crates/core/src/cpu_8086/op386.rs`
- [x] **Memory offsets above 64K**: ~~Memory operands wrapped at 64K even with 32-bit addressing.~~ 32-bit effective addresses reach the whole segment. — `crates/core/src/cpu_8086.rs`
- [ ] **Windows 3.1 tutorial reports "Invalid TrueType Font Detected"**: The Windows tutorial started from Setup fails with this error in standard mode; likely a CPU instruction or flag result the TrueType rasterizer depends on. — `crates/core/src/cpu_8086.rs`
- [x] **Shift stays down in DOS (FreeDOS key_press/key_release)**: ~~After Shift+key, later keys stayed shifted.~~ The BIOS ignored 0xAA (Left Shift break) as a keyboard self-test reply; fixed in the new INT 09h handler. After exiting Windows 3.1 it is likely the same cause but not re-verified. — `crates/systems/pc/src/bios_keyboard.rs`
- [ ] **BIOS Pause and SysReq keys**: Pause is recognised but does not hold the CPU in INT 09h until the next key, and SysReq does not call INT 15h AH=85h. — `crates/systems/pc/src/bios_keyboard.rs`
- [ ] **Keyboard scan code set 2/3 without 8042 translation**: The host keyboard always delivers set 1; a guest that turns translation off (some Linux setups) gets set 1 codes anyway. — `crates/core/src/kbc_8042.rs`
- [ ] **Debug register breakpoints**: DR0-DR7 are stored but never raise #DB. — `crates/core/src/cpu_8086/op386.rs`
- [x] **386 I/O permission bitmap**: ~~I/O in protected mode with CPL > IOPL always faults instead of consulting the TSS bitmap.~~ IN/OUT/INS/OUTS above IOPL and in V86 check the bitmap of a 386 TSS. — `crates/core/src/cpu_8086/pmode.rs`
- [x] **INT 15h AH=87h used the wrong descriptor offsets**: ~~Source/target bases were read from 1Ah/22h instead of 12h/1Ah and the copy honoured a closed A20 gate.~~ Follows the RBIL layout (with base bits 31-24) and copies with A20 open; EMM386 depends on it. — `crates/systems/pc/src/cpu.rs`
- [ ] **80286 LOADALL**: Not implemented (used by some HIMEM.SYS versions on 286). — `crates/core/src/cpu_8086.rs`
- [x] **Planar VGA**: ~~VRAM is flat; map mask, write modes, latches, bit mask and read modes are not applied to CPU accesses (mode 12h/Windows).~~ `emu_core::vga` models the planes and registers; the PC VGA adapter uses it with BIOS modes 00h-13h. — `crates/core/src/vga/mod.rs`
- [ ] **VGA underline**: CRTC register 14h is stored but not used when rendering (monochrome underline). — `crates/core/src/vga/mod.rs`
- [ ] **INT 10h from V86 mode with an EGA**: The register writes are not replayed as port accesses for the monitor, as they are for the VGA; it needs ROM tables of the EGA modes. — `crates/systems/pc/src/cpu.rs`
- [ ] **SVGA BIOS**: VESA functions 4F04h (save state), 4F0Ah (protected mode interface) and 4F15h (DDC) are not supported. — `crates/systems/pc/src/vbe.rs`
- [ ] **Sound Blaster 16 ADPCM and recording**: Compressed samples play as silence, and recording returns silence. — `crates/core/src/sound_blaster.rs`
- [ ] **3dfx Voodoo: drawing time and video filter**: Triangles and blits take no time, so programs run as fast as the CPU lets them. The filter that smooths the dithering in the video output, border colors, interlaced output and SLI are missing. — `crates/core/src/voodoo/`
- [ ] **3dfx Voodoo3 or Banshee**: Windows 2000 and XP have Direct3D drivers for these and not for the Voodoo Graphics and Voodoo2. The pixel pipeline in `emu_core::voodoo` is nearly the same; the 2D part, the PCI and AGP side and the video overlay are new. — `crates/core/src/voodoo/`
- [ ] **MIDI instruments**: The MPU-401 accepts MIDI in UART mode, but nothing plays it. — `crates/core/src/sound_blaster.rs`
- [ ] **CGA light pen**: Ports 3DBh and 3DCh and the position registers do nothing. — `crates/core/src/cga.rs`
- [x] **Serial ports**: ~~No 8250/16550 UART on COM1/COM2, so no serial mouse.~~ COM1/COM2 are 16550A UARTs (`emu_core::uart_8250`) on IRQ 4/3 with a Microsoft serial mouse (`emu_core::serial_mouse`) on COM1; INT 14h drives the UART. — `crates/systems/pc/src/serial.rs`
- [x] **Host mouse not connected in the GUI**: ~~The GUI did not capture the host mouse.~~ Clicking the PC display captures the mouse (SDL relative mode); Ctrl+F10 or focus loss releases it. — `crates/frontend/gui/src/main.rs`
- [ ] **Mouse capture in `--no-gui` mode**: The plain SDL2 window does not capture the mouse for the PC and the C64. — `crates/frontend/gui/src/window_backend/sdl2_backend.rs`
- [ ] **INT 14h without ROM stub cannot wait**: When INT 14h is intercepted inline (no BIOS POST), transmit/receive time out at once instead of polling for the BDA timeout. — `crates/systems/pc/src/cpu.rs`
- [ ] **UART parity/framing errors**: The emulated wire never corrupts data, so LSR parity/framing error bits are never set. — `crates/core/src/uart_8250.rs`
- [ ] **8042 translation off**: Host keys are always delivered as scan code set 1; with translation disabled the CPU should see set 2. — `crates/core/src/kbc_8042.rs`

## Frontend input

### Medium
- [ ] **Manual gamepad-to-player assignment**: Gamepads go to players in connection order; there is no setting to pin a specific controller to a player. — `crates/frontend/gui/src/main.rs` (`apply_controller_input`)
- [ ] **Raw joysticks without a GameController mapping**: Devices SDL does not recognise as gamepads are opened but cannot be bound (only GameController buttons/axes are bindable). — `crates/frontend/gui/src/input_mapper.rs`

## Reusable crates

Goal: publish parts that are useful to other projects. On hold: do not split anything out until the maintainer asks for it. Until then, make the code more generic when working on it anyway (see "Keep crates and chips generic" in `AGENTS.md`). Take one crate at a time and publish it from this workspace.

### Low
- [ ] **1. PC support chips as one crate**: 8259 PIC, 8254 PIT, 8237 DMA, 82077 FDC, 8042 keyboard controller, 8250 UART, MC146818 RTC and 8255 PPI. They do not depend on the rest of `emu_core`. Before publishing: review the public API, put `serde` behind a feature. — `crates/core/src/`
- [ ] **2. x86 CPU**: first fix the failing 80386 SingleStepTests (a sample of every 8th real-mode file on 2026-12-23: 18,736 of 221,800 failed), then remove the dependency on `emu_core::logging`. — `crates/core/src/cpu_8086.rs`, `crates/core/src/cpu_8086/`
- [ ] **3. VR4300 CPU (maybe)**: small audience; keep the Cranelift recompiler optional. — `crates/core/src/cpu_vr4300/`

Not planned for publishing, since crates.io already has several alternatives: Z80, 6502, 65C816, SPC700, SN76489, CD image reading.

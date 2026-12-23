# TODO

## Ignored Tests

All tests listed here were previously marked `#[ignore]` because they required an OpenGL
context. That blocker has been removed: a `SoftwareRdpRenderer` now serves as the default
renderer for `Rdp::new_for_test()`, so all N64 tests run in headless CI without any GL
setup. The "Ignored Tests" section can be considered complete; retained for reference only.

### N64 — ✅ Resolved (software renderer added)

#### Low
- [ ] **RDP thread count in the GUI**: the threaded RDP's worker count is only set by `HEMU_N64_RDP_THREADS` or `N64System::set_rdp_threads`; add a setting to `config.json`/the GUI. — `crates/systems/n64/src/bus.rs` (`default_rdp_threads`)
- [ ] **RDP front-end cost**: in threaded mode the emulation thread still spends ~8 % of its time parsing commands and running TMEM loads (gather over all 2048 TMEM words per load); a direct-copy fast path for simple loads would cut it. — `crates/systems/n64/src/rdp/texture.rs`
- [x] **Enable N64 system tests** (18 tests): Software renderer removes GL dependency — `crates/systems/n64/src/lib.rs`
- [x] **Enable N64 debugger tests** (5 tests): Software renderer removes GL dependency — `crates/systems/n64/src/debugger.rs`
- [x] **Enable RDP tests** (38 tests): Software renderer removes GL dependency — `crates/systems/n64/src/rdp.rs`
- [x] **Enable RSP HLE tests** (20 tests): Software renderer removes GL dependency — `crates/systems/n64/src/rsp_hle.rs`
- [x] **Enable GUI logging integration test** (1 test, `test_logging_n64_rdp_unknown_command`): Software renderer removes GL dependency — `crates/frontend/gui/tests/logging_integration.rs`

## Game Boy
- [ ] **Commercial games**: the rewritten core has only been checked with test ROMs, random programs and against Gambatte. — `crates/systems/gb/`
- [ ] **Link cable**: the serial port behaves as if nothing is connected; connect two instances. The infrared port could use the same connection. — `crates/systems/gb/src/serial.rs`
- [ ] **MBC6 and TAMA5**: controllers of a few Japanese games. — `crates/systems/gb/src/cartridge/mod.rs`
- [ ] **Rumble**: `GbSystem::is_rumbling()` is not sent to the gamepad. — `crates/frontend/gui/src/main.rs`
- [ ] **Game Boy Camera picture**: the sensor sees a pattern; let the user mount a picture. — `crates/systems/gb/src/cartridge/camera.rs`
- [ ] **More models**: Super Game Boy (borders, palettes), Game Boy Pocket, Game Boy Advance in Game Boy mode and the first revisions of each differ in start state and timing. — `crates/systems/gb/src/lib.rs`
- [ ] **DMG window race**: LCDC writes that turn the window or the sprites off or on in the dot after the window starts differ from Gambatte. — `crates/systems/gb/src/ppu.rs`

## N64

### Critical
- [x] **RSP LLE (M2)**: ~~RSP tasks ran through HLE.~~ RSP is now low-level emulated (scalar + vector unit, pipeline timing, SP DMA, DPC interface); all RSP/SP tests in n64-systemtest pass. The RSP HLE was removed. — `crates/systems/n64/src/rsp/`
- [x] **RDP LLE (M3)**: ~~HLE/OpenGL RDP path.~~ Replaced by a pixel-accurate software rasterizer (port of parallel-rdp) drawing straight into RDRAM; n64-systemtest passes 3721/3721. — `crates/systems/n64/src/rdp/`
- [x] **Donkey Kong 64 stalled after intro**: ~~PIF ignored the EEPROM probe on joybus channel 4.~~ PIF command list now parsed like hardware (0xFF padding, 0xFE end, channel 4 = cartridge EEPROM, error flags, command bit). DK64 plays the DK Rap intro. — `crates/systems/n64/src/pif.rs`
- [x] **AI (Audio Interface) model**: ~~no DMA FIFO or playback timing.~~ Ported ares' AI (2-entry FIFO, DACRATE timing, length countdown, interrupts); DK64 audio keeps playing. — `crates/systems/n64/src/ai.rs`
- [ ] **Save states only store the CPU registers**: `save_state()` leaves out RDRAM, TLB/CP0, FPU, caches and all RCP state (RSP, RDP, VI, AI, PI, SI, PIF), so loading a state does not restore the game although `supports_save_states()` returns true. — `crates/systems/n64/src/lib.rs`
- [ ] **Cartridge saves are not stored on disk**: EEPROM, SRAM and FlashRAM work, but the GUI never calls `get_save_data()`/`set_save_data()`, so saves disappear when the game is closed. Expose them as writable media like the Controller Pak. — `crates/systems/n64/src/lib.rs`, `crates/frontend/gui/src/main.rs`
- [ ] **VR4300 timing/cycle tests**: n64-systemtest `timing`/`cycle`/`cop0hazard` builds fail 9 tests (COP0 Random decrement per instruction, branch-in-delay-slot cycle behaviour, CTC1 exception timing). — `crates/core/src/cpu_vr4300/`
- [ ] **RSP recompiler: vector unit**: COP2 computational instructions and LWC2/SWC2 still call the interpreter's vector unit from compiled code (the multiply instructions are branchless and vectorized; ~10 % of the emulation thread left). Compiling them to Cranelift SIMD (i16x8) is the remaining step. — `crates/systems/n64/src/rsp/jit.rs`, `crates/systems/n64/src/rsp/vu.rs`
- [ ] **VR4300 recompiler: remaining instructions**: the block engine and Cranelift recompiler (`block.rs`, `jit.rs`) compile integer ALU, branches and cached loads/stores; COP1 (FPU), multiply/divide, LWC1/SWC1 and unaligned loads/stores (LWL/LWR...) still call the interpreter. Registers live in memory (no register allocation across instructions) to keep compile time low. — `crates/core/src/cpu_vr4300/`
- [ ] **Below full speed in heavy 3D scenes**: Donkey Kong 64's level demos (frames 1200-4200 after skipping the intro) run at about 30 fps headless on a 4-core host with both recompilers and the threaded RDP. Profile that part, not only the intro. — `crates/systems/n64/`
- [ ] **RSP single-step**: SP_STATUS single-step bit is stored but not executed. — `crates/systems/n64/src/rsp/mod.rs`
- [ ] **Save type detection for unlisted games**: The save-type database has been expanded with ~80 additional titles covering common N64 games. Unknown games silently receive `SaveType::None`. Consider implementing a checksum-based database fallback (e.g. using the ipl3 CRC or the CIC seed) so that unlisted games still get a sensible default. — `crates/systems/n64/src/cartridge.rs`

### High
- [x] **RDP Blend/Combine pipeline**: ~~`SET_OTHER_MODES` values are stored but never consumed by the rendering pipeline.~~ Implemented: (1) Z-buffer depth now correctly applied to `gl_Position` so GPU depth ordering matches the N64 scene depth; (2) new `draw_triangle_textured_shaded_zbuf` method applies colour-combiner MODULATE mode (TEXEL0 × SHADE) — RSP HLE passes per-vertex shade colours for lit textures; (3) alpha blending (src-alpha / 1-src-alpha) is automatically enabled when the FORCE_BL bit is set in `othermode_l`. Remaining: cycle type, full multi-cycle combine. — `crates/systems/n64/src/rdp.rs`, `crates/systems/n64/src/rdp_renderer_opengl.rs`, `crates/systems/n64/src/rsp_hle.rs`
- [x] **RDP textured triangle rendering**: ~~Texture coordinates from RSP vertex data are loaded but not used in triangle rasterization.~~ Implemented textured triangle rendering via `draw_triangle_textured_zbuf` with UV coordinate passthrough from RSP HLE when G_TEXTURE_ENABLE is active. — `crates/systems/n64/src/rdp.rs`, `crates/systems/n64/src/rsp_hle.rs`
- [x] **Per-draw texture re-upload (major perf bottleneck)**: ~~Every textured triangle call re-uploads the entire CPU-sampled texture to the GPU via `tex_image_2d`.~~ Implemented TMEM dirty tracking: `notify_tmem_loaded()` is called from `load_texture_to_tmem()` and `LOAD_TLUT`. The OpenGL renderer now skips both CPU sampling and `tex_image_2d` when TMEM is unchanged and tile dimensions match, reusing the existing GPU texture. Batching all triangles into a single draw call remains as a future improvement. — `crates/systems/n64/src/rdp_renderer_opengl.rs` (`upload_dynamic_texture`, `notify_tmem_loaded`), `crates/systems/n64/src/rdp.rs`

### Medium
- [x] **RSP ADPCM decode**: ~~The ADPCM command (0x01) currently writes silence.~~ Implemented VADPCM decoder with 2nd-order IIR prediction, 4-bit nibble decoding, and proper scale shifting. — `crates/systems/n64/src/rsp_hle.rs`
- [x] **RSP Audio RESAMPLE command**: ~~The RESAMPLE command (0x03) is currently a no-op.~~ Implemented linear interpolation resampling with 16-bit fixed-point pitch control. — `crates/systems/n64/src/rsp_hle.rs`
- [x] **RSP HLE Lighting**: ~~Lights were loaded but not applied to vertex colors.~~ Implemented directional lighting with normal transformation, ambient light accumulation, and per-vertex color calculation. — `crates/systems/n64/src/rsp_hle.rs`
- [x] **RSP HLE Back-face culling**: ~~Geometry mode G_CULL_FRONT/G_CULL_BACK flags were not enforced.~~ Implemented screen-space cross product culling for both front and back facing triangles. — `crates/systems/n64/src/rsp_hle.rs`
- [x] **RSP Audio ENVMIXER**: ~~ENVMIXER (0x0D) was a no-op.~~ Implemented envelope-controlled mixing that adds source samples to left/right channels with saturation. — `crates/systems/n64/src/rsp_hle.rs`
- [x] **PI register readback**: ~~PI_DRAM_ADDR and PI_CART_ADDR reads returned hardcoded 0.~~ Now return the stored values written by game code. — `crates/systems/n64/src/bus.rs`
- [x] **RSP F3DEX fog / clipping commands**: Implemented `G_MODIFYVTX` (vertex attribute modification: RGBA, ST, XY, Z), `G_RDPHALF_2` (now forwards the combined 2-word RDP command via stored `rdp_half`), and `G_SETPRIMDEPTH` (stores z/dz in `prim_depth_z`/`prim_depth_dz`). `G_LOAD_UCODE` and fog commands remain stubs. — `crates/systems/n64/src/rsp_hle.rs`
- [x] **RDP performance counters**: ~~`DPC_CLOCK`, `DPC_BUFBUSY`, `DPC_PIPEBUSY`, and `DPC_TMEM` registers return hardcoded 0.~~ All four counters now increment on each processed RDP command: `dpc_clock` +10/cmd, `dpc_pipebusy` +1 for triangle/rect cmds, `dpc_bufbusy` by total-commands-executed, `dpc_tmem` +1 per LOAD_TILE/LOAD_BLOCK. — `crates/systems/n64/src/rdp.rs`
- [x] **CPU overflow traps**: Signed arithmetic instructions (`ADD`, `ADDI`, `SUB`, `DADD`, `DADDI`, `DSUB`) now raise IntegerOverflow exception (code 12) on overflow, per MIPS III spec. — `crates/core/src/cpu_vr4300/`
- [x] **Interpreter speed ceiling**: Resolved by the threaded RDP and the VR4300/RSP recompilers (remaining speed work is listed separately). Idle-loop skip, batched RCP sync and an RSP decode cache took the DK64 intro from 27.6 to ~47 fps headless. The rest is spread out: CPU interpreter ~32 %, software RDP ~33 % (flat per-pixel), RSP ~12 %. Next steps: run the RDP on a worker thread (or parallel scanlines), then a CPU dynarec/block cache. — `crates/core/src/cpu_vr4300/`, `crates/systems/n64/src/rdp/`
- [x] **RDP texture filtering**: ~~SET_OTHER_MODES texture filter bits (point/bilinear/median) are stored but not applied.~~ `set_othermode()` now parses `sample_type` (bits 11-10 of othermode_h): value 2 (2×2 average) enables `GL_LINEAR`; others use `GL_NEAREST`. `execute_rdp_command` for `SET_OTHER_MODES` (0x2F) now delegates to `set_othermode()` so direct RDP display-list paths also apply the setting. — `crates/systems/n64/src/rdp.rs`, `crates/systems/n64/src/rdp_renderer_opengl.rs`
- [x] **SI (Serial Interface) DMA**: ~~SI DMA transfers were instant.~~ Now deferred by `SI_DMA_DELAY_CYCLES` (~750 cycles, ~8 µs at 93.75 MHz). SI_STATUS bit 0 reports DMA-busy during the delay; the MI_INTR_SI interrupt fires exactly when the counter reaches zero. SI_STATUS bit 12 mirrors the interrupt pending state. — `crates/systems/n64/src/bus.rs`
- [x] **RDRAM configuration registers (0x03F0_0000–0x03FF_FFFF)**: ~~Placeholder values.~~ RDRAM chips and RI are modelled (device IDs, delay/repeat-write quirk, current calibration, address mapping) so libdragon's cold-boot IPL3 sizes memory correctly. — `crates/systems/n64/src/rdram.rs`
- [ ] **PI BSD domain timing**: PI DMA/IO busy durations follow ares (RCP clocks); per-domain latency/pulse/page/release timing from BSD registers is stored but not used. — `crates/systems/n64/src/pi.rs`
- [ ] **96 KB banked SRAM** (Dezaemon 3D): only 32 KB SRAM is mapped. — `crates/systems/n64/src/bus.rs`
- [ ] **RDP 1-cycle LOD_FRAC**: in 1-cycle mode the combiner's LOD_FRAC is computed with the 2-cycle LOD path (parallel-rdp leaves it undefined; krom captures show it is computed). Hardware value for non-trivial LODs unverified. — `crates/systems/n64/src/rdp/raster.rs`
- [ ] **RDP unsupported TMEM loads**: LOAD_* with mismatched texture-image/tile sizes, 4bpp images or non-RGBA 32-bit tiles are ignored (hardware produces garbage). — `crates/systems/n64/src/rdp/texture.rs`
- [ ] **RDP chroma key**: SET_KEY_R/GB are stored but the key test is not applied in the blender. — `crates/systems/n64/src/rdp/raster.rs`
- [ ] **VI filters**: VI scanout implements geometry/scaling/interlace but not anti-aliasing, divot, dither filter or gamma. — `crates/systems/n64/src/vi.rs`
- [ ] **Rumble Pak / Transfer Pak**: The accessory slot only has a Controller Pak variant; add `Accessory::RumblePak` (answer 0x80 at 0x8000, motor on writes to 0xC000, host rumble via SDL) and Transfer Pak. — `crates/systems/n64/src/accessory.rs`
- [ ] **Controller Pak on controllers 2-4**: only controller 1 has a pak (one `ControllerPak1` mount point / save file); multi-bank (>32 KB) paks are not supported. — `crates/systems/n64/src/lib.rs`

### Low
- [x] **Memory alignment validation**: Load/store instructions now raise `AddressError` exceptions (AdEL=4 on load, AdES=5 on store) on misaligned access. `CP0_BADVADDR` is set to the faulting address. (LH/SH = 2 B, LW/SW = 4 B, LD/SD = 8 B). — `crates/core/src/cpu_vr4300/`
- [x] **Full cache coherency**: ~~Direct-mapped only.~~ VR4300 16 KB I-cache and 8 KB write-back D-cache with all CACHE ops. — `crates/core/src/cpu_vr4300/cache.rs`
- [ ] **Cache miss penalties / uncached bus latency**: Cache behaviour is modelled but cycle costs for misses, write-backs and uncached accesses are not. — `crates/core/src/cpu_vr4300/mod.rs`
- [x] **RI (RDRAM Interface) registers**: ~~Register reads at 0x0470_0000–0x047F_FFFF return 0.~~ Now return realistic placeholder values (RI_MODE=0x0E, RI_CONFIG=0x40, RI_REFRESH=0x63634). Writes silently accepted. — `crates/systems/n64/src/bus.rs`
- [x] **RDRAM boundary check in word/doubleword access**: ~~`read_word` / `write_word` for RDRAM can panic at end of RDRAM.~~ `read_word` already uses `.get(offset..offset+4)` with fallback; `read_doubleword` now has a RDRAM fast path using safe slice reads. — `crates/systems/n64/src/bus.rs`
- [x] **OpenGL state toggling overhead**: ~~`enable/disable(SCISSOR_TEST)` and `enable/disable(DEPTH_TEST)` are called per-draw-call.~~ Added per-field state cache (`scissor_test_enabled`, `depth_test_enabled`, `blend_enabled`, `current_scissor`) with `set_scissor_test()`, `set_depth_test()`, `set_blend()`, `apply_scissor()` helpers that only emit GL calls on actual state transitions. — `crates/systems/n64/src/rdp_renderer_opengl.rs`
- [x] **Bus read_doubleword decomposed**: ~~`read_doubleword` calls `read_word` twice, each translating the address.~~ Added a RDRAM fast path (phys_addr ≤ 0x3FFFF8) that reads both words directly from the slice. — `crates/systems/n64/src/bus.rs`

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

### Medium
- [ ] **Complete save states**: DMA, timer and APU state are not saved or restored — `crates/systems/gba/src/lib.rs`

## PS1

### Medium
- [ ] **DMA/GPU timing details** — DMA bursts hold the CPU off the bus completely (hardware lets it keep running from the cache and scratchpad); burst costs are fitted averages (Jakub dma/chopping within about 5 %); the GPU render time is per pixel only (no per-line or texture-cache cost; gpu/bandwidth within 5 %). — `crates/systems/ps1/src/bus.rs`, `crates/systems/ps1/src/gpu/mod.rs`
- [ ] **MDEC timing and IDCT rounding** — Decoding is instant with unbounded FIFOs (hardware: 32-word input FIFO, per-block output, decode time); the IDCT's intermediate rounding is unknown, so about one sample in six differs by 1 from hardware (Jakub mdec/8bit). After the last manual 1F801820h read the output-empty flag is set, so Jakub's mdec/frame-15bit (non-DMA read loop) hangs on its last stripe. — `crates/systems/ps1/src/mdec.rs`
- [ ] **XA emphasis and sound map** — XA-ADPCM emphasis (subheader bit 6) and CD-ROM "sound map" playback (ADPCM written by the CPU to 1F801801.1) are not implemented. — `crates/systems/ps1/src/xa.rs`, `crates/systems/ps1/src/cdrom.rs`
- [ ] **Gran Turismo stops after its notice screens** — Gran Turismo (Europe) goes black after the NOTICE screen: the CPU stays in the kernel interrupt handler while the drive reads 2340-byte XA-filtered sectors (Setmode E8h) near LBA 254000 with an INT1 pending. Not yet investigated. — `crates/systems/ps1/src/cdrom.rs`

- [ ] **CPU: remaining timing and user-mode checks** — Memory delays are fixed defaults instead of the MEMCTRL delay registers (the 4-entry write queue is modelled, but I/O store costs are assumed equal to loads); no GTE command latency or load-use interlocks; user-mode access to kernel segments does not raise address errors; COP2 is accessible with SR.CU2 clear. — `crates/core/src/cpu_mips_r3000a.rs`, `crates/systems/ps1/src/bus.rs`

### Low
- [ ] **CD-ROM seek model and sound map** — Seek time is linear in distance (0.1 s + 100 cycles/sector); the drive does not hover around the target while paused (GetlocP differs slightly from hardware); sound-map (ADPCM from RAM) registers are ignored. — `crates/systems/ps1/src/cdrom.rs`
- [ ] **GUI reads whole disc images for hashing** — Opening a .bin loads the full file to compute the save-state hash before the disc is opened lazily. — `crates/frontend/gui/src/main.rs`
- [ ] **SIO0 details** — JOY_STAT baud timer bits, RX/TX interrupt modes and DualShock rumble output to the frontend are not implemented; no multitap, mouse, Guncon or neGcon. — `crates/systems/ps1/src/sio.rs`, `crates/systems/ps1/src/pad.rs`

## NES

Test-ROM status (christopherpow/nes-test-roms, 84/92 text-reporting ROMs pass; harness: `cargo test -p emu_nes --release testrom_harness -- --ignored` with `NES_TESTROMS=<rom>`).

### Medium
- [ ] **OAMDATA ($2004) reads during sprite evaluation**: $FF on dots 1–64 is implemented; dots 65–256 should return the OAM byte being evaluated and dots 257–340 $FF. — `crates/systems/nes/src/ppu.rs`
- [ ] **DMA/DMC bus conflicts**: DMC DMA is clocked after each instruction, so the halted CPU's repeated $2007/$4016 reads (dmc_dma_during_read4) and DMC DMA during OAM DMA (sprdma_and_dmc_dma) are not emulated. Needs DMC clocking in the bus access path. — `crates/systems/nes/src/lib.rs`, `crates/systems/nes/src/bus.rs`
- [ ] **Odd-frame dot skip timing** relative to enabling BG (ppu_vbl_nmi 10-even_odd_timing, test 3: a PPUMASK write a few dots after the skip point should still cause the skip). — `crates/systems/nes/src/ppu.rs`
- [ ] **Scanline rendering granularity**: background/sprite content is rendered per scanline at dot 0 (palette and mask are per dot), so mid-scanline scroll/bank changes take effect on the next line. — `crates/systems/nes/src/ppu.rs`

## SNES

### High
- [ ] **Super FX: verify with commercial games**: GSU core passes all krom GSU tests, but Star Fox, Stunt Race FX, Yoshi's Island and Doom have not been run yet. — `crates/systems/snes/src/coprocessors/superfx/`
- [ ] **Super FX: RON/RAN bus wait**: when the SNES CPU holds the ROM/RAM bus (SCMR.RON/RAN = 0) the GSU should stall on access; it currently proceeds. Needs mid-instruction suspension of the GSU. — `crates/systems/snes/src/coprocessors/superfx/memory.rs`
- [ ] **Forced blank per scanline**: lines rendered while INIDISP bit 7 is set (e.g. via HDMA) are not output black, and VRAM DMA under such an HDMA table loses writes (krom GSU 8bpp demos show a split image although GSU RAM is correct). — `crates/systems/snes/src/ppu.rs`

### Medium
- [ ] **SPC700 per-access timing**: The SPC700 core executes instructions atomically, so all I/O accesses of an instruction are treated as happening on its last cycle. Exact for the usual `MOV dp,A`/`MOV A,dp` patterns, but read-modify-write or multi-access instructions on $F0-$FF can be off by a cycle or two. — `crates/core/src/cpu_spc700.rs`, `crates/core/src/apu/spc700.rs`
- [ ] **Multiply/divide hardware timing**: Math unit computes results immediately. Hardware takes 8 cycles (multiply) / 16 cycles (divide). May affect timing-sensitive code. — `crates/systems/snes/src/bus.rs`

## Atari 2600

### Medium
- [ ] **ARM based cartridges (DPC+, CDF/CDFJ/CDFJ+)**: used by newer homebrew games. Need an ARM7TDMI (`emu_core::cpu_arm7tdmi`) with the Harmony/Melody memory map and driver functions. The images are treated as another type and do not start. — `crates/systems/atari2600/src/cartridge/`
- [ ] **Paddles that the detection misses**: Canyon Bomber and Tacscan look at a paddle once per frame, and some games read them only after a menu, so they must be chosen in the GUI. — `crates/systems/atari2600/src/controller.rs`
- [ ] **More controllers**: light gun, trackball, SaveKey/AtariVox, QuadTari, MindLink, KidVid, CompuMate. — `crates/systems/atari2600/src/controller.rs`

### Low
- [ ] **Rare boards**: 4A50, CTY, TVBoy, ELF, BUS and MovieCart. — `crates/systems/atari2600/src/cartridge/mod.rs`
- [ ] **FA2 flash memory**: the 256 bytes that can be kept in flash are not saved. — `crates/systems/atari2600/src/cartridge/mod.rs`
- [ ] **Supercharger tape as sound**: loads are instant from decoded images; WAV recordings and the original BIOS are not supported. — `crates/systems/atari2600/src/cartridge/supercharger.rs`
- [ ] **Player 2 keypad keys**: a second keypad (Basic Programming, Brain Games) has no default keys. — `crates/frontend/gui/src/input.rs`

## SG-1000 / SC-3000

### Low
- [ ] **Graphic board pen in the GUI**: `Sg1000System::set_pen` takes the pen position, but the frontend does not send the mouse position on the display. — `crates/frontend/gui/src/main.rs`
- [ ] **PAL in the GUI**: `Sg1000System::set_timing` supports PAL machines, but there is no region setting. — `crates/frontend/gui/src/main.rs`
- [ ] **SF-7000 disk station**: 64 KB RAM, a 765 floppy controller, a second 8255 in strobed mode and an 8251 UART. — `crates/systems/sg1000/src/bus.rs`
- [ ] **8255 modes 1 and 2**: only plain input and output (mode 0) is implemented. — `crates/core/src/ppi_8255.rs`
- [ ] **Multi-game cartridges**: cartridges with their own bank registers (such as the Survivors multicart) are not recognized. — `crates/systems/sg1000/src/cartridge.rs`

## Mega Drive / Genesis

### Medium
- [ ] **Commercial games not tested**: Verified with homebrew demos against BlastEm and Genesis Plus GX only. — `crates/systems/megadrive/src`
- [ ] **EEPROM saves**: Cartridges with a serial EEPROM (type `$40` in the header, and those that do not declare it) cannot save. — `crates/systems/megadrive/src/cartridge.rs`
- [ ] **Region and pad in the GUI**: `MegaDriveSystem::set_region` and `set_pad_kind` have no setting. — `crates/frontend/gui/src/main.rs`

### Low
- [ ] **Mode 4**: The picture of the Master System mode is not drawn. — `crates/systems/megadrive/src/vdp/render.rs`
- [ ] **Other controllers**: Multitap (Team Player, 4 Way Play), light guns, mouse. — `crates/systems/megadrive/src/pad.rs`
- [ ] **Other cartridge hardware**: Sonic & Knuckles lock-on, the SVP chip, unlicensed mappers with protection. — `crates/systems/megadrive/src/cartridge.rs`
- [ ] **Late Overdrive 2 scenes**: A few hundred pixels at the left border differ from BlastEm from frame 8250 on; which one is right is not known. — `crates/systems/megadrive/src/vdp`
- [ ] **TMSS**: Consoles from 1990 on lock the VDP until the program writes "SEGA"; this one is the first model. — `crates/systems/megadrive/src/bus.rs`
- [ ] **Mega-CD and 32X**

## Commodore 64

### Medium
- [ ] **Commercial games not tested**: Verified with the VICE project's test programs only. — `crates/systems/c64/src`
- [ ] **Mouse and paddles**: The SID reads its two potentiometers, but nothing sets them. — `crates/systems/c64/src/hardware.rs`
- [ ] **More cartridge types**: Super Snapshot 5, GMOD2, Comal 80, Westermann, Rex, Final Cartridge I, KCS Power, Mach 5, MMC Replay and the clock port are missing. — `crates/systems/c64/src/cartridge/mod.rs`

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
- [ ] **Hard disk parameter table vectors**: INT 41h/46h should point at fixed disk parameter tables as on AT BIOSes. — `crates/systems/pc/src/cpu.rs`
- [x] **PIT counter latch**: ~~A latched count was only released in latch access mode, so later latches/read-backs returned a stale value (hung Windows 95 hardware detection).~~ Replaced by the complete `emu_core::pit_8254`. — `crates/core/src/pit_8254.rs`
- [x] **Paging and 32-bit segments**: ~~CR0.PG/CR3 unused; D/B bit ignored.~~ Two-level paging with TLB, #PF/CR2, accessed/dirty bits, CR0.WP and INVLPG; CS.D and SS.B select 32-bit defaults. Linux 2.0 boots. — `crates/core/src/cpu_8086/paging.rs`
- [x] **Floppy disk controller and DMA**: ~~No FDC or 8237 DMA.~~ `emu_core::fdc_82077` (3F0h-3F7h, IRQ 6) and two `emu_core::dma_8237` controllers with page registers; Linux's floppy driver loads Small Linux's root disk. — `crates/systems/pc/src/bus.rs`
- [ ] **PC speaker accuracy**: `get_audio_samples` plays one square wave per frame at the PIT channel 2 frequency whenever the gate (port 61h bit 0) is on. Bit 1 (speaker data) is ignored and OUT2 is not sampled over time, so digitized speaker sound and tones shorter than a frame are lost. — `crates/systems/pc/src/lib.rs`, `crates/systems/pc/src/bus.rs`
- [ ] **x87 FPU**: There is no coprocessor. ESC instructions raise #NM when CR0.EM/TS are set (OSes then emulate the FPU), otherwise they do nothing. Programs that need a 387/486DX FPU without an emulator fail. — `crates/core/src/cpu_8086.rs`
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
- [x] **Planar VGA**: ~~VRAM is flat; map mask, write modes, latches, bit mask and read modes are not applied to CPU accesses (mode 12h/Windows).~~ `emu_core::vga` models the planes and registers; the PC VGA adapter uses it with BIOS modes 00h-13h. — `crates/core/src/vga.rs`
- [ ] **VGA pel panning / preset row scan / underline**: Attribute register 13h, CRTC 08h and CRTC 14h are stored but not used when rendering (smooth scrolling, monochrome underline). — `crates/core/src/vga.rs`
- [ ] **INT 10h AH=08h in VGA graphics modes**: Returns 0 instead of matching the glyph under the cursor. — `crates/systems/pc/src/vga_int10.rs`
- [ ] **EGA adapter uses flat memory**: Only the VGA adapter type uses the planar chip; EGA still renders from the flat buffer. — `crates/systems/pc/src/bus.rs`
- [x] **Serial ports**: ~~No 8250/16550 UART on COM1/COM2, so no serial mouse.~~ COM1/COM2 are 16550A UARTs (`emu_core::uart_8250`) on IRQ 4/3 with a Microsoft serial mouse (`emu_core::serial_mouse`) on COM1; INT 14h drives the UART. — `crates/systems/pc/src/serial.rs`
- [x] **Host mouse not connected in the GUI**: ~~The GUI did not capture the host mouse.~~ Clicking the PC display captures the mouse (SDL relative mode); Ctrl+F10 or focus loss releases it. — `crates/frontend/gui/src/main.rs`
- [ ] **Mouse capture in `--no-gui` mode**: The plain SDL2 window does not capture the mouse for the PC. — `crates/frontend/gui/src/window_backend/sdl2_backend.rs`
- [ ] **INT 14h without ROM stub cannot wait**: When INT 14h is intercepted inline (no BIOS POST), transmit/receive time out at once instead of polling for the BDA timeout. — `crates/systems/pc/src/cpu.rs`
- [ ] **UART parity/framing errors**: The emulated wire never corrupts data, so LSR parity/framing error bits are never set. — `crates/core/src/uart_8250.rs`
- [ ] **8042 translation off**: Host keys are always delivered as scan code set 1; with translation disabled the CPU should see set 2. — `crates/core/src/kbc_8042.rs`

## Frontend input

### Medium
- [ ] **Manual gamepad-to-player assignment**: Gamepads go to players in connection order; there is no setting to pin a specific controller to a player. — `crates/frontend/gui/src/main.rs` (`apply_controller_input`)
- [ ] **Raw joysticks without a GameController mapping**: Devices SDL does not recognise as gamepads are opened but cannot be bound (only GameController buttons/axes are bindable). — `crates/frontend/gui/src/input_mapper.rs`

### Low
- [ ] **CHIP-8 bindings**: It still reads a fixed keyboard layout instead of the generic bindings. — `crates/frontend/gui/src/main.rs`

## Reusable crates

Goal: publish parts that are useful to other projects. On hold: do not split anything out until the maintainer asks for it. Until then, make the code more generic when working on it anyway (see "Keep crates and chips generic" in `AGENTS.md`). Take one crate at a time and publish it from this workspace.

### Low
- [ ] **1. PC support chips as one crate**: 8259 PIC, 8254 PIT, 8237 DMA, 82077 FDC, 8042 keyboard controller, 8250 UART, MC146818 RTC and 8255 PPI. They do not depend on the rest of `emu_core`. Before publishing: review the public API, put `serde` behind a feature. — `crates/core/src/`
- [ ] **2. x86 CPU**: first fix the failing 80386 SingleStepTests (a sample of every 8th real-mode file on 2026-12-23: 18,736 of 221,800 failed), then remove the dependency on `emu_core::logging`. — `crates/core/src/cpu_8086.rs`, `crates/core/src/cpu_8086/`
- [ ] **3. VR4300 CPU (maybe)**: small audience; keep the Cranelift recompiler optional. — `crates/core/src/cpu_vr4300/`

Not planned for publishing, since crates.io already has several alternatives: Z80, 6502, 65C816, SPC700, SN76489, CD image reading.

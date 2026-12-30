//! What the debug views show, copied out of the machine at one moment.
//!
//! The window never reads the machine to draw these views, so it does not matter to
//! them where the machine runs.

use crate::egui_ui;
use crate::system_adapter::{EnhancedDebugState, SystemDebugInfo};
use emu_core::debug::Debugger;
use emu_core::System;
use emu_frontend::{media, EmulatorSystem, Session};

/// Bytes of memory that are read for the memory view
const MEMORY_SIZE: usize = 512;

pub struct Snapshot {
    pub debug_info: SystemDebugInfo,
    pub debugger: Option<EnhancedDebugState>,
    /// Memory for the memory view, and the address it begins at
    pub memory: Option<(u32, Vec<u8>)>,
    /// Tiles, palettes and registers of the video chip
    pub tiles: Option<egui_ui::SystemTileData>,
    pub cartridge: Option<egui_ui::CartridgeData>,
    pub pc_bda: Option<egui_ui::PcBdaData>,
    pub ps1_gpu: Option<egui_ui::Ps1GpuData>,
    pub n64_vi: Option<egui_ui::N64ViData>,
    pub n64_rdp: Option<egui_ui::N64RdpData>,
    pub mounts: Vec<egui_ui::MountInfo>,
}

impl Snapshot {
    /// `memory_address` is where the memory view is.
    pub fn of(session: &Session, memory_address: u32) -> Self {
        let sys = &session.sys;
        // The debug view has no support for these two yet.
        let debugger = match sys {
            EmulatorSystem::PS1(_) | EmulatorSystem::Saturn(_) => None,
            _ => sys.debugger(),
        };
        let memory = debugger.and_then(|debugger| {
            let start = memory_address / 16 * 16;
            Some((start, debugger.read_memory(start, MEMORY_SIZE)?))
        });
        let mut snapshot = Self {
            debug_info: debug_info(sys),
            debugger: debugger.map(|debugger| debugger_state(sys, debugger)),
            memory,
            tiles: None,
            cartridge: None,
            pc_bda: None,
            ps1_gpu: None,
            n64_vi: None,
            n64_rdp: None,
            mounts: mounts(session),
        };
        snapshot.read_video(sys);
        snapshot
    }

    /// The parts that differ between systems
    fn read_video(&mut self, sys: &EmulatorSystem) {
        match sys {
            EmulatorSystem::NES(s) => {
                let nes_data = s.get_tile_viewer_data();
                let tile_data = egui_ui::SystemTileData::NES(egui_ui::NesTileData {
                    chr_data: nes_data.chr_data,
                    palette: nes_data.palette,
                    master_palette: nes_data.master_palette,
                    oam: nes_data.oam,
                    vram: nes_data.vram,
                    chr_is_ram: nes_data.chr_is_ram,
                    ppuctrl: nes_data.ppuctrl,
                    ppumask: nes_data.ppumask,
                    scroll_x: nes_data.scroll_x,
                    scroll_y: nes_data.scroll_y,
                    mirroring: nes_data.mirroring,
                    sprite0_status: nes_data.sprite0_status,
                    sprite0_config: nes_data.sprite0_config,
                });
                self.tiles = Some(tile_data);

                // Update cartridge info
                if let Some(cart_info) = s.get_cartridge_info() {
                    let cart_data = egui_ui::CartridgeData {
                        system_name: "NES".to_string(),
                        crc32: cart_info.crc32,
                        rom_size: cart_info.prg_size + cart_info.chr_size,
                        nes_mapper: Some(cart_info.mapper),
                        nes_submapper: Some(cart_info.submapper),
                        nes_mapper_name: Some(cart_info.mapper_name),
                        nes_mirroring: Some(cart_info.mirroring),
                        nes_timing: Some(format!("{:?}", cart_info.timing)),
                        nes_prg_size: Some(cart_info.prg_size),
                        nes_chr_size: Some(cart_info.chr_size),
                        nes_header_mapper: Some(cart_info.header_mapper),
                        nes_header_submapper: Some(cart_info.header_submapper),
                        nes_header_mirroring: Some(cart_info.header_mirroring),
                        nes_db_mapper_override: cart_info.db_mapper_override,
                        nes_db_mirroring_override: cart_info.db_mirroring_override,
                        nes_board_name: cart_info.board_name,
                        ..Default::default()
                    };
                    self.cartridge = Some(cart_data);
                }
            }
            EmulatorSystem::GameBoy(s) => {
                let gb_data = s.get_tile_viewer_data();
                let tile_data = egui_ui::SystemTileData::GameBoy(egui_ui::GbTileData {
                    vram_bank0: gb_data.vram_bank0,
                    vram_bank1: gb_data.vram_bank1,
                    oam: gb_data.oam,
                    bg_palettes: gb_data.bg_palettes,
                    obj_palettes: gb_data.obj_palettes,
                    lcdc: gb_data.lcdc,
                    scx: gb_data.scx,
                    scy: gb_data.scy,
                    wx: gb_data.wx,
                    wy: gb_data.wy,
                    is_cgb_mode: gb_data.is_cgb_mode,
                });
                self.tiles = Some(tile_data);
            }
            EmulatorSystem::GBA(s) => {
                let gba_data = s.get_tile_viewer_data();
                let tile_data = egui_ui::SystemTileData::GBA(egui_ui::GbaTileData {
                    vram: gba_data.vram,
                    palette_ram: gba_data.palette_ram,
                    oam: gba_data.oam,
                    master_palette: gba_data.master_palette,
                    dispcnt: gba_data.dispcnt,
                    bg0cnt: gba_data.bg0cnt,
                    bg1cnt: gba_data.bg1cnt,
                    bg2cnt: gba_data.bg2cnt,
                    bg3cnt: gba_data.bg3cnt,
                    bg_scroll: gba_data.bg_scroll,
                    bldcnt: gba_data.bldcnt,
                    bldalpha: gba_data.bldalpha,
                });
                self.tiles = Some(tile_data);

                // Update cartridge info if available
                if let Some(header) = s.cartridge_header() {
                    let cart_data = egui_ui::CartridgeData {
                        system_name: "GBA".to_string(),
                        crc32: 0, // TODO: Calculate CRC32 if needed
                        rom_size: s.rom_size(),
                        nes_board_name: Some(format!("{} - {}", header.title, header.game_code)),
                        ..Default::default()
                    };
                    self.cartridge = Some(cart_data);
                }
            }
            EmulatorSystem::SMS(s) => {
                let sms_data = s.get_tile_viewer_data();
                let tile_data = egui_ui::SystemTileData::SMS(egui_ui::SmsTileData {
                    vram: sms_data.vram,
                    cram: sms_data.cram,
                    palette: sms_data.palette,
                    registers: sms_data.registers,
                });
                self.tiles = Some(tile_data);
            }
            EmulatorSystem::ColecoVision(s) => {
                let coleco_data = s.get_tile_viewer_data();
                let tile_data =
                    egui_ui::SystemTileData::ColecoVision(egui_ui::ColecoVisionTileData {
                        vram: coleco_data.vram,
                        palette: coleco_data.palette,
                        registers: coleco_data.registers,
                    });
                self.tiles = Some(tile_data);
            }
            EmulatorSystem::SNES(s) => {
                let snes_data = s.get_tile_viewer_data();
                let tile_data = egui_ui::SystemTileData::SNES(egui_ui::SnesTileData {
                    vram: snes_data.vram,
                    cgram: snes_data.cgram,
                    oam: snes_data.oam,
                    palette: snes_data.palette,
                    bg_mode: snes_data.bg_mode,
                    screen_enabled: snes_data.screen_enabled,
                    bg1sc: snes_data.bg1sc,
                    bg2sc: snes_data.bg2sc,
                    bg3sc: snes_data.bg3sc,
                    bg4sc: snes_data.bg4sc,
                    bg12nba: snes_data.bg12nba,
                    bg34nba: snes_data.bg34nba,
                    bg1_hofs: snes_data.bg1_hofs,
                    bg1_vofs: snes_data.bg1_vofs,
                    bg2_hofs: snes_data.bg2_hofs,
                    bg2_vofs: snes_data.bg2_vofs,
                    bg3_hofs: snes_data.bg3_hofs,
                    bg3_vofs: snes_data.bg3_vofs,
                    bg4_hofs: snes_data.bg4_hofs,
                    bg4_vofs: snes_data.bg4_vofs,
                    tm: snes_data.tm,
                });
                self.tiles = Some(tile_data);

                // Update cartridge info
                if let Some(cart_info) = s.get_cartridge_info() {
                    let cart_data = egui_ui::CartridgeData {
                        system_name: "SNES".to_string(),
                        crc32: cart_info.crc32,
                        rom_size: cart_info.rom_size,
                        snes_has_smc_header: Some(cart_info.has_smc_header),
                        snes_mapping_mode: Some(cart_info.mapping_mode),
                        snes_chip_type: Some(cart_info.chip_type),
                        ..Default::default()
                    };
                    self.cartridge = Some(cart_data);
                }
            }
            EmulatorSystem::Atari2600(s) => {
                let inspector_data = s.get_inspector_data();
                let tile_data = egui_ui::SystemTileData::Atari2600(egui_ui::Atari2600TileData {
                    pf0: inspector_data.pf0,
                    pf1: inspector_data.pf1,
                    pf2: inspector_data.pf2,
                    playfield_reflect: inspector_data.playfield_reflect,
                    playfield_score_mode: inspector_data.playfield_score_mode,
                    playfield_priority: inspector_data.playfield_priority,
                    grp0: inspector_data.grp0,
                    grp1: inspector_data.grp1,
                    player0_x: inspector_data.player0_x,
                    player1_x: inspector_data.player1_x,
                    player0_reflect: inspector_data.player0_reflect,
                    player1_reflect: inspector_data.player1_reflect,
                    nusiz0: inspector_data.nusiz0,
                    nusiz1: inspector_data.nusiz1,
                    enam0: inspector_data.enam0,
                    enam1: inspector_data.enam1,
                    missile0_x: inspector_data.missile0_x,
                    missile1_x: inspector_data.missile1_x,
                    enabl: inspector_data.enabl,
                    ball_x: inspector_data.ball_x,
                    ball_size: inspector_data.ball_size,
                    colubk: inspector_data.colubk,
                    colupf: inspector_data.colupf,
                    colup0: inspector_data.colup0,
                    colup1: inspector_data.colup1,
                    master_palette: inspector_data.palette,
                    cxm0p: inspector_data.cxm0p,
                    cxm1p: inspector_data.cxm1p,
                    cxp0fb: inspector_data.cxp0fb,
                    cxp1fb: inspector_data.cxp1fb,
                    cxm0fb: inspector_data.cxm0fb,
                    cxm1fb: inspector_data.cxm1fb,
                    cxblpf: inspector_data.cxblpf,
                    cxppmm: inspector_data.cxppmm,
                    vblank: inspector_data.vblank,
                    vsync: inspector_data.vsync,
                });
                self.tiles = Some(tile_data);
            }
            EmulatorSystem::PC(s) => {
                // Update PC BDA data for inspector
                let bda_data = s.read_bda_inspector_data();
                let pc_bda = egui_ui::PcBdaData {
                    equipment_word: bda_data.equipment_word,
                    memory_size_kb: bda_data.memory_size_kb,
                    video_mode: bda_data.video_mode,
                    video_columns: bda_data.video_columns,
                    num_serial_ports: bda_data.num_serial_ports,
                    num_parallel_ports: bda_data.num_parallel_ports,
                    num_hard_drives: bda_data.num_hard_drives,
                    bda_raw: bda_data.bda_raw,
                    ebda_raw: bda_data.ebda_raw,
                    ebda_segment: bda_data.ebda_segment,
                };
                self.pc_bda = Some(pc_bda);
            }
            EmulatorSystem::Chip8(s) => {
                let inspector_data = s.get_inspector_data();
                let tile_data = egui_ui::SystemTileData::Chip8(egui_ui::Chip8TileData {
                    v_registers: inspector_data.v_registers,
                    i: inspector_data.i,
                    pc: inspector_data.pc,
                    sp: inspector_data.sp,
                    stack: inspector_data.stack,
                    delay_timer: inspector_data.delay_timer,
                    sound_timer: inspector_data.sound_timer,
                    display_plane0: inspector_data.display_plane0,
                    display_plane1: inspector_data.display_plane1,
                    display_width: inspector_data.display_width,
                    display_height: inspector_data.display_height,
                    mode: inspector_data.mode,
                    selected_plane: inspector_data.selected_plane,
                    high_res: inspector_data.high_res,
                    waiting_for_key: inspector_data.waiting_for_key,
                    keys: inspector_data.keys,
                });
                self.tiles = Some(tile_data);
            }
            EmulatorSystem::PS1(s) => {
                let gpu_data = s.get_gpu_inspector_data();
                let ps1_gpu = egui_ui::Ps1GpuData {
                    gpustat: gpu_data.gpustat,
                    display_vram_x: gpu_data.display_vram_x,
                    display_vram_y: gpu_data.display_vram_y,
                    display_horiz_start: gpu_data.display_horiz_start,
                    display_horiz_end: gpu_data.display_horiz_end,
                    display_vert_start: gpu_data.display_vert_start,
                    display_vert_end: gpu_data.display_vert_end,
                    hres: gpu_data.hres_str,
                    vres: gpu_data.vres_str,
                    is_pal: gpu_data.is_pal,
                    display_24bit: gpu_data.display_24bit,
                    interlace: gpu_data.interlace,
                    display_disabled: gpu_data.display_disabled,
                    draw_area_left: gpu_data.draw_area_left,
                    draw_area_top: gpu_data.draw_area_top,
                    draw_area_right: gpu_data.draw_area_right,
                    draw_area_bottom: gpu_data.draw_area_bottom,
                    draw_offset_x: gpu_data.draw_offset_x,
                    draw_offset_y: gpu_data.draw_offset_y,
                    texpage_x: gpu_data.texpage_x,
                    texpage_y: gpu_data.texpage_y,
                    tex_depth: gpu_data.tex_depth_str,
                    semi_transparency: gpu_data.semi_transparency_str,
                    dithering: gpu_data.dithering,
                    set_mask_bit: gpu_data.set_mask_bit,
                    check_mask_bit: gpu_data.check_mask_bit,
                    tex_window_mask_x: gpu_data.tex_window_mask_x,
                    tex_window_mask_y: gpu_data.tex_window_mask_y,
                    tex_window_offset_x: gpu_data.tex_window_offset_x,
                    tex_window_offset_y: gpu_data.tex_window_offset_y,
                    scanline: gpu_data.scanline,
                    in_vblank: gpu_data.in_vblank,
                    irq: gpu_data.irq,
                };
                self.ps1_gpu = Some(ps1_gpu);
            }
            EmulatorSystem::SG1000(s) => {
                let sg_data = s.get_tile_viewer_data();
                let tile_data = egui_ui::SystemTileData::Vdp(egui_ui::VdpTileData {
                    system: sys.display_name(),
                    vram: sg_data.vram,
                    palette: sg_data.palette,
                    registers: sg_data.registers,
                });
                self.tiles = Some(tile_data);
            }
            EmulatorSystem::MSX(s) => {
                let (vram, palette, registers) = s.video_memory();
                let tile_data = egui_ui::SystemTileData::Vdp(egui_ui::VdpTileData {
                    system: sys.display_name(),
                    vram: vram.to_vec(),
                    palette,
                    registers: registers.to_vec(),
                });
                self.tiles = Some(tile_data);
            }
            EmulatorSystem::MegaDrive(s) => {
                let md_data = s.get_tile_viewer_data();
                let tile_data = egui_ui::SystemTileData::MegaDrive(egui_ui::MegaDriveTileData {
                    vram: md_data.vram,
                    cram: md_data.cram,
                    palette: md_data.palette,
                    registers: md_data.registers,
                });
                self.tiles = Some(tile_data);
            }
            EmulatorSystem::PcEngine(s) => {
                let chips = (0..).map_while(|n| s.video_memory(n));
                let chips = chips.map(|(vram, sprites)| (vram.to_vec(), sprites.to_vec()));
                let tile_data = egui_ui::SystemTileData::PcEngine(egui_ui::PcEngineTileData {
                    chips: chips.collect(),
                    colors: s.colors(),
                });
                self.tiles = Some(tile_data);
            }
            EmulatorSystem::C64(s) => {
                let info = s.debug_info();
                let tile_data = egui_ui::SystemTileData::C64(egui_ui::C64InspectorData {
                    vic_regs: info.vic,
                    sid_regs: info.sid,
                    raster_line: info.raster as u32,
                    total_cycles: s.get_total_cycles(),
                });
                self.tiles = Some(tile_data);
            }
            EmulatorSystem::N64(n64) => {
                let vi_data = n64.get_vi_inspector_data();
                let rdp_data = n64.get_rdp_inspector_data();

                self.n64_vi = Some(egui_ui::N64ViData {
                    status: vi_data.status,
                    origin: vi_data.origin,
                    width: vi_data.width,
                    intr: vi_data.intr,
                    current: vi_data.current,
                    v_sync: vi_data.v_sync,
                    h_sync: vi_data.h_sync,
                    h_start: vi_data.h_start,
                    v_start: vi_data.v_start,
                    x_scale: vi_data.x_scale,
                    y_scale: vi_data.y_scale,
                    display_width: vi_data.display_width,
                    display_height: vi_data.display_height,
                    color_depth: vi_data.color_depth,
                    display_enabled: vi_data.display_enabled,
                    video_standard: vi_data.video_standard,
                });

                self.n64_rdp = Some(egui_ui::N64RdpData {
                    status: rdp_data.status,
                    color_image_addr: rdp_data.color_image_addr,
                    color_image_width: rdp_data.color_image_width,
                    color_image_size: rdp_data.color_image_size,
                    zbuffer_enabled: rdp_data.zbuffer_enabled,
                    renderer_name: rdp_data.renderer_name,
                    rsp_halted: rdp_data.rsp_halted,
                    rsp_pc: rdp_data.rsp_pc,
                    dpc_start: rdp_data.dpc_start,
                    dpc_end: rdp_data.dpc_end,
                });

                // Update cartridge data
                let debug = n64.get_debug_info();
                let cart_data = egui_ui::CartridgeData {
                    system_name: "N64".to_string(),
                    crc32: 0, // N64 ROM CRC requires specific algorithm; not computed yet
                    rom_size: (debug.rom_size_mb * 1024.0 * 1024.0) as usize,
                    ..Default::default()
                };
                self.cartridge = Some(cart_data);
            }
            _ => {} // Without a viewer for it
        }
    }
}

fn debug_info(sys: &EmulatorSystem) -> SystemDebugInfo {
    let name = match sys {
        EmulatorSystem::NES(s) => return SystemDebugInfo::from_nes(&s.get_debug_info()),
        EmulatorSystem::GameBoy(s) => return SystemDebugInfo::from_gb(&s.debug_info()),
        EmulatorSystem::Atari2600(s) => return SystemDebugInfo::from_atari2600(&s.debug_info()),
        EmulatorSystem::PC(s) => return SystemDebugInfo::from_pc(&s.debug_info()),
        EmulatorSystem::SNES(s) => return SystemDebugInfo::from_snes(&s.get_debug_info()),
        EmulatorSystem::N64(s) => return SystemDebugInfo::from_n64(&s.get_debug_info()),
        EmulatorSystem::Chip8(s) => return SystemDebugInfo::from_chip8(&s.debug_info()),
        EmulatorSystem::Atari5200(s) => return SystemDebugInfo::from_atari5200(&s.debug_info()),
        EmulatorSystem::Atari7800(s) => return SystemDebugInfo::from_atari7800(&s.debug_info()),
        EmulatorSystem::PcEngine(s) => return SystemDebugInfo::from_pcengine(&s.debug_info()),
        EmulatorSystem::SMS(_) => "Sega Master System",
        _ => short_name(sys),
    };
    match sys.debugger() {
        Some(debugger) => SystemDebugInfo::from_debugger(name, debugger),
        None => SystemDebugInfo::new(name.to_string()),
    }
}

/// Name of the system in the debug view
fn short_name(sys: &EmulatorSystem) -> &'static str {
    match sys {
        EmulatorSystem::NES(_) => "NES",
        EmulatorSystem::SMS(_) => "SMS",
        EmulatorSystem::SNES(_) => "SNES",
        EmulatorSystem::GameBoy(_) => "Game Boy",
        EmulatorSystem::GBA(_) => "GBA",
        EmulatorSystem::PC(_) => "PC",
        EmulatorSystem::N64(_) => "N64",
        EmulatorSystem::PS1(_) => "PS1",
        EmulatorSystem::Chip8(_) => "CHIP-8",
        _ => sys.display_name(),
    }
}

fn debugger_state(sys: &EmulatorSystem, debugger: &dyn Debugger) -> EnhancedDebugState {
    let cpu_state = debugger.get_cpu_state();
    let pc = cpu_state.pc;
    EnhancedDebugState {
        system_type: short_name(sys).to_string(),
        cpu_state: Some(cpu_state),
        memory_regions: debugger.get_memory_regions(),
        // It begins 32 bytes before the PC, so with instructions of different lengths
        // the PC is only roughly in the middle.
        disassembly: debugger.disassemble_range(pc.saturating_sub(32), 20),
        current_pc: pc,
        breakpoints: sys.get_breakpoints(),
        processors: debugger.processors(),
        processor: debugger.processor(),
    }
}

/// The mount points and their files
pub fn mounts(session: &Session) -> Vec<egui_ui::MountInfo> {
    let mounts = session.sys.mount_points().into_iter();
    mounts
        .map(|mount| egui_ui::MountInfo {
            mounted_file: session.runtime.get_mount(&mount.id).cloned().or_else(|| {
                // A disc of loose files has no file of its own.
                let has_files = mount.id == media::FILES_MOUNT && session.sys.is_mounted(&mount.id);
                has_files.then(|| "Your files".to_string())
            }),
            id: mount.id,
            name: mount.name,
            extensions: mount.extensions,
            required: mount.required,
        })
        .collect()
}

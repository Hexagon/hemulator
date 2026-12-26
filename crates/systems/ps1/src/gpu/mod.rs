//! PlayStation 1 GPU — Graphics Processing Unit
//!
//! The PS1 GPU handles 2D/3D rendering with:
//! - 1MB VRAM (1024×512 pixels, 16-bit)
//! - Flat-shaded and Gouraud-shaded polygons
//! - Textured and untextured primitives
//! - 4-bit, 8-bit, and 15-bit texture modes
//! - Semi-transparency blending (4 modes)
//! - Sprite rendering
//! - Dithering (4×4 Bayer matrix)
//! - Display resolution up to 640×480
//!
//! Communication via two 32-bit ports:
//! - GP0 (0x1F801810): Rendering commands and VRAM access
//! - GP1 (0x1F801814): Display control commands
//!
//! ## References
//! - <https://psx-spx.consoledev.net/graphicsprocessingunitgpu/> (nocash PSX-SPX)
//! - Martin Korth's PSX GPU timing info

use emu_core::renderer::Renderer;
use emu_core::types::Frame;
use std::cell::Cell;
use std::collections::VecDeque;

mod display;
mod raster;
mod texture;

/// VRAM dimensions
/// GP0 command FIFO depth in words.
const GP0_FIFO_DEPTH: usize = 16;
const VRAM_WIDTH: usize = 1024;
const VRAM_HEIGHT: usize = 512;

/// GPU state machine for GP0 command processing
#[derive(Debug, Clone, Copy, PartialEq, serde::Serialize, serde::Deserialize)]
enum Gp0Mode {
    /// Waiting for a new command
    Command,
    /// Receiving parameters for a command
    Params,
    /// Receiving pixel data for VRAM write (CPU→VRAM)
    VramWrite,
    /// Receiving variable-length vertex list for a polyline command
    Polyline,
}

/// Video clocks in a short scanline (NTSC). A line lasts 227.5 periods of
/// the colour carrier, which is 3412.5 video clocks: every other line is one
/// clock longer.
pub const VIDEO_CLOCKS_PER_LINE_NTSC: u32 = 3412;
/// Video clocks per scanline (PAL): 283.75 periods of the colour carrier.
pub const VIDEO_CLOCKS_PER_LINE_PAL: u32 = 3405;
/// Scanlines per frame (NTSC).
pub const SCANLINES_NTSC: u32 = 263;
/// Scanlines per frame (PAL).
pub const SCANLINES_PAL: u32 = 314;

/// The crystal behind the video clock. It follows the region the console was
/// built for, not the video mode: a PAL game on an NTSC console draws PAL
/// lines at the NTSC clock.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum VideoClock {
    /// 53.693175 MHz (15 times the NTSC colour carrier).
    #[default]
    Ntsc,
    /// 53.203425 MHz (12 times the PAL colour carrier).
    Pal,
}

impl VideoClock {
    /// Video clocks per CPU clock (33.8688 MHz), as a fraction.
    const fn ratio(self) -> (u64, u64) {
        match self {
            Self::Ntsc => (715_909, 451_584),
            Self::Pal => (709_379, 451_584),
        }
    }
}

/// Video timing events produced by [`Gpu::advance`].
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub struct VideoEvents {
    /// Dot clocks elapsed (timer 0 clock source).
    pub dots: u32,
    /// HBlank periods started (timer 1 clock source).
    pub hblanks: u32,
    pub hblank_started: bool,
    pub hblank_ended: bool,
    pub vblank_started: bool,
    pub vblank_ended: bool,
}

/// Display area horizontal resolution
#[derive(Debug, Clone, Copy, serde::Serialize, serde::Deserialize)]
#[allow(dead_code)]
enum HRes {
    H256,
    H320,
    H368,
    H512,
    H640,
}

/// Display area vertical resolution
#[derive(Debug, Clone, Copy, serde::Serialize, serde::Deserialize)]
enum VRes {
    V240,
    V480,
}

/// Semi-transparency mode
#[derive(Debug, Clone, Copy, serde::Serialize, serde::Deserialize)]
#[allow(dead_code)]
enum SemiTransparency {
    /// B/2 + F/2
    Average,
    /// B + F
    Add,
    /// B - F
    Sub,
    /// B + F/4
    AddQuarter,
}

/// Texture depth
#[derive(Debug, Clone, Copy, serde::Serialize, serde::Deserialize)]
#[allow(dead_code, clippy::enum_variant_names)]
enum TextureDepth {
    T4Bit,
    T8Bit,
    T15Bit,
}

/// DMA direction
#[derive(Debug, Clone, Copy, PartialEq, serde::Serialize, serde::Deserialize)]
#[allow(dead_code)]
enum DmaDirection {
    Off,
    Fifo,
    CpuToGp0,
    GpuReadToCpu,
}

/// PS1 GPU
#[derive(serde::Serialize, serde::Deserialize)]
pub struct Gpu {
    /// Video RAM (1024×512 × 16-bit pixels)
    #[serde(with = "emu_core::serde_state::blob")]
    vram: Vec<u16>,

    /// Current output frame buffer (RGB8)
    /// Rebuilt from VRAM every frame, so not part of save states.
    #[serde(skip, default = "empty_frame")]
    frame: Frame,
    #[serde(default)]
    window: display::Window,

    // ========================================================================
    // GP1 display control state
    // ========================================================================
    /// Display area start X in VRAM
    display_vram_x: u32,
    /// Display area start Y in VRAM
    display_vram_y: u32,
    /// Horizontal display range (start, end)
    display_horiz_start: u32,
    display_horiz_end: u32,
    /// Vertical display range (start, end)
    display_vert_start: u32,
    display_vert_end: u32,
    /// Horizontal resolution
    hres: HRes,
    /// Vertical resolution
    vres: VRes,
    /// Video mode (false=NTSC, true=PAL)
    is_pal: bool,
    /// Color depth (false=15bit, true=24bit)
    display_24bit: bool,
    /// Interlace enable
    interlace: bool,
    /// Display enable (false=display on, true=display off / blanked)
    display_disabled: bool,
    /// DMA direction setting
    dma_direction: DmaDirection,

    // ========================================================================
    // GP0 rendering state
    // ========================================================================
    /// Drawing area top-left X
    draw_area_left: u32,
    /// Drawing area top-left Y
    draw_area_top: u32,
    /// Drawing area bottom-right X
    draw_area_right: u32,
    /// Drawing area bottom-right Y
    draw_area_bottom: u32,
    /// Drawing offset X
    draw_offset_x: i32,
    /// Drawing offset Y
    draw_offset_y: i32,
    /// Texture window mask X
    tex_window_mask_x: u8,
    /// Texture window mask Y
    tex_window_mask_y: u8,
    /// Texture window offset X
    tex_window_offset_x: u8,
    /// Texture window offset Y
    tex_window_offset_y: u8,
    /// Set mask bit when drawing
    set_mask_bit: bool,
    /// Check mask bit (don't draw to masked pixels)
    check_mask_bit: bool,
    /// Texture page X base (in 64-halfword steps, 0-15)
    texpage_x: u32,
    /// Texture page Y base (0 or 256)
    texpage_y: u32,
    /// Semi-transparency mode
    semi_transparency: SemiTransparency,
    /// Texture depth
    /// Raw texpage depth bits (3 is reserved and reads back as 3)
    tex_depth_bits: u8,
    /// Dithering enable
    dithering: bool,
    /// Draw to display area
    draw_to_display: bool,
    /// Texture disable
    texture_disable: bool,
    /// CLUT cache: palette entries loaded for 4/8-bit textures. It is kept
    /// between primitives and reloaded only when a primitive uses another
    /// CLUT position or needs more entries than were loaded (Jakub
    /// gpu/clut-cache); empty = invalid.
    #[serde(default)]
    clut_cache: Vec<u16>,
    /// CLUT attribute (bits 0-14 of the texcoord word) of the cached entries.
    #[serde(default)]
    clut_cache_tag: u32,
    texture_cache: texture::TextureCache,
    /// GP1(09h): texture disable bit in GP0(E1h) is honoured.
    texture_disable_allowed: bool,
    /// GP0(E1h) bits 12-13: textured rectangle X/Y flip.
    rect_flip_x: bool,
    rect_flip_y: bool,

    // ========================================================================
    // Command FIFO / state machine
    // ========================================================================
    /// GP0 processing mode
    gp0_mode: Gp0Mode,
    /// GP0 command buffer
    gp0_buffer: Vec<u32>,
    /// Number of words remaining for current command
    gp0_words_remaining: u32,
    /// Current GP0 command byte (for parameter phase)
    gp0_command: u8,
    /// True when current polyline is Gouraud-shaded (alternating color/vertex words)
    polyline_shaded: bool,
    /// Pending color word for shaded polyline (waiting for the matching vertex)
    polyline_pending_color: Option<u32>,
    /// Last polyline vertex (with draw offset) and its colour
    polyline_last: ((i32, i32), [i32; 3]),
    /// Pixels touched by the current drawing command (render time).
    #[serde(default)]
    draw_px: u32,
    /// Remaining render time of the last command, in 1/256 CPU cycles.
    #[serde(default)]
    busy: u64,
    /// GP0 words received while the GPU is drawing (command FIFO).
    #[serde(default)]
    fifo: VecDeque<u32>,
    /// Current line is semi-transparent
    line_semi: bool,
    /// Semi-transparency flag for the current primitive (bit 25 of command word)
    prim_semi_transparent: bool,

    // VRAM write transfer state (CPU → VRAM)
    vram_transfer_x: u32,
    vram_transfer_y: u32,
    vram_transfer_w: u32,
    vram_transfer_h: u32,
    vram_transfer_cx: u32,
    vram_transfer_cy: u32,

    // VRAM read transfer state (VRAM → CPU)
    vram_read_x: u32,
    vram_read_y: u32,
    vram_read_w: u32,
    vram_read_h: u32,
    vram_read_cx: Cell<u32>,
    vram_read_cy: Cell<u32>,
    /// True when a VRAM→CPU read transfer is in progress
    vram_read_active: Cell<bool>,
    /// A GP0(C0h) word is still waiting in GPUREAD (GPUSTAT bit 27)
    vram_read_pending: Cell<bool>,

    /// GPUREAD latch (Cell for interior mutability during DMA/CPU reads)
    gpu_read_latch: Cell<u32>,

    /// Interrupt request flag, set by GP0(1Fh) and cleared by GP1(02h)
    pub irq: bool,
    /// The flag was set since the last `take_irq`.
    is_irq_raised: bool,

    /// Current scanline
    scanline: u32,
    /// Position within the scanline in video clocks
    line_pos: u32,
    /// Crystal of the video clock
    #[serde(default)]
    video_clock: VideoClock,
    /// This NTSC line is one video clock longer than the one before
    #[serde(default)]
    is_long_line: bool,
    /// Fraction of a video clock left over, see [`VideoClock::ratio`]
    video_frac: u32,
    /// Fractional dot clocks
    dot_frac: u32,
    /// In horizontal blanking
    pub in_hblank: bool,
    /// In VBlank region
    pub in_vblank: bool,
    /// Current interlace field (0 = even, 1 = odd)
    odd_field: bool,
}

impl Default for Gpu {
    fn default() -> Self {
        Self::new()
    }
}

impl Gpu {
    pub fn new() -> Self {
        Self {
            vram: vec![0; VRAM_WIDTH * VRAM_HEIGHT],
            frame: Frame::new(320, 240),
            window: display::Window::default(),
            display_vram_x: 0,
            display_vram_y: 0,
            display_horiz_start: 0x200,
            display_horiz_end: 0xC00,
            display_vert_start: 0x10,
            display_vert_end: 0x100,
            hres: HRes::H320,
            vres: VRes::V240,
            is_pal: false,
            display_24bit: false,
            interlace: false,
            display_disabled: true,
            dma_direction: DmaDirection::Off,
            draw_area_left: 0,
            draw_area_top: 0,
            draw_area_right: 0,
            draw_area_bottom: 0,
            draw_offset_x: 0,
            draw_offset_y: 0,
            tex_window_mask_x: 0,
            tex_window_mask_y: 0,
            tex_window_offset_x: 0,
            tex_window_offset_y: 0,
            set_mask_bit: false,
            check_mask_bit: false,
            texpage_x: 0,
            texpage_y: 0,
            semi_transparency: SemiTransparency::Average,
            tex_depth_bits: 0,
            dithering: false,
            draw_to_display: false,
            texture_disable: false,
            clut_cache: Vec::new(),
            clut_cache_tag: 0,
            texture_cache: Default::default(),
            texture_disable_allowed: false,
            rect_flip_x: false,
            rect_flip_y: false,
            gp0_mode: Gp0Mode::Command,
            gp0_buffer: Vec::with_capacity(16),
            gp0_words_remaining: 0,
            gp0_command: 0,
            polyline_shaded: false,
            polyline_pending_color: None,
            polyline_last: ((0, 0), [0; 3]),
            draw_px: 0,
            busy: 0,
            fifo: VecDeque::new(),
            line_semi: false,
            prim_semi_transparent: false,
            vram_transfer_x: 0,
            vram_transfer_y: 0,
            vram_transfer_w: 0,
            vram_transfer_h: 0,
            vram_transfer_cx: 0,
            vram_transfer_cy: 0,
            vram_read_x: 0,
            vram_read_y: 0,
            vram_read_w: 0,
            vram_read_h: 0,
            vram_read_cx: Cell::new(0),
            vram_read_cy: Cell::new(0),
            vram_read_active: Cell::new(false),
            vram_read_pending: Cell::new(false),
            gpu_read_latch: Cell::new(0),
            irq: false,
            is_irq_raised: false,
            scanline: 0,
            line_pos: 0,
            video_clock: VideoClock::default(),
            is_long_line: false,
            video_frac: 0,
            dot_frac: 0,
            in_hblank: false,
            in_vblank: false,
            odd_field: false,
        }
    }

    pub fn reset(&mut self) {
        *self = Self {
            video_clock: self.video_clock,
            ..Self::new()
        };
    }

    /// Choose the crystal of the video clock.
    pub fn set_video_clock(&mut self, clock: VideoClock) {
        self.video_clock = clock;
        self.video_frac = 0;
    }

    /// Whether the display mode is PAL (GP1(08h) bit 3).
    pub fn is_pal(&self) -> bool {
        self.is_pal
    }

    // ========================================================================
    // GPUSTAT (read at 0x1F801814)
    // ========================================================================

    /// Build the GPUSTAT register value.
    /// The 1024x512 VRAM, 15-bit pixels with the mask bit.
    pub fn vram(&self) -> &[u16] {
        &self.vram
    }

    pub fn gpustat(&self) -> u32 {
        let mut stat = 0u32;

        // Bits 0-3: Texture page X base
        stat |= self.texpage_x & 0xF;
        // Bit 4: Texture page Y base (0 or 1)
        stat |= (self.texpage_y >> 8) << 4;
        // Bits 5-6: Semi-transparency mode
        stat |= match self.semi_transparency {
            SemiTransparency::Average => 0,
            SemiTransparency::Add => 1,
            SemiTransparency::Sub => 2,
            SemiTransparency::AddQuarter => 3,
        } << 5;
        // Bits 7-8: Texture depth
        stat |= (self.tex_depth_bits as u32) << 7;
        // Bit 9: Dithering
        if self.dithering {
            stat |= 1 << 9;
        }
        // Bit 10: Draw to display area
        if self.draw_to_display {
            stat |= 1 << 10;
        }
        // Bit 11: Set mask bit
        if self.set_mask_bit {
            stat |= 1 << 11;
        }
        // Bit 12: Check mask bit
        if self.check_mask_bit {
            stat |= 1 << 12;
        }
        // Bit 13: Interlace field (always 1 when vertical interlace is off)
        if self.odd_field || !self.interlace {
            stat |= 1 << 13;
        }
        // Bit 14: Reverse flag (not standard, always 0)
        // Bit 15: Texture disable
        if self.texture_disable {
            stat |= 1 << 15;
        }
        // Bit 16: Horizontal resolution 2 (368 mode)
        if matches!(self.hres, HRes::H368) {
            stat |= 1 << 16;
        }
        // Bits 17-18: Horizontal resolution 1
        stat |= match self.hres {
            HRes::H256 => 0,
            HRes::H320 | HRes::H368 => 1,
            HRes::H512 => 2,
            HRes::H640 => 3,
        } << 17;
        // Bit 19: Vertical resolution
        if matches!(self.vres, VRes::V480) {
            stat |= 1 << 19;
        }
        // Bit 20: Video mode (0=NTSC, 1=PAL)
        if self.is_pal {
            stat |= 1 << 20;
        }
        // Bit 21: Display area color depth (0=15bit, 1=24bit)
        if self.display_24bit {
            stat |= 1 << 21;
        }
        // Bit 22: Vertical interlace
        if self.interlace {
            stat |= 1 << 22;
        }
        // Bit 23: Display enable (0=on, 1=off)
        if self.display_disabled {
            stat |= 1 << 23;
        }
        // Bit 24: IRQ1 flag
        if self.irq {
            stat |= 1 << 24;
        }
        // Bit 26: Ready to receive a command word
        let idle = self.busy == 0 && self.fifo.is_empty();
        let ready_cmd = idle && self.gp0_mode == Gp0Mode::Command;
        // Bit 27: Ready to send VRAM to CPU (a GP0(C0h) transfer is pending)
        let ready_vram = self.vram_read_pending.get();
        // Bit 28: GP0 write FIFO empty.
        let ready_dma = self.fifo.is_empty();
        // Bit 25: DMA request, selected by the DMA direction (psx-spx)
        let dreq = match self.dma_direction {
            DmaDirection::Off => false,
            DmaDirection::Fifo => self.fifo.len() < GP0_FIFO_DEPTH,
            DmaDirection::CpuToGp0 => ready_dma,
            DmaDirection::GpuReadToCpu => ready_vram,
        };
        stat |= (dreq as u32) << 25
            | (ready_cmd as u32) << 26
            | (ready_vram as u32) << 27
            | (ready_dma as u32) << 28;

        // Bits 29-30: DMA direction
        stat |= match self.dma_direction {
            DmaDirection::Off => 0,
            DmaDirection::Fifo => 1,
            DmaDirection::CpuToGp0 => 2,
            DmaDirection::GpuReadToCpu => 3,
        } << 29;

        // Bit 31: even/odd line. In 480-line interlaced mode this is the
        // field being displayed; otherwise it toggles every scanline. It
        // reads 0 during VBlank.
        let odd = if self.interlace && matches!(self.vres, VRes::V480) {
            self.odd_field
        } else {
            self.scanline & 1 != 0
        };
        if odd && !self.in_vblank {
            stat |= 1 << 31;
        }

        stat
    }

    // ========================================================================
    // GP0 — Rendering commands
    // ========================================================================

    /// Write a word to GP0 (command/data port).
    pub fn gp0_write(&mut self, val: u32) {
        // While a command is being drawn, drawing commands wait in the FIFO.
        // Drawing happens at once when a command starts, so state commands
        // (E1h-E6h, NOPs) that are not queued behind another command can
        // take effect right away.
        if self.fifo.is_empty() && (self.busy == 0 || !self.word_needs_idle(val)) {
            self.gp0_process(val);
        } else {
            self.fifo.push_back(val);
        }
    }

    /// Whether `val` (the next GP0 word) has to wait for drawing to end.
    fn word_needs_idle(&self, val: u32) -> bool {
        match self.gp0_mode {
            Gp0Mode::Command => matches!(val >> 24, 0x02 | 0x20..=0xDF),
            Gp0Mode::Polyline => true,
            Gp0Mode::Params | Gp0Mode::VramWrite => false,
        }
    }

    /// Words in the command FIFO.
    pub fn fifo_len(&self) -> usize {
        self.fifo.len()
    }

    /// Execute FIFO words while the GPU is idle.
    fn drain_fifo(&mut self) {
        while let Some(&val) = self.fifo.front() {
            if self.busy > 0 && self.word_needs_idle(val) {
                break;
            }
            self.fifo.pop_front();
            self.gp0_process(val);
        }
    }

    /// Complete all queued drawing at once (tests).
    #[cfg(test)]
    fn finish_drawing(&mut self) {
        while self.busy > 0 || !self.fifo.is_empty() {
            self.busy = 0;
            self.drain_fifo();
        }
    }

    /// Clear the command FIFO and abort drawing (GP1(00h)/GP1(01h)). The
    /// texture and CLUT caches keep their contents.
    fn reset_fifo(&mut self) {
        self.fifo.clear();
        self.busy = 0;
    }

    fn gp0_process(&mut self, val: u32) {
        match self.gp0_mode {
            Gp0Mode::Command => {
                let cmd = (val >> 24) as u8;
                let nparams = gp0_command_length(cmd);
                if nparams == 1 {
                    // Single-word command — execute immediately
                    self.gp0_buffer.clear();
                    self.gp0_buffer.push(val);
                    self.execute_gp0(cmd);
                } else {
                    // Multi-word command — collect parameters
                    self.gp0_command = cmd;
                    self.gp0_buffer.clear();
                    self.gp0_buffer.push(val);
                    self.gp0_words_remaining = nparams - 1;
                    self.gp0_mode = Gp0Mode::Params;
                }
            }
            Gp0Mode::Params => {
                self.gp0_buffer.push(val);
                self.gp0_words_remaining -= 1;
                if self.gp0_words_remaining == 0 {
                    self.gp0_mode = Gp0Mode::Command;
                    let cmd = self.gp0_command;
                    // Check if this is a polyline command that continues with more vertices
                    let is_polyline = matches!(cmd, 0x48..=0x4F | 0x58..=0x5F);
                    self.execute_gp0(cmd);
                    // After the minimum number of words, polylines continue in Polyline mode
                    if is_polyline {
                        self.polyline_shaded = matches!(cmd, 0x58..=0x5F);
                        self.gp0_mode = Gp0Mode::Polyline;
                    }
                }
            }
            Gp0Mode::VramWrite => {
                // Write two pixels per word (16-bit each)
                let p0 = val as u16;
                let p1 = (val >> 16) as u16;
                self.write_vram_transfer_pixel(p0);
                self.write_vram_transfer_pixel(p1);
            }
            Gp0Mode::Polyline => {
                // Polyline termination check: word matches 0x5???5??? pattern
                // (bits 12-15 == 0x5 AND bits 28-31 == 0x5)
                if val & 0xF000_F000 == 0x5000_5000 {
                    self.gp0_mode = Gp0Mode::Command;
                    self.polyline_pending_color = None;
                    return;
                }
                if self.polyline_shaded {
                    // Shaded polyline: alternating colour and vertex words
                    match self.polyline_pending_color.take() {
                        None => self.polyline_pending_color = Some(val),
                        Some(color_word) => {
                            self.polyline_vertex(val, raster::unpack_color(color_word));
                        }
                    }
                } else {
                    let color = self.polyline_last.1;
                    self.polyline_vertex(val, color);
                }
            }
        }
    }

    fn write_vram_transfer_pixel(&mut self, pixel: u16) {
        let x = (self.vram_transfer_x + self.vram_transfer_cx) & 0x3FF;
        let y = (self.vram_transfer_y + self.vram_transfer_cy) & 0x1FF;

        // CPU->VRAM transfers honour the GP0(E6h) mask settings.
        let idx = (y as usize) * VRAM_WIDTH + (x as usize);
        if !(self.check_mask_bit && self.vram[idx] & 0x8000 != 0) {
            self.vram[idx] = if self.set_mask_bit {
                pixel | 0x8000
            } else {
                pixel
            };
        }

        self.vram_transfer_cx += 1;
        if self.vram_transfer_cx >= self.vram_transfer_w {
            self.vram_transfer_cx = 0;
            self.vram_transfer_cy += 1;
            if self.vram_transfer_cy >= self.vram_transfer_h {
                self.gp0_mode = Gp0Mode::Command;
            }
        }
    }

    fn execute_gp0(&mut self, cmd: u8) {
        // Extract semi-transparency flag from command word (bit 25)
        let cmd_word = self.gp0_buffer[0];
        self.prim_semi_transparent = cmd_word & (1 << 25) != 0;
        self.draw_px = 0;
        self.dispatch_gp0(cmd);
        self.busy += self.render_cost(cmd);
    }

    /// Render time of a command in 1/256 CPU cycles, from the pixels it
    /// touched. Per-pixel costs are fitted to JaCzekanski's gpu/bandwidth
    /// test on hardware: fill 0.086, flat 0.53, semi-transparent 0.79,
    /// 4/8-bit textured 1.06, 15-bit textured 2.8 and VRAM copy 1.34 CPU
    /// cycles per pixel.
    fn render_cost(&self, cmd: u8) -> u64 {
        let px = self.draw_px as u64;
        let draw = |textured: bool, semi: bool| -> u64 {
            if textured && !self.texture_disable {
                if matches!(self.tex_depth(), TextureDepth::T15Bit) {
                    720
                } else {
                    270
                }
            } else if semi {
                203
            } else {
                136
            }
        };
        match cmd {
            0x02 => px * 22,
            0x20..=0x3F | 0x60..=0x7F => px * draw(cmd & 0x04 != 0, cmd & 0x02 != 0),
            0x40..=0x5F => px * draw(false, cmd & 0x02 != 0),
            0x80..=0x9F => {
                let w = ((self.gp0_buffer[3] & 0xFFFF).wrapping_sub(1) & 0x3FF) + 1;
                let h = ((self.gp0_buffer[3] >> 16).wrapping_sub(1) & 0x1FF) + 1;
                (w * h) as u64 * 343
            }
            _ => 0,
        }
    }

    fn dispatch_gp0(&mut self, cmd: u8) {
        match cmd {
            0x00 => {} // NOP
            0x01 => {
                self.clut_cache.clear();
                self.texture_cache.clear();
            }
            0x02 => self.gp0_fill_rect(),
            0x1F => {
                self.is_irq_raised |= !self.irq;
                self.irq = true;
            }
            0x20..=0x3F => self.gp0_polygon(),
            0x40..=0x5F => self.gp0_line(),
            0x60..=0x7F => self.gp0_rectangle(),
            0x80..=0x9F => self.gp0_vram_to_vram(),
            0xA0..=0xBF => self.gp0_cpu_to_vram(),
            0xC0..=0xDF => self.gp0_vram_to_cpu(),
            0xE1 => self.gp0_draw_mode(),
            0xE2 => self.gp0_texture_window(),
            0xE3 => self.gp0_draw_area_top_left(),
            0xE4 => self.gp0_draw_area_bottom_right(),
            0xE5 => self.gp0_draw_offset(),
            0xE6 => self.gp0_mask_bit(),
            _ => {
                // Unknown GP0 command — ignore
            }
        }
    }

    // ========================================================================
    // GP0 environment commands
    // ========================================================================

    fn gp0_draw_mode(&mut self) {
        let val = self.gp0_buffer[0];
        self.apply_texpage(val);
        self.dithering = val & (1 << 9) != 0;
        self.draw_to_display = val & (1 << 10) != 0;
        self.rect_flip_x = val & (1 << 12) != 0;
        self.rect_flip_y = val & (1 << 13) != 0;
    }

    fn gp0_texture_window(&mut self) {
        let val = self.gp0_buffer[0];
        self.tex_window_mask_x = (val & 0x1F) as u8;
        self.tex_window_mask_y = ((val >> 5) & 0x1F) as u8;
        self.tex_window_offset_x = ((val >> 10) & 0x1F) as u8;
        self.tex_window_offset_y = ((val >> 15) & 0x1F) as u8;
    }

    fn gp0_draw_area_top_left(&mut self) {
        let val = self.gp0_buffer[0];
        self.draw_area_left = val & 0x3FF;
        self.draw_area_top = (val >> 10) & 0x1FF;
    }

    fn gp0_draw_area_bottom_right(&mut self) {
        let val = self.gp0_buffer[0];
        self.draw_area_right = val & 0x3FF;
        self.draw_area_bottom = (val >> 10) & 0x1FF;
    }

    fn gp0_draw_offset(&mut self) {
        let val = self.gp0_buffer[0];
        let x = (val & 0x7FF) as u16;
        let y = ((val >> 11) & 0x7FF) as u16;
        // Sign-extend 11-bit values
        self.draw_offset_x = ((x << 5) as i16 >> 5) as i32;
        self.draw_offset_y = ((y << 5) as i16 >> 5) as i32;
    }

    fn gp0_mask_bit(&mut self) {
        let val = self.gp0_buffer[0];
        self.set_mask_bit = val & 1 != 0;
        self.check_mask_bit = val & 2 != 0;
    }

    // ========================================================================
    // GP0 rendering commands
    // ========================================================================

    /// Decode a vertex from a GP0 word: X (bits 0-10), Y (bits 16-26), both 11-bit signed.
    fn decode_vertex(&self, word: u32) -> (i32, i32) {
        // Sign-extend 11-bit fields using arithmetic shift (same approach as mednafen GPU).
        // Shift the 11-bit value into the MSB of i32, then arithmetic-right-shift back.
        let x = ((word << 21) as i32) >> 21;
        let y = (((word >> 16) << 21) as i32) >> 21;
        (x + self.draw_offset_x, y + self.draw_offset_y)
    }

    /// Decode a color from a GP0 word: R (bits 0-7), G (bits 8-15), B (bits 16-23)
    fn decode_color(word: u32) -> (u8, u8, u8) {
        let r = (word & 0xFF) as u8;
        let g = ((word >> 8) & 0xFF) as u8;
        let b = ((word >> 16) & 0xFF) as u8;
        (r, g, b)
    }

    // ========================================================================
    // Rectangles
    // ========================================================================

    fn gp0_fill_rect(&mut self) {
        let (r, g, b) = Self::decode_color(self.gp0_buffer[0]);
        let x = self.gp0_buffer[1] & 0x3F0; // Rounded to 16-pixel boundary
        let y = (self.gp0_buffer[1] >> 16) & 0x1FF;
        let w = ((self.gp0_buffer[2] & 0x3FF) + 0xF) & !0xF; // Rounded up to 16
        let h = (self.gp0_buffer[2] >> 16) & 0x1FF;

        let pixel = rgb_to_15bit(r, g, b);
        for dy in 0..h {
            let py = (y + dy) & 0x1FF;
            if self.is_line_skipped(py) {
                continue;
            }
            self.draw_px += w;
            for dx in 0..w {
                let px = (x + dx) & 0x3FF;
                let idx = (py as usize) * VRAM_WIDTH + (px as usize);
                if idx < self.vram.len() {
                    self.vram[idx] = pixel;
                }
            }
        }
    }

    // ========================================================================
    // VRAM transfers
    // ========================================================================

    fn gp0_vram_to_vram(&mut self) {
        self.texture_cache.clear();
        let src_x = self.gp0_buffer[1] & 0x3FF;
        let src_y = (self.gp0_buffer[1] >> 16) & 0x1FF;
        let dst_x = self.gp0_buffer[2] & 0x3FF;
        let dst_y = (self.gp0_buffer[2] >> 16) & 0x1FF;
        let w = ((self.gp0_buffer[3] & 0xFFFF).wrapping_sub(1) & 0x3FF) + 1;
        let h = (((self.gp0_buffer[3] >> 16).wrapping_sub(1)) & 0x1FF) + 1;

        // Each row is read into a line buffer before it is written back, so
        // horizontally overlapping copies do not smear (rows are processed
        // top to bottom, so vertical overlap does).
        let mut row = [0u16; VRAM_WIDTH];
        for dy in 0..h {
            let sy = ((src_y + dy) & 0x1FF) as usize;
            let dy2 = ((dst_y + dy) & 0x1FF) as usize;
            for dx in 0..w {
                row[dx as usize] = self.vram[sy * VRAM_WIDTH + ((src_x + dx) & 0x3FF) as usize];
            }
            for dx in 0..w {
                let dst_idx = dy2 * VRAM_WIDTH + ((dst_x + dx) & 0x3FF) as usize;
                if self.check_mask_bit && (self.vram[dst_idx] & 0x8000 != 0) {
                    continue;
                }
                let mut pixel = row[dx as usize];
                if self.set_mask_bit {
                    pixel |= 0x8000;
                }
                self.vram[dst_idx] = pixel;
            }
        }
    }

    fn gp0_cpu_to_vram(&mut self) {
        self.texture_cache.clear();
        // Set up transfer parameters and switch to VramWrite mode
        self.vram_transfer_x = self.gp0_buffer[1] & 0x3FF;
        self.vram_transfer_y = (self.gp0_buffer[1] >> 16) & 0x1FF;
        self.vram_transfer_w = ((self.gp0_buffer[2] & 0xFFFF).wrapping_sub(1) & 0x3FF) + 1;
        self.vram_transfer_h = (((self.gp0_buffer[2] >> 16).wrapping_sub(1)) & 0x1FF) + 1;
        self.vram_transfer_cx = 0;
        self.vram_transfer_cy = 0;
        self.gp0_mode = Gp0Mode::VramWrite;
    }

    fn gp0_vram_to_cpu(&mut self) {
        self.texture_cache.clear();
        // Set up VRAM→CPU read transfer
        self.vram_read_x = self.gp0_buffer[1] & 0x3FF;
        self.vram_read_y = (self.gp0_buffer[1] >> 16) & 0x1FF;
        self.vram_read_w = ((self.gp0_buffer[2] & 0xFFFF).wrapping_sub(1) & 0x3FF) + 1;
        self.vram_read_h = (((self.gp0_buffer[2] >> 16).wrapping_sub(1)) & 0x1FF) + 1;
        self.vram_read_cx.set(0);
        self.vram_read_cy.set(0);
        self.vram_read_active.set(true);
        self.vram_read_pending.set(true);
        // Pre-load the first word into the latch
        self.advance_vram_read_latch();
    }

    /// Advance the VRAM read latch by one 32-bit word (2 pixels).
    fn advance_vram_read_latch(&self) {
        if !self.vram_read_active.get() {
            return;
        }
        let p0 = self.read_vram_pixel_for_transfer();
        let p1 = self.read_vram_pixel_for_transfer();
        self.gpu_read_latch.set((p0 as u32) | ((p1 as u32) << 16));
    }

    /// Read and advance one pixel from the VRAM read transfer.
    fn read_vram_pixel_for_transfer(&self) -> u16 {
        if !self.vram_read_active.get() {
            return 0;
        }
        let cx = self.vram_read_cx.get();
        let cy = self.vram_read_cy.get();
        let vx = (self.vram_read_x + cx) & 0x3FF;
        let vy = (self.vram_read_y + cy) & 0x1FF;
        let idx = (vy as usize) * VRAM_WIDTH + (vx as usize);
        let pixel = if idx < self.vram.len() {
            self.vram[idx]
        } else {
            0
        };

        let next_cx = cx + 1;
        if next_cx >= self.vram_read_w {
            self.vram_read_cx.set(0);
            let next_cy = cy + 1;
            self.vram_read_cy.set(next_cy);
            if next_cy >= self.vram_read_h {
                self.vram_read_active.set(false);
            }
        } else {
            self.vram_read_cx.set(next_cx);
        }
        pixel
    }

    // ========================================================================
    // GP1 — Display control commands
    // ========================================================================

    /// Whether the GPU has requested an interrupt since the last call
    pub(crate) fn take_irq(&mut self) -> bool {
        std::mem::take(&mut self.is_irq_raised)
    }

    /// Write a word to GP1 (display control port).
    pub fn gp1_write(&mut self, val: u32) {
        let cmd = (val >> 24) & 0x3F;
        match cmd {
            0x00 => self.gp1_reset(),
            0x01 => {
                // Reset command buffer
                self.reset_fifo();
                self.gp0_mode = Gp0Mode::Command;
                self.gp0_buffer.clear();
                self.gp0_words_remaining = 0;
            }
            0x02 => {
                // Acknowledge IRQ1
                self.irq = false;
            }
            0x03 => {
                // Display enable
                self.display_disabled = val & 1 != 0;
            }
            0x04 => {
                // DMA direction
                self.dma_direction = match val & 3 {
                    0 => DmaDirection::Off,
                    1 => DmaDirection::Fifo,
                    2 => DmaDirection::CpuToGp0,
                    3 => DmaDirection::GpuReadToCpu,
                    _ => unreachable!(),
                };
            }
            0x05 => {
                // Display area start
                self.display_vram_x = val & 0x3FE; // Halfword aligned
                self.display_vram_y = (val >> 10) & 0x1FF;
            }
            0x06 => {
                // Horizontal display range
                self.display_horiz_start = val & 0xFFF;
                self.display_horiz_end = (val >> 12) & 0xFFF;
            }
            0x07 => {
                // Vertical display range
                self.display_vert_start = val & 0x3FF;
                self.display_vert_end = (val >> 10) & 0x3FF;
            }
            0x08 => {
                // Display mode
                let hr1 = val & 3;
                let hr2 = (val >> 6) & 1;
                self.hres = if hr2 != 0 {
                    HRes::H368
                } else {
                    match hr1 {
                        0 => HRes::H256,
                        1 => HRes::H320,
                        2 => HRes::H512,
                        3 => HRes::H640,
                        _ => unreachable!(),
                    }
                };
                self.vres = if val & (1 << 2) != 0 {
                    VRes::V480
                } else {
                    VRes::V240
                };
                self.is_pal = val & (1 << 3) != 0;
                self.display_24bit = val & (1 << 4) != 0;
                self.interlace = val & (1 << 5) != 0;
            }
            0x09 => self.texture_disable_allowed = val & 1 != 0,
            0x10..=0x1F => {
                // Get GPU info
                match val & 0xF {
                    2 => self.gpu_read_latch.set(
                        self.tex_window_mask_x as u32
                            | (self.tex_window_mask_y as u32) << 5
                            | (self.tex_window_offset_x as u32) << 10
                            | (self.tex_window_offset_y as u32) << 15,
                    ),
                    3 => self
                        .gpu_read_latch
                        .set(self.draw_area_left | (self.draw_area_top << 10)),
                    4 => self
                        .gpu_read_latch
                        .set(self.draw_area_right | (self.draw_area_bottom << 10)),
                    5 => self.gpu_read_latch.set(
                        (self.draw_offset_x as u32 & 0x7FF)
                            | ((self.draw_offset_y as u32 & 0x7FF) << 11),
                    ),
                    7 => self.gpu_read_latch.set(2), // GPU version
                    _ => {}
                }
            }
            _ => {} // Unknown GP1 command
        }
    }

    fn gp1_reset(&mut self) {
        self.reset_fifo();
        self.irq = false;
        self.display_disabled = true;
        self.dma_direction = DmaDirection::Off;
        self.display_vram_x = 0;
        self.display_vram_y = 0;
        self.display_horiz_start = 0x200;
        self.display_horiz_end = 0xC00;
        self.display_vert_start = 0x10;
        self.display_vert_end = 0x100;
        self.hres = HRes::H320;
        self.vres = VRes::V240;
        self.gp0_mode = Gp0Mode::Command;
        self.gp0_buffer.clear();
        self.gp0_words_remaining = 0;
        self.polyline_shaded = false;
        self.polyline_pending_color = None;
        self.prim_semi_transparent = false;
        self.draw_area_left = 0;
        self.draw_area_top = 0;
        self.draw_area_right = 0;
        self.draw_area_bottom = 0;
        self.draw_offset_x = 0;
        self.draw_offset_y = 0;
        self.tex_window_mask_x = 0;
        self.tex_window_mask_y = 0;
        self.tex_window_offset_x = 0;
        self.tex_window_offset_y = 0;
        self.set_mask_bit = false;
        self.check_mask_bit = false;
        self.texpage_x = 0;
        self.texpage_y = 0;
        self.semi_transparency = SemiTransparency::Average;
        self.tex_depth_bits = 0;
        self.dithering = false;
        self.draw_to_display = false;
        self.texture_disable = false;
        self.rect_flip_x = false;
        self.rect_flip_y = false;
    }

    /// DMA request line (GPUSTAT bit 25).
    pub fn dma_request(&self) -> bool {
        self.gpustat() & (1 << 25) != 0
    }

    /// Read GP0 (GPUREAD — VRAM data or GPU info).
    pub fn gpuread(&self) -> u32 {
        let latch = self.gpu_read_latch.get();
        if self.vram_read_active.get() {
            // Advance by one word (2 pixels) for the next DMA/CPU read
            self.advance_vram_read_latch();
        } else {
            // The last word of the transfer has been read
            self.vram_read_pending.set(false);
        }
        latch
    }

    /// Video clocks per scanline.
    fn line_length(&self) -> u32 {
        if self.is_pal {
            VIDEO_CLOCKS_PER_LINE_PAL
        } else {
            VIDEO_CLOCKS_PER_LINE_NTSC + u32::from(self.is_long_line)
        }
    }

    /// Scanlines per frame (field).
    fn lines_per_frame(&self) -> u32 {
        if self.is_pal {
            SCANLINES_PAL
        } else {
            SCANLINES_NTSC
        }
    }

    /// Video clocks per pixel for the current horizontal resolution.
    pub fn dot_clock_divider(&self) -> u32 {
        match self.hres {
            HRes::H256 => 10,
            HRes::H320 => 8,
            HRes::H368 => 7,
            HRes::H512 => 5,
            HRes::H640 => 4,
        }
    }

    /// Video clock position where horizontal blanking starts.
    fn hblank_start(&self) -> u32 {
        self.display_horiz_end.clamp(1, self.line_length() - 1)
    }

    /// Scanline where vertical blanking starts (end of the display range).
    fn vblank_start_line(&self) -> u32 {
        self.display_vert_end.clamp(1, self.lines_per_frame() - 1)
    }

    /// Scanline where vertical blanking ends (start of the display range).
    fn vblank_end_line(&self) -> u32 {
        self.display_vert_start.min(self.vblank_start_line() - 1)
    }

    /// Advance the video timing generator by `cpu_cycles` system clocks.
    ///
    /// The video clock comes from its own crystal, see [`VideoClock`].
    /// A scanline is 3412.5 (NTSC) or 3405 (PAL) video clocks; a frame is
    /// 263 or 314 lines. HBlank starts at the end of the horizontal display
    /// range (GP1(06h)), VBlank covers the lines outside the vertical display
    /// range (GP1(07h)).
    pub fn advance(&mut self, cpu_cycles: u32) -> VideoEvents {
        if self.busy > 0 {
            self.busy = self.busy.saturating_sub(cpu_cycles as u64 * 256);
            if self.busy == 0 {
                self.drain_fifo();
            }
        }
        let mut ev = VideoEvents::default();
        let (numerator, denominator) = self.video_clock.ratio();
        let video = u64::from(cpu_cycles) * numerator + u64::from(self.video_frac);
        self.video_frac = (video % denominator) as u32;
        let mut video = (video / denominator) as u32;

        // Dot clock for timer 0
        self.dot_frac += video;
        let div = self.dot_clock_divider();
        ev.dots = self.dot_frac / div;
        self.dot_frac %= div;

        while video > 0 {
            let line_len = self.line_length();
            let hb = self.hblank_start();
            let left = self.display_horiz_start.min(hb - 1).max(1);
            let next_boundary = match self.line_pos {
                position if position < left => left,
                position if position < hb => hb,
                _ => line_len,
            };
            let step = video.min(next_boundary - self.line_pos);
            self.line_pos += step;
            video -= step;
            if self.line_pos == left && step > 0 {
                self.show_line();
            }
            if self.line_pos == hb && step > 0 {
                ev.hblanks += 1;
                ev.hblank_started = true;
                self.in_hblank = true;
            }
            if self.line_pos >= line_len {
                self.line_pos = 0;
                self.is_long_line = !self.is_long_line;
                self.in_hblank = false;
                ev.hblank_ended = true;
                self.next_scanline(&mut ev);
            }
        }
        ev
    }

    fn next_scanline(&mut self, ev: &mut VideoEvents) {
        self.scanline += 1;
        if self.scanline >= self.lines_per_frame() {
            self.scanline = 0;
            // Interlaced modes alternate fields every frame
            if self.interlace {
                self.odd_field = !self.odd_field;
            } else {
                self.odd_field = false;
            }
        }
        if self.scanline == self.vblank_start_line() {
            self.in_vblank = true;
            ev.vblank_started = true;
            self.close_window();
        } else if self.scanline == self.vblank_end_line() && self.in_vblank {
            self.in_vblank = false;
            ev.vblank_ended = true;
        }
    }

    /// Current scanline (0 = first line of the frame).
    pub fn scanline(&self) -> u32 {
        self.scanline
    }

    /// Advance GPU timing by one scanline.
    pub fn step_scanline(&mut self) -> VideoEvents {
        // Enough CPU cycles to cover one line, rounding up.
        let (numerator, denominator) = self.video_clock.ratio();
        let line = u64::from(self.line_length()) * denominator;
        let cycles = (line - u64::from(self.video_frac)).div_ceil(numerator);
        self.advance(cycles as u32)
    }
}

impl Renderer for Gpu {
    fn get_frame(&self) -> &Frame {
        &self.frame
    }

    fn get_frame_mut(&mut self) -> &mut Frame {
        &mut self.frame
    }

    fn clear(&mut self, _color: u32) {
        for pixel in self.vram.iter_mut() {
            *pixel = 0;
        }
    }

    fn reset(&mut self) {
        self.reset();
    }

    fn name(&self) -> &str {
        "PS1 GPU"
    }

    fn resize(&mut self, _width: u32, _height: u32) {
        // GPU resolution is controlled by GP1 commands
    }
}

// ============================================================================
// Helper functions
// ============================================================================

/// Expand a 5-bit colour component to 8 bits.
/// Uses the standard (c << 3) | (c >> 2) formula so that 0→0 and 31→255.
#[inline]
fn expand5to8(c: u8) -> u8 {
    (c << 3) | (c >> 2)
}

/// Convert RGB888 to PS1 15-bit pixel (XBBBBBGGGGGRRRRR).
fn rgb_to_15bit(r: u8, g: u8, b: u8) -> u16 {
    let r5 = (r >> 3) as u16;
    let g5 = (g >> 3) as u16;
    let b5 = (b >> 3) as u16;
    r5 | (g5 << 5) | (b5 << 10)
}

/// Convert PS1 15-bit pixel to ARGB8888.
fn pixel15_to_argb(pixel: u16) -> u32 {
    let r = expand5to8((pixel & 0x1F) as u8) as u32;
    let g = expand5to8(((pixel >> 5) & 0x1F) as u8) as u32;
    let b = expand5to8(((pixel >> 10) & 0x1F) as u8) as u32;
    0xFF00_0000 | (r << 16) | (g << 8) | b
}

/// PS1 dithering — 4×4 Bayer matrix applied to 8-bit colour before truncation
/// to 5-bit (via rgb_to_15bit). Offsets are in the range [-4, +3].
/// Source: Nocash PSX-SPX "Dither" section.
const DITHER_TABLE: [[i8; 4]; 4] = [
    [-4, 0, -3, 1],
    [2, -2, 3, -1],
    [-3, 1, -4, 0],
    [3, -1, 2, -2],
];

/// Apply PS1 semi-transparency blending to a pixel.
/// mode: 0=B/2+F/2, 1=B+F, 2=B-F, 3=B+F/4
/// src: foreground (new pixel) color as 15-bit
/// dst: background (existing VRAM) color as 15-bit
fn blend_semi_transparent(mode: u8, src: u16, dst: u16) -> u16 {
    let sr = (src & 0x1F) as i32;
    let sg = ((src >> 5) & 0x1F) as i32;
    let sb = ((src >> 10) & 0x1F) as i32;
    let dr = (dst & 0x1F) as i32;
    let dg = ((dst >> 5) & 0x1F) as i32;
    let db = ((dst >> 10) & 0x1F) as i32;

    let (r, g, b) = match mode {
        0 => (
            ((dr + sr) / 2).min(31),
            ((dg + sg) / 2).min(31),
            ((db + sb) / 2).min(31),
        ),
        1 => ((dr + sr).min(31), (dg + sg).min(31), (db + sb).min(31)),
        2 => ((dr - sr).max(0), (dg - sg).max(0), (db - sb).max(0)),
        3 => (
            (dr + sr / 4).min(31),
            (dg + sg / 4).min(31),
            (db + sb / 4).min(31),
        ),
        _ => (sr, sg, sb),
    };
    (r as u16) | ((g as u16) << 5) | ((b as u16) << 10)
}

/// Get the number of 32-bit words for a GP0 command.
fn gp0_command_length(cmd: u8) -> u32 {
    match cmd {
        0x00 => 1,         // NOP
        0x01 => 1,         // Clear cache
        0x02 => 3,         // Fill rect
        0x20..=0x23 => 4,  // Monochrome triangle
        0x24..=0x27 => 7,  // Textured triangle
        0x28..=0x2B => 5,  // Monochrome quad
        0x2C..=0x2F => 9,  // Textured quad
        0x30..=0x33 => 6,  // Shaded triangle
        0x34..=0x37 => 9,  // Shaded textured triangle
        0x38..=0x3B => 8,  // Shaded quad
        0x3C..=0x3F => 12, // Shaded textured quad
        0x40..=0x47 => 3,  // Monochrome line
        0x48..=0x4F => 3,  // Monochrome polyline (minimum)
        0x50..=0x57 => 4,  // Shaded line
        0x58..=0x5F => 4,  // Shaded polyline (minimum)
        0x60..=0x63 => 3,  // Variable-size mono rect
        0x64..=0x67 => 4,  // Variable-size textured rect
        0x68..=0x6B => 2,  // 1x1 mono rect
        0x6C..=0x6F => 3,  // 1x1 textured rect
        0x70..=0x73 => 2,  // 8x8 mono rect
        0x74..=0x77 => 3,  // 8x8 textured rect
        0x78..=0x7B => 2,  // 16x16 mono rect
        0x7C..=0x7F => 3,  // 16x16 textured rect
        0x80..=0x9F => 4,  // VRAM-to-VRAM copy
        0xA0..=0xBF => 3,  // CPU-to-VRAM (header, then pixel data follows)
        0xC0..=0xDF => 3,  // VRAM-to-CPU
        0xE1..=0xE6 => 1,  // Environment commands
        _ => 1,            // Unknown, consume 1 word
    }
}

// ============================================================================
// Inspector data for debugging GUI
// ============================================================================

fn empty_frame() -> Frame {
    Frame::new(320, 240)
}

/// GPU inspector data exported for the debug UI
pub struct Ps1GpuInspectorData {
    pub gpustat: u32,
    pub display_vram_x: u32,
    pub display_vram_y: u32,
    pub display_horiz_start: u32,
    pub display_horiz_end: u32,
    pub display_vert_start: u32,
    pub display_vert_end: u32,
    pub hres_str: String,
    pub vres_str: String,
    pub is_pal: bool,
    pub display_24bit: bool,
    pub interlace: bool,
    pub display_disabled: bool,
    pub draw_area_left: u32,
    pub draw_area_top: u32,
    pub draw_area_right: u32,
    pub draw_area_bottom: u32,
    pub draw_offset_x: i32,
    pub draw_offset_y: i32,
    pub texpage_x: u32,
    pub texpage_y: u32,
    pub tex_depth_str: String,
    pub semi_transparency_str: String,
    pub dithering: bool,
    pub set_mask_bit: bool,
    pub check_mask_bit: bool,
    pub tex_window_mask_x: u8,
    pub tex_window_mask_y: u8,
    pub tex_window_offset_x: u8,
    pub tex_window_offset_y: u8,
    pub scanline: u32,
    pub in_vblank: bool,
    pub irq: bool,
}

impl Gpu {
    /// Get inspector data for the debug UI
    pub fn get_inspector_data(&self) -> Ps1GpuInspectorData {
        Ps1GpuInspectorData {
            gpustat: self.gpustat(),
            display_vram_x: self.display_vram_x,
            display_vram_y: self.display_vram_y,
            display_horiz_start: self.display_horiz_start,
            display_horiz_end: self.display_horiz_end,
            display_vert_start: self.display_vert_start,
            display_vert_end: self.display_vert_end,
            hres_str: format!("{:?}", self.hres),
            vres_str: format!("{:?}", self.vres),
            is_pal: self.is_pal,
            display_24bit: self.display_24bit,
            interlace: self.interlace,
            display_disabled: self.display_disabled,
            draw_area_left: self.draw_area_left,
            draw_area_top: self.draw_area_top,
            draw_area_right: self.draw_area_right,
            draw_area_bottom: self.draw_area_bottom,
            draw_offset_x: self.draw_offset_x,
            draw_offset_y: self.draw_offset_y,
            texpage_x: self.texpage_x,
            texpage_y: self.texpage_y,
            tex_depth_str: format!("{:?}", self.tex_depth()),
            semi_transparency_str: format!("{:?}", self.semi_transparency),
            dithering: self.dithering,
            set_mask_bit: self.set_mask_bit,
            check_mask_bit: self.check_mask_bit,
            tex_window_mask_x: self.tex_window_mask_x,
            tex_window_mask_y: self.tex_window_mask_y,
            tex_window_offset_x: self.tex_window_offset_x,
            tex_window_offset_y: self.tex_window_offset_y,
            scanline: self.scanline,
            in_vblank: self.in_vblank,
            irq: self.irq,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn make_gpu() -> Gpu {
        let mut gpu = Gpu::new();
        // Set full draw area
        gpu.draw_area_left = 0;
        gpu.draw_area_right = 1023;
        gpu.draw_area_top = 0;
        gpu.draw_area_bottom = 511;
        gpu
    }

    #[test]
    fn test_gpu_vram_to_cpu_transfer() {
        let mut gpu = make_gpu();

        // Write known pixel values to VRAM at (10, 5)
        let vram_x = 10usize;
        let vram_y = 5usize;
        gpu.vram[vram_y * VRAM_WIDTH + vram_x] = 0x1234;
        gpu.vram[vram_y * VRAM_WIDTH + vram_x + 1] = 0x5678;

        // Set up VRAM→CPU transfer via GP0 0xC0 command
        gpu.gp0_write(0xC000_0000);
        gpu.gp0_write((vram_y as u32) << 16 | vram_x as u32);
        gpu.gp0_write(0x0001_0002); // h=1, w=2

        // Read back the VRAM data via GPUREAD
        let word0 = gpu.gpuread();
        // Should be 0x5678_1234 (two pixels packed LE)
        assert_eq!(
            word0, 0x5678_1234,
            "VRAM→CPU transfer should return packed pixels"
        );
    }

    #[test]
    fn test_gpu_vram_to_cpu_single_pixel() {
        let mut gpu = make_gpu();

        // Write a single known pixel
        gpu.vram[0] = 0xABCD;
        // Set up a 1×1 transfer from (0, 0)
        gpu.gp0_write(0xC000_0000);
        gpu.gp0_write(0x0000_0000); // position (0, 0)
        gpu.gp0_write(0x0001_0001); // h=1, w=1

        let word = gpu.gpuread();
        // Low 16 bits should be the pixel; high 16 bits undefined (second read advances)
        assert_eq!(
            word & 0xFFFF,
            0xABCD,
            "single pixel VRAM read should match written value"
        );
    }

    #[test]
    fn test_gpu_semi_transparency_add() {
        let mut gpu = make_gpu();

        // Set background: pure blue (B=31 in 15-bit → 0x7C00)
        gpu.vram[0] = 0x7C00;

        // Draw with Add semi-transparency: src = pure red (R=31 in 15-bit → 0x001F)
        gpu.semi_transparency = SemiTransparency::Add;
        gpu.prim_semi_transparent = true;
        gpu.plot(
            0,
            0,
            [0xF8, 0, 0],
            None,
            raster::PixelMode {
                semi: true,
                dither: false,
            },
        ); // R=248 → 5-bit R=31

        // Expected: bg(0x7C00) + src(0x001F) = 0x7C1F (blue + red = purple)
        assert_eq!(gpu.vram[0], 0x7C1F, "Add blend should sum channels");
    }

    #[test]
    fn test_gpu_semi_transparency_average() {
        let mut gpu = make_gpu();

        // Background: full white (0x7FFF)
        gpu.vram[100] = 0x7FFF;

        // Draw with Average mode: src = full white (0x7FFF)
        gpu.semi_transparency = SemiTransparency::Average;
        gpu.prim_semi_transparent = true;
        gpu.plot(
            100,
            0,
            [0xF8, 0xF8, 0xF8],
            None,
            raster::PixelMode {
                semi: true,
                dither: false,
            },
        ); // near-white (R=G=B=31 after 5-bit)

        // Average(0x7FFF, 0x7FFF) = 0x7FFF (all channels stay at max)
        assert_eq!(
            gpu.vram[100], 0x7FFF,
            "average blend of two full-whites should stay white"
        );
    }

    #[test]
    fn test_gpu_polyline_draws_multiple_segments() {
        let mut gpu = make_gpu();

        // Mono polyline: draw two segments (0,0)→(10,0)→(20,0) then terminate
        gpu.gp0_write(0x4800_FF00); // cmd=0x48, G=255 → green polyline
        gpu.gp0_write(0x0000_0000); // v0 = (0, 0)
        gpu.gp0_write(0x0000_000A); // v1 = (10, 0) — first segment drawn here
                                    // Now in Polyline mode
        gpu.gp0_write(0x0000_0014); // v2 = (20, 0) — second segment
        gpu.gp0_write(0x5000_5000); // terminator
        gpu.finish_drawing();

        // Pixel at (0,0) should have been written (start of first segment)
        let p0 = gpu.vram[0];
        let g0 = (p0 >> 5) & 0x1F;
        assert!(
            g0 > 0,
            "pixel at (0,0) should be green (G channel > 0), got 0x{:04X}",
            p0
        );

        // Pixel at (15,0) should have been written (middle of second segment)
        let p15 = gpu.vram[15];
        let g15 = (p15 >> 5) & 0x1F;
        assert!(
            g15 > 0,
            "pixel at (15,0) should be green (G channel > 0), got 0x{:04X}",
            p15
        );
    }

    #[test]
    fn test_gpu_polyline_terminator_exits_polyline_mode() {
        let mut gpu = make_gpu();

        // Start a mono polyline
        gpu.gp0_write(0x48FF_0000); // red polyline
        gpu.gp0_write(0x0000_0000); // v0
        gpu.gp0_write(0x0000_0005); // v1 — now in Polyline mode
        gpu.gp0_write(0x5000_5000); // terminator — should return to Command mode
        gpu.finish_drawing();

        // Send a NOP — should work without panic or garbage
        gpu.gp0_write(0x0000_0000);
        assert_eq!(
            gpu.gp0_mode,
            Gp0Mode::Command,
            "GPU should be in Command mode after polyline terminator"
        );
    }

    #[test]
    fn test_gpu_fill_rect_ignores_mask_check() {
        let mut gpu = make_gpu();

        // Fill rect (0x02) should NOT check mask bit — it always writes
        gpu.vram[0] = 0x8000; // set mask bit in background
        gpu.check_mask_bit = true;

        // Draw a fill rect that covers pixel (0,0)
        gpu.gp0_write(0x0200_00FF); // R=255 → 5-bit R=31
        gpu.gp0_write(0x0000_0000); // x=0, y=0
        gpu.gp0_write(0x0001_0010); // h=1, w=16

        // fill_rect (0x02) always writes regardless of mask
        let p = gpu.vram[0];
        assert_eq!(p & 0x1F, 31, "fill_rect should write to masked pixels");
    }

    #[test]
    fn test_gpu_line_respects_draw_area() {
        let mut gpu = Gpu::new();
        gpu.draw_area_left = 10;
        gpu.draw_area_right = 20;
        gpu.draw_area_top = 10;
        gpu.draw_area_bottom = 20;
        gpu.prim_semi_transparent = false;

        // Horizontal line y=15 from x=0..30: only x in 10..=20 is written
        gpu.gp0_write(0x4000_00FF);
        gpu.gp0_write(15 << 16);
        gpu.gp0_write((15 << 16) | 30);
        let row = 15 * VRAM_WIDTH;
        assert_eq!(gpu.vram[row + 5], 0, "outside draw area");
        assert_eq!(gpu.vram[row + 25], 0, "outside draw area");
        assert_eq!(gpu.vram[row + 15] & 0x1F, 31, "inside draw area");
        assert_eq!(gpu.vram[5 * VRAM_WIDTH + 5], 0);
    }

    #[test]
    fn test_gpu_gpuinfo_draw_area_latch() {
        let mut gpu = make_gpu();
        gpu.draw_area_left = 100;
        gpu.draw_area_top = 50;

        // GP1 0x10_0003 should load draw area top-left into GPU read latch
        gpu.gp1_write(0x1000_0003);
        let latch = gpu.gpuread();
        assert_eq!(
            latch & 0x3FF,
            100,
            "draw area left should be in bits 0-9 of GPU info latch"
        );
        assert_eq!(
            (latch >> 10) & 0x1FF,
            50,
            "draw area top should be in bits 10-18 of GPU info latch"
        );
    }

    // =========================================================================
    // New tests for improved behaviours
    // =========================================================================

    #[test]
    fn test_decode_vertex_negative_x() {
        // 11-bit signed: 0x400 = 1024 which maps to -1024 in two's complement.
        let gpu = make_gpu();
        // word with X=0x400 (sign bit set → -1024), Y=0 (no offset)
        let (x, y) = gpu.decode_vertex(0x0000_0400);
        assert_eq!(x, -1024, "X=0x400 should sign-extend to -1024");
        assert_eq!(y, 0);
    }

    #[test]
    fn test_decode_vertex_negative_y() {
        let gpu = make_gpu();
        // word with X=0, Y=0x700 (= -256 as 11-bit signed)
        let (x, y) = gpu.decode_vertex(0x0700_0000);
        assert_eq!(x, 0);
        assert_eq!(y, -256, "Y=0x700 should sign-extend to -256");
    }

    #[test]
    fn test_decode_vertex_positive_max() {
        let gpu = make_gpu();
        // 0x3FF = 1023, maximum positive 11-bit value
        let (x, y) = gpu.decode_vertex(0x03FF_03FF);
        assert_eq!(x, 1023);
        assert_eq!(y, 1023);
    }

    #[test]
    fn test_decode_vertex_negative_one() {
        let gpu = make_gpu();
        // 0x7FF = -1 in 11-bit two's complement
        let (x, y) = gpu.decode_vertex(0x07FF_07FF);
        assert_eq!(x, -1);
        assert_eq!(y, -1);
    }

    #[test]
    fn test_expand5to8_boundary_values() {
        // 0 → 0, 31 → 255
        assert_eq!(expand5to8(0), 0, "5-bit 0 should expand to 0");
        assert_eq!(expand5to8(31), 255, "5-bit 31 should expand to 255");
        // Intermediate: 16 → (16<<3)|(16>>2) = 128|4 = 132
        assert_eq!(expand5to8(16), 132);
    }

    #[test]
    fn test_pixel15_to_argb_full_white() {
        // 0x7FFF = R=31 G=31 B=31 → all channels should be 255 after expansion
        let argb = pixel15_to_argb(0x7FFF);
        assert_eq!(argb & 0xFF, 255, "blue channel should be 255");
        assert_eq!((argb >> 8) & 0xFF, 255, "green channel should be 255");
        assert_eq!((argb >> 16) & 0xFF, 255, "red channel should be 255");
        assert_eq!((argb >> 24) & 0xFF, 0xFF, "alpha should be opaque");
    }

    #[test]
    fn test_pixel15_to_argb_full_black() {
        let argb = pixel15_to_argb(0x0000);
        assert_eq!(argb, 0xFF00_0000, "0x0000 should produce opaque black");
    }

    fn send(gpu: &mut Gpu, words: &[u32]) {
        for &w in words {
            gpu.gp0_write(w);
        }
        gpu.finish_drawing();
    }

    #[test]
    fn test_drawing_takes_time_and_queues_commands() {
        let mut gpu = Gpu::new();
        full_draw_area(&mut gpu);
        // 64x64 flat rectangle: 4096 px at ~0.53 cycles each.
        for w in [0x6000_00FF, 0, (64 << 16) | 64] {
            gpu.gp0_write(w);
        }
        assert_eq!(gpu.gpustat() & (1 << 26), 0, "busy while drawing");
        // A fill queued behind it waits in the FIFO.
        for w in [0x0200_FF00, 100, (16 << 16) | 16] {
            gpu.gp0_write(w);
        }
        assert_eq!(gpu.fifo_len(), 3);
        assert_eq!(gpu.vram[100], 0);
        gpu.advance(4096 * 136 / 256 + 1);
        assert_eq!(gpu.fifo_len(), 0);
        assert_ne!(gpu.vram[100], 0, "queued fill ran when drawing ended");
        gpu.advance(1000);
        assert_ne!(gpu.gpustat() & (1 << 26), 0, "idle again");
    }

    fn full_draw_area(gpu: &mut Gpu) {
        send(gpu, &[0xE300_0000, 0xE400_0000 | 1023 | (511 << 10)]);
    }

    #[test]
    fn test_large_triangle_culled() {
        let mut gpu = make_gpu();
        full_draw_area(&mut gpu);
        // Triangle 1024 pixels wide: discarded by the hardware.
        send(&mut gpu, &[0x2000_00FF, 0, 1024, 512 | (100 << 16)]);
        assert!(gpu.vram.iter().all(|&p| p == 0));
    }

    #[test]
    fn test_normal_triangle_not_culled() {
        let mut gpu = make_gpu();
        full_draw_area(&mut gpu);
        send(
            &mut gpu,
            &[
                0x2000_00FF,
                10 | (10 << 16),
                110 | (10 << 16),
                60 | (60 << 16),
            ],
        );
        assert_eq!(gpu.vram[26 * VRAM_WIDTH + 60], 0x001F);
    }

    #[test]
    fn test_triangle_fill_rule_excludes_right_and_bottom() {
        let mut gpu = make_gpu();
        full_draw_area(&mut gpu);
        // Quad 0,0 - 4,4 as two triangles: exactly 4x4 pixels.
        send(&mut gpu, &[0x2800_FFFF, 0, 4, 4 << 16, 4 | (4 << 16)]);
        let drawn: usize = (0..6)
            .flat_map(|y| (0..6).map(move |x| (x, y)))
            .filter(|&(x, y)| gpu.vram[y * VRAM_WIDTH + x] != 0)
            .count();
        assert_eq!(drawn, 16);
        assert_eq!(gpu.vram[3 * VRAM_WIDTH + 3], 0x03FF);
        assert_eq!(gpu.vram[4 * VRAM_WIDTH + 3], 0);
    }

    #[test]
    fn test_gouraud_interpolation_fixed_point() {
        let mut gpu = make_gpu();
        full_draw_area(&mut gpu);
        // 1-pixel-high strip from red to green over 9 pixels (as Jakub's
        // uv-interpolation test): x = 4 is the midpoint.
        let (x, y, w) = (0u32, 0u32, 8u32);
        send(
            &mut gpu,
            &[
                0x3800_00FF,
                x | (y << 16),
                0x0000_FF00,
                (x + w) | (y << 16),
                0x0000_00FF,
                x | ((y + 1) << 16),
                0x0000_FF00,
                (x + w) | ((y + 1) << 16),
            ],
        );
        // (255 - 255 * 4 / 8) = 127.5 -> 128 after the +0.5 rounding.
        assert_eq!(gpu.vram[4] & 0x1F, 128 >> 3);
        assert_eq!(gpu.vram[0], 0x001F);
        assert_eq!(gpu.vram[8], 0, "right edge excluded");
    }

    fn dithered_red(x: i32, y: i32, r: i32) -> u16 {
        let mut gpu = Gpu::new();
        let mode = raster::PixelMode {
            semi: false,
            dither: true,
        };
        gpu.plot(x, y, [r, 0, 0], None, mode);
        gpu.vram[y as usize * VRAM_WIDTH + x as usize] & 0x1F
    }

    #[test]
    fn test_dithering_shifts_channel_values() {
        // Offset at (0,0) is -4: 104 -> 100 -> 5-bit 12 (13 undithered).
        assert_eq!(dithered_red(0, 0, 104), 12);
    }

    #[test]
    fn test_dithering_clamps_at_zero() {
        assert_eq!(dithered_red(0, 0, 2), 0);
    }

    #[test]
    fn test_dithering_clamps_at_255() {
        // (x=2, y=1) has offset +3.
        assert_eq!(dithered_red(2, 1, 255), 31);
    }

    #[test]
    fn test_line_endpoints_and_dither() {
        let mut gpu = make_gpu();
        // Diagonal (0,0)-(3,3): k=3, four pixels on the diagonal
        gpu.gp0_write(0x4000_00F8);
        gpu.gp0_write(0);
        gpu.gp0_write((3 << 16) | 3);
        for i in 0..4 {
            assert_eq!(gpu.vram[i * VRAM_WIDTH + i] & 0x1F, 31, "pixel {i}");
        }
        assert_eq!(gpu.vram[4 * VRAM_WIDTH + 4], 0);
        // Flat lines are dithered when dithering is on
        gpu.dithering = true;
        gpu.gp0_write(0x4000_0068); // R=104
        gpu.gp0_write(10 << 16);
        gpu.gp0_write((10 << 16) | 1);
        gpu.finish_drawing();
        // (0,10) has offset -3: 104 -> 101 -> 12 (13 undithered)
        assert_eq!(gpu.vram[10 * VRAM_WIDTH] & 0x1F, 12);
    }

    #[test]
    fn test_vram_to_vram_respects_mask_check() {
        let mut gpu = make_gpu();

        // Mark destination pixel (0, 0) as masked
        gpu.vram[0] = 0x8000;
        gpu.check_mask_bit = true;

        // Write source pixel at (1, 0)
        gpu.vram[1] = 0x001F; // red

        // Copy (1,0) → (0,0): destination is masked, should be skipped
        gpu.gp0_write(0x8000_0000); // VRAM-to-VRAM copy
        gpu.gp0_write(0x0000_0001); // src (1, 0)
        gpu.gp0_write(0x0000_0000); // dst (0, 0)
        gpu.gp0_write(0x0001_0001); // w=1, h=1

        assert_eq!(
            gpu.vram[0], 0x8000,
            "masked destination pixel should not be overwritten"
        );
    }

    #[test]
    fn test_vram_to_vram_sets_mask_bit() {
        let mut gpu = make_gpu();

        gpu.set_mask_bit = true;
        gpu.vram[1] = 0x001F; // source: red (no mask bit)

        // Copy (1,0) → (0,0)
        gpu.gp0_write(0x8000_0000);
        gpu.gp0_write(0x0000_0001); // src (1, 0)
        gpu.gp0_write(0x0000_0000); // dst (0, 0)
        gpu.gp0_write(0x0001_0001); // w=1, h=1

        assert_eq!(
            gpu.vram[0] & 0x8000,
            0x8000,
            "set_mask_bit should force bit 15 on copied pixels"
        );
        assert_eq!(
            gpu.vram[0] & 0x7FFF,
            0x001F,
            "pixel data should be preserved"
        );
    }

    #[test]
    fn test_interlace_field_toggles_each_frame() {
        let mut gpu = Gpu::new();
        gpu.interlace = true;

        assert!(!gpu.odd_field, "initial field should be even");

        // Advance through enough scanlines to complete a frame (NTSC = 263 lines)
        for _ in 0..263 {
            gpu.step_scanline();
        }
        assert!(gpu.odd_field, "field should toggle to odd after one frame");

        for _ in 0..263 {
            gpu.step_scanline();
        }
        assert!(
            !gpu.odd_field,
            "field should toggle back to even after two frames"
        );
    }

    #[test]
    fn test_interlace_field_not_toggled_when_disabled() {
        let mut gpu = Gpu::new();
        gpu.interlace = false;

        for _ in 0..263 {
            gpu.step_scanline();
        }
        assert!(
            !gpu.odd_field,
            "odd_field should not toggle when interlace is disabled"
        );
    }

    #[test]
    fn test_gpustat_interlace_field_bit() {
        let mut gpu = Gpu::new();
        gpu.interlace = true;
        gpu.vres = VRes::V480;
        gpu.odd_field = true;

        let stat = gpu.gpustat();
        assert_ne!(
            stat & (1 << 31),
            0,
            "GPUSTAT bit 31 should be set when odd_field is true"
        );

        gpu.odd_field = false;
        let stat = gpu.gpustat();
        assert_eq!(
            stat & (1 << 31),
            0,
            "GPUSTAT bit 31 should be clear when odd_field is false"
        );
    }

    /// Lines 0 and 1 after filling both, and the time it took
    fn draw_two_lines(gpu: &mut Gpu, command: &[u32]) -> ([bool; 2], u64) {
        gpu.vram.fill(0);
        send(gpu, command);
        let time = gpu.busy;
        gpu.finish_drawing();
        ([0, 1].map(|y| gpu.vram[y * VRAM_WIDTH + 2] != 0), time)
    }

    #[test]
    fn drawing_skips_the_field_on_display() {
        const FILL: &[u32] = &[0x02FF_FFFF, 0, 2 << 16 | 16];
        const RECTANGLE: &[u32] = &[0x60FF_FFFF, 0, 2 << 16 | 16];
        const POLYGON: &[u32] = &[0x28FF_FFFF, 0, 16, 2 << 16, 2 << 16 | 16];
        const LINE: &[u32] = &[0x40FF_FFFF, 2, 1 << 16 | 2];

        let mut gpu = Gpu::new();
        full_draw_area(&mut gpu);
        gpu.gp1_write(0x0800_0027);
        for command in [FILL, RECTANGLE, POLYGON, LINE] {
            gpu.gp0_write(0xE100_0400);
            let (lines, full_time) = draw_two_lines(&mut gpu, command);
            assert_eq!(lines, [true, true], "drawing to the display is allowed");

            gpu.gp0_write(0xE100_0000);
            let (lines, time) = draw_two_lines(&mut gpu, command);
            assert_eq!(lines, [false, true], "even field on display");
            if command != LINE {
                assert_eq!(time * 2, full_time);
            }

            // The other field starts at an odd address.
            gpu.gp1_write(0x0500_0400);
            assert_eq!(draw_two_lines(&mut gpu, command).0, [true, false]);
            gpu.gp1_write(0x0500_0000);
        }

        // Only 480 lines with interlace have two fields.
        for mode in [0x03, 0x07, 0x23] {
            gpu.gp1_write(0x0800_0000 | mode);
            assert_eq!(draw_two_lines(&mut gpu, FILL).0, [true, true]);
        }
    }

    #[test]
    fn the_field_on_display_changes_when_vblank_starts() {
        let mut gpu = Gpu::new();
        gpu.gp1_write(0x0800_0027);
        while !gpu.step_scanline().vblank_ended {}
        for _ in 0..3 {
            let field = gpu.field_on_display();
            while !gpu.step_scanline().vblank_started {
                assert_eq!(gpu.field_on_display(), field);
            }
            while !gpu.step_scanline().vblank_ended {
                assert_eq!(gpu.field_on_display(), !field);
            }
        }
    }

    #[test]
    fn test_texel_clut_lookup() {
        let mut gpu = make_gpu();
        gpu.vram[VRAM_WIDTH + 1] = 0x801F; // CLUT entry 1 at (0, 1)
        gpu.vram[256 * VRAM_WIDTH] = 0x0001; // 4-bit texel 0 = index 1
        let tex = raster::TexSource {
            page_x: 0,
            page_y: 256,
            depth: TextureDepth::T4Bit,
            clut_x: 0,
            clut_y: 1,
            clut_attr: 1 << 6,
            raw: false,
        };
        gpu.load_clut(&tex);
        assert_eq!(gpu.fetch_texel(0, 0, &tex), 0x801F);
        assert_eq!(gpu.fetch_texel(1, 0, &tex), gpu.vram[VRAM_WIDTH]);
    }

    #[test]
    fn test_clut_cache_reload_rules() {
        let mut gpu = make_gpu();
        gpu.vram[VRAM_WIDTH + 1] = 0x1111;
        gpu.vram[VRAM_WIDTH + 20] = 0x2222;
        gpu.vram[256 * VRAM_WIDTH] = 0x0001; // texel 0 = index 1
        let mut tex = raster::TexSource {
            page_x: 0,
            page_y: 256,
            depth: TextureDepth::T4Bit,
            clut_x: 0,
            clut_y: 1,
            clut_attr: 1 << 6,
            raw: false,
        };
        gpu.load_clut(&tex);
        gpu.vram[VRAM_WIDTH + 1] = 0x3333;
        // Same CLUT: cached entries are used
        gpu.load_clut(&tex);
        assert_eq!(gpu.fetch_texel(0, 0, &tex), 0x1111);
        // 8-bit needs more entries: reload
        tex.depth = TextureDepth::T8Bit;
        gpu.load_clut(&tex);
        assert_eq!(gpu.fetch_texel(0, 0, &tex), 0x3333);
        assert_eq!(gpu.clut_cache[20], 0x2222);
        // Back to 4-bit: all needed entries are cached
        gpu.vram[VRAM_WIDTH + 1] = 0x4444;
        tex.depth = TextureDepth::T4Bit;
        gpu.load_clut(&tex);
        assert_eq!(gpu.fetch_texel(0, 0, &tex), 0x3333);
        // GP0(01h) clears the cache
        gpu.gp0_write(0x0100_0000);
        gpu.finish_drawing();
        gpu.load_clut(&tex);
        assert_eq!(gpu.fetch_texel(0, 0, &tex), 0x4444);
    }

    #[test]
    fn test_gpustat_bit31_480i_alternates_per_field() {
        let mut gpu = Gpu::new();
        gpu.interlace = true;
        gpu.vres = VRes::V480;
        let mut seen = [false; 2];
        for _ in 0..(263 * 3) {
            gpu.step_scanline();
            seen[(gpu.gpustat() >> 31) as usize] = true;
        }
        assert!(seen[0] && seen[1], "bit 31 must change between fields");
    }
}

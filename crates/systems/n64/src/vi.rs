//! VI (Video Interface) - Display controller for Nintendo 64
//!
//! The VI is responsible for:
//! - Reading the framebuffer from RDRAM
//! - Generating video output (NTSC/PAL timing)
//! - Handling display configuration (resolution, format, etc.)
//!
//! ## Memory Map
//!
//! VI registers are memory-mapped at 0x04400000-0x04400037:
//! - 0x04400000: VI_STATUS - Video control/status register
//! - 0x04400004: VI_ORIGIN - Framebuffer origin address
//! - 0x04400008: VI_WIDTH - Framebuffer line width
//! - 0x0440000C: VI_INTR - Vertical interrupt
//! - 0x04400010: VI_CURRENT - Current scanline
//! - 0x04400014: VI_BURST - Timing register
//! - 0x04400018: VI_V_SYNC - Vertical sync
//! - 0x0440001C: VI_H_SYNC - Horizontal sync
//! - 0x04400020: VI_LEAP - Horizontal sync leap
//! - 0x04400024: VI_H_START - Horizontal video start
//! - 0x04400028: VI_V_START - Vertical video start
//! - 0x0440002C: VI_V_BURST - Vertical burst start/end
//! - 0x04400030: VI_X_SCALE - Horizontal scale
//! - 0x04400034: VI_Y_SCALE - Vertical scale

use crate::memory::Rdram;
use serde::{Deserialize, Serialize};

/// VI register offsets (relative to 0x04400000)
const VI_STATUS: u32 = 0x00;
const VI_ORIGIN: u32 = 0x04;
const VI_WIDTH: u32 = 0x08;
const VI_INTR: u32 = 0x0C;
const VI_CURRENT: u32 = 0x10;
const VI_BURST: u32 = 0x14;
const VI_V_SYNC: u32 = 0x18;
const VI_H_SYNC: u32 = 0x1C;
const VI_LEAP: u32 = 0x20;
const VI_H_START: u32 = 0x24;
const VI_V_START: u32 = 0x28;
const VI_V_BURST: u32 = 0x2C;
const VI_X_SCALE: u32 = 0x30;
const VI_Y_SCALE: u32 = 0x34;

/// VI_STATUS register bits
#[allow(dead_code)]
const VI_STATUS_TYPE_16: u32 = 0x02; // 16-bit color mode
#[allow(dead_code)]
const VI_STATUS_TYPE_32: u32 = 0x03; // 32-bit color mode
#[allow(dead_code)]
const VI_STATUS_GAMMA_DITHER: u32 = 0x04;
#[allow(dead_code)]
const VI_STATUS_GAMMA: u32 = 0x08;
#[allow(dead_code)]
const VI_STATUS_DIVOT: u32 = 0x10;
#[allow(dead_code)]
const VI_STATUS_SERRATE: u32 = 0x40;
#[allow(dead_code)]
const VI_STATUS_AA_MODE_SHIFT: u32 = 8;

/// Inspector snapshot of all VI register values.
#[derive(Debug, Clone)]
pub struct ViInspectorData {
    pub status: u32,
    pub origin: u32,
    pub width: u32,
    pub intr: u32,
    pub current: u32,
    pub v_sync: u32,
    pub h_sync: u32,
    pub h_start: u32,
    pub v_start: u32,
    pub x_scale: u32,
    pub y_scale: u32,
    pub display_width: u32,
    pub display_height: u32,
    pub color_depth: u32,
    pub display_enabled: bool,
    pub video_standard: String,
}

/// Video Interface controller
#[derive(Clone, Serialize, Deserialize)]
pub struct VideoInterface {
    /// VI registers
    status: u32,
    origin: u32,  // Framebuffer address in RDRAM
    width: u32,   // Width in pixels
    intr: u32,    // Vertical interrupt scanline
    current: u32, // Current scanline
    burst: u32,
    v_sync: u32, // Vertical sync period
    h_sync: u32, // Horizontal sync period
    leap: u32,
    h_start: u32, // Horizontal display start/end
    v_start: u32, // Vertical display start/end
    v_burst: u32,
    x_scale: u32, // Horizontal scale factor
    y_scale: u32, // Vertical scale factor
    /// Current line within the field and the field (0/1) for interlace.
    vcounter: u32,
    field: u32,
    /// Output picture (persistent so interlaced fields combine).
    #[serde(with = "emu_core::serde_state::blob")]
    screen: Vec<u32>,
    /// What this field shows on each line of `screen`, if that is not in
    /// there yet. Empty between fields.
    #[serde(skip)]
    lines: Vec<Option<Line>>,
}

/// An output line that shows a line of the picture in RDRAM.
#[derive(Clone, Copy, PartialEq, Eq)]
struct Line {
    /// The pixels `left..right` show it, the others are black.
    left: usize,
    right: usize,
    /// Position of the first one in the source (22.10 fixed point), and the
    /// distance between two.
    x0: u32,
    step: u32,
    bytes_per_pixel: u32,
    /// Number of the source in [`Rdram::read_later`], from the first pixel
    /// to the last.
    source: usize,
}

/// Width of the output picture in half-pixels.
pub const SCREEN_W: usize = 640;

/// The output picture: the area that a television shows (values as in ares
/// and parallel-RDP).
struct Area {
    /// Half-pixel and half-line where it starts
    left: i32,
    top: i32,
    /// Height in half-lines
    lines: usize,
}

const NTSC_AREA: Area = Area {
    left: 108,
    top: 34,
    lines: 480,
};
const PAL_AREA: Area = Area {
    left: 128,
    top: 44,
    lines: 576,
};

impl VideoInterface {
    /// Whether the parts of a loaded state fit together.
    pub fn is_consistent(&self) -> bool {
        let mut areas = [NTSC_AREA, PAL_AREA].into_iter();
        areas.any(|area| self.screen.len() == SCREEN_W * area.lines)
    }

    /// Create a new Video Interface with NTSC defaults
    pub fn new() -> Self {
        Self {
            status: 0,
            origin: 0,
            width: 320,
            intr: 0x200, // Default to scanline 256 (0x200 >> 1 = 0x100 = 256) for NTSC vblank
            current: 0,
            burst: 0x03E52239, // NTSC burst
            v_sync: 0x020D,    // NTSC vertical sync (525 lines)
            h_sync: 0x0C15,    // NTSC horizontal sync
            leap: 0x0C150C15,
            h_start: 0x006C02EC, // NTSC horizontal start/end
            v_start: 0x00230203, // NTSC vertical start/end (35-515, height=240)
            v_burst: 0x000E0204,
            x_scale: 0x0200, // 1:1 scale
            y_scale: 0x0400, // 1:1 scale
            vcounter: 0,
            field: 0,
            screen: vec![0xFF00_0000; SCREEN_W * NTSC_AREA.lines],
            lines: Vec::new(),
        }
    }

    /// Reset to initial state
    #[allow(dead_code)] // Reserved for future use
    pub fn reset(&mut self) {
        *self = Self::new();
    }

    /// Read from VI register
    pub fn read_register(&self, offset: u32) -> u32 {
        match offset {
            VI_STATUS => self.status,
            VI_ORIGIN => self.origin,
            VI_WIDTH => self.width,
            VI_INTR => self.intr,
            VI_CURRENT => self.current,
            VI_BURST => self.burst,
            VI_V_SYNC => self.v_sync,
            VI_H_SYNC => self.h_sync,
            VI_LEAP => self.leap,
            VI_H_START => self.h_start,
            VI_V_START => self.v_start,
            VI_V_BURST => self.v_burst,
            VI_X_SCALE => self.x_scale,
            VI_Y_SCALE => self.y_scale,
            _ => 0,
        }
    }

    /// Write to VI register
    pub fn write_register(&mut self, offset: u32, value: u32) {
        use emu_core::logging::{log, LogCategory, LogLevel};

        // Log significant VI register writes
        if offset == VI_STATUS || offset == VI_ORIGIN || offset == VI_INTR {
            log(LogCategory::PPU, LogLevel::Info, || {
                format!("VI: Write to offset 0x{:02X} = 0x{:08X}", offset, value)
            });
        }

        match offset {
            VI_STATUS => self.status = value,
            VI_ORIGIN => {
                self.origin = value & 0x00FFFFFF; // 24-bit address
            }
            VI_WIDTH => self.width = value & 0xFFF,
            VI_INTR => {
                self.intr = value & 0x3FF;
                log(LogCategory::PPU, LogLevel::Info, || {
                    format!(
                        "VI: VI_INTR set to 0x{:03X} (scanline {})",
                        self.intr,
                        self.intr >> 1
                    )
                });
            }
            // Acknowledges the interrupt, in the bus. The line stays the same.
            VI_CURRENT => {}
            VI_BURST => self.burst = value,
            VI_V_SYNC => self.v_sync = value & 0x3FF,
            VI_H_SYNC => self.h_sync = value & 0xFFF,
            VI_LEAP => self.leap = value,
            VI_H_START => self.h_start = value,
            VI_V_START => self.v_start = value,
            VI_V_BURST => self.v_burst = value,
            VI_X_SCALE => self.x_scale = value & 0xFFF,
            VI_Y_SCALE => self.y_scale = value & 0xFFF,
            _ => {}
        }
    }

    /// Lines per field from VI_V_SYNC (half-lines per frame + 1, halved).
    pub fn lines_per_field(&self) -> u32 {
        if self.v_sync < 2 {
            263
        } else {
            (self.v_sync >> 1) + 1
        }
    }

    /// Whether the game chose the timing of PAL televisions: 50 fields of
    /// 312.5 lines per second instead of 60 fields of 262.5 lines.
    pub fn is_pal(&self) -> bool {
        // Half-lines per frame: 525 and 625, give or take a few
        self.v_sync > 550
    }

    fn area(&self) -> Area {
        if self.is_pal() {
            PAL_AREA
        } else {
            NTSC_AREA
        }
    }

    /// Give the output picture its size. It becomes black if that changes.
    fn fit_screen(&mut self) {
        let lines = self.area().lines;
        if self.screen.len() != SCREEN_W * lines {
            self.screen = vec![0xFF00_0000; SCREEN_W * lines];
            self.lines.clear();
        }
        self.lines.resize(lines, None);
    }

    /// True when VI_V_SYNC selects interlaced output (even half-line count).
    pub fn is_interlaced(&self) -> bool {
        self.v_sync & 1 == 0
    }

    /// Advance to line `scanline` of the current field. Returns true when
    /// the VI interrupt (VI_INTR compare) fires on this line. Follows the
    /// half-line compare rules of the hardware (see ares `VI::main`).
    pub fn update_scanline(&mut self, scanline: u32) -> bool {
        if scanline == 0 && self.vcounter != 0 {
            // New field.
            if self.is_interlaced() {
                self.field ^= 1;
            } else {
                self.field = 0;
            }
        }
        self.vcounter = scanline;
        self.current = (scanline << 1) | self.field;
        let intr = self.intr;
        if !self.is_interlaced() {
            return scanline == intr >> 1;
        }
        if intr & 1 != 0 {
            return scanline == intr >> 1;
        }
        let half = (scanline << 1) | self.field;
        (self.field == 0 && half == intr)
            || (self.field == 1 && half + 1 == intr)
            || (self.field == 0 && half == self.v_sync && intr == 0)
    }

    /// Scan out line `scanline` of the current field, with the registers and
    /// the memory as they are now. The hardware reads the picture line by
    /// line too, so software may draw the next picture into the same buffer
    /// during vertical blank.
    pub fn scan_out(&mut self, scanline: u32, rdram: &mut Rdram) {
        let area = self.area();
        let row = scanline as i32 * 2 - area.top;
        if (0..area.lines as i32).contains(&row) {
            self.scan_rows(row as usize..row as usize + 2, rdram);
        }
    }

    /// The picture at the end of a field of `scanlines` lines. A field too
    /// short for the whole picture shows the rest as it is now.
    pub fn finish_field(&mut self, scanlines: u32, rdram: &mut Rdram) -> emu_core::types::Frame {
        let area = self.area();
        let row = (scanlines as i32 * 2 - area.top).max(0) as usize;
        if row < area.lines {
            self.scan_rows(row..area.lines, rdram);
        }
        self.fit_screen();
        self.read_lines(rdram);
        let mut frame = emu_core::types::Frame::new(SCREEN_W as u32, area.lines as u32);
        frame.pixels.copy_from_slice(&self.screen);
        frame
    }

    /// Scan out `rows` of the output picture, honouring H/V
    /// start/end, X/Y scale and subpixel offsets and interlaced fields
    /// (port of the ares software VI, without the VI filters). This only
    /// notes what the lines show: see [`Self::read_lines`].
    ///
    /// TODO: VI anti-aliasing / divot / dither filter and gamma (VI_STATUS
    /// bits 2..9) are not applied. The AA filter needs the coverage bits,
    /// which live in the RDP (`rdp::HiddenRam`) and are written by the RDP
    /// workers: `Rdram::read_later` would have to look after them too.
    fn scan_rows(&mut self, rows: std::ops::Range<usize>, rdram: &mut Rdram) {
        self.fit_screen();
        let area = self.area();
        let depth = self.status & 3;
        if depth < 2 {
            rows.for_each(|row| self.blank(row));
            return;
        }
        let hscan_stop = area.left + SCREEN_W as i32;
        let vscan_stop = area.top + area.lines as i32;
        let serrate = self.status & 0x40 != 0;
        let vstart = ((self.v_start >> 16) & 0x3FF) as i32;
        let vend = (self.v_start & 0x3FF) as i32;
        let hstart = ((self.h_start >> 16) & 0x3FF) as i32;
        let hend = (self.h_start & 0x3FF) as i32;
        let dy0 = vstart.max(area.top);
        let dy1 = if vend < vstart { vscan_stop } else { vend }.min(vscan_stop);
        let mut dx0 = hstart.max(area.left);
        let mut dx1 = hend.min(hscan_stop);
        // Undocumented guard band (matches parallel-RDP and ares).
        if dx0 >= area.left {
            dx0 += 8;
        }
        if dx1 < hscan_stop {
            dx1 -= 7;
        }
        let xscale = self.x_scale & 0xFFF;
        let xsub = (self.x_scale >> 16) & 0xFFF;
        let yscale = self.y_scale & 0xFFF;
        let ysub = (self.y_scale >> 16) & 0xFFF;
        let pitch = self.width & 0xFFF;
        let bpp = if depth == 2 { 2 } else { 4 };
        let origin = self.origin & 0x00FF_FFFF;
        let left = ((dx0 - area.left) as usize).min(SCREEN_W);
        let right = (dx1 - area.left).max(left as i32) as usize;
        let x0 = xsub.wrapping_add(xscale.wrapping_mul((dx0 - hstart).max(0) as u32));
        // The address of the line before this one, and what shows it.
        let mut previous: Option<(u32, Line)> = None;
        for row in rows {
            let dy = row as i32 + area.top;
            if serrate && (dy & 1) != (self.field ^ 1) as i32 {
                continue;
            }
            // Lines outside the active window are black.
            if dy < dy0 || dy >= dy1 || left == right {
                self.blank(row);
                continue;
            }
            let y = ysub.wrapping_add(yscale.wrapping_mul((dy - vstart) as u32));
            let line_addr = origin.wrapping_add((y >> 11) * pitch * bpp);
            if let Some((_, line)) = previous.filter(|&(addr, _)| addr == line_addr) {
                self.lines[row] = Some(line);
                continue;
            }
            let address = |x: u32| line_addr.wrapping_add((x >> 10) * bpp);
            let last_x = x0.wrapping_add(xscale.wrapping_mul((right - left) as u32 - 1));
            let first = address(x0);
            let source = (address(last_x) + bpp)
                .checked_sub(first)
                .filter(|&len| len <= (4 * SCREEN_W as u32 + 1) * bpp)
                .and_then(|len| rdram.read_later(first as usize, len as usize));
            if let Some(source) = source {
                let line = Line {
                    left,
                    right,
                    x0,
                    step: xscale,
                    bytes_per_pixel: bpp,
                    source,
                };
                self.lines[row] = Some(line);
                previous = Some((line_addr, line));
            } else {
                // Some of it is not in RDRAM: that part is black.
                self.blank(row);
                let ram = rdram.all();
                for (n, out) in (0..).zip(&mut self.screen[row * SCREEN_W..][left..right]) {
                    let at = address(x0.wrapping_add(xscale.wrapping_mul(n))) as usize;
                    if let Some(pixel) = ram.get(at..at + bpp as usize) {
                        *out = match bpp {
                            2 => color::<2>(pixel),
                            _ => color::<4>(pixel),
                        };
                    }
                }
            }
        }
    }

    /// Show nothing on an output line.
    fn blank(&mut self, row: usize) {
        self.lines[row] = None;
        self.screen[row * SCREEN_W..][..SCREEN_W].fill(0xFF00_0000);
    }

    /// Draw the lines noted in this field. Waiting for the RDP to finish them
    /// takes less time now than when they were scanned out.
    fn read_lines(&mut self, rdram: &mut Rdram) {
        let mut previous: Option<(usize, Line)> = None;
        let mut colors = [0; 4 * SCREEN_W + 1];
        for (row, line) in self.lines.iter_mut().enumerate() {
            let Some(line) = line.take() else {
                continue;
            };
            let start = row * SCREEN_W;
            match previous {
                Some((from, same)) if same == line => {
                    self.screen.copy_within(from..from + SCREEN_W, start);
                }
                _ => {
                    let out = &mut self.screen[start..start + SCREEN_W];
                    let pixels = rdram.later(line.source);
                    match line.bytes_per_pixel {
                        2 => line.draw::<2>(out, pixels, &mut colors),
                        _ => line.draw::<4>(out, pixels, &mut colors),
                    }
                }
            }
            previous = Some((start, line));
        }
        rdram.forget_later();
    }

    /// Get the framebuffer origin address
    #[allow(dead_code)]
    pub fn get_framebuffer_origin(&self) -> u32 {
        self.origin
    }

    /// Get the framebuffer width
    #[allow(dead_code)]
    pub fn get_width(&self) -> u32 {
        self.width
    }

    /// Get the display height calculated from VI_V_START register
    /// VI_V_START contains start in upper 10 bits and end in lower 10 bits
    pub fn get_display_height(&self) -> u32 {
        let v_start = (self.v_start >> 16) & 0x3FF;
        let v_end = self.v_start & 0x3FF;
        if v_end > v_start {
            (v_end - v_start) / 2 // Divide by 2 for interlaced
        } else {
            240 // Default NTSC height
        }
    }

    /// Get display width calculated from VI_H_START register.
    /// VI_H_START bits [25:16] = h_start, bits [9:0] = h_end (half-pixel units).
    pub fn get_display_width(&self) -> u32 {
        let h_start = (self.h_start >> 16) & 0x3FF;
        let h_end = self.h_start & 0x3FF;
        if h_end > h_start {
            (h_end - h_start) / 2 // Half-pixel units → pixels
        } else {
            320 // Default NTSC width
        }
    }

    /// Check if display is enabled
    pub fn is_enabled(&self) -> bool {
        self.status & 0x03 != 0
    }

    /// Get color depth from status register
    /// 0 = blank, 2 = 16-bit (RGBA5551), 3 = 32-bit (RGBA8888)
    pub fn get_color_depth(&self) -> u32 {
        self.status & 0x03
    }

    /// Collect a complete inspector snapshot for the N64 VI inspector tab.
    pub fn inspector_data(&self) -> ViInspectorData {
        // Determine video standard from VI_V_SYNC value.
        // NTSC: 525 lines (VI_V_SYNC = 0x020D), PAL: 625 lines (VI_V_SYNC = 0x0271).
        let video_standard = match self.v_sync {
            0x020D => "NTSC",
            0x0271 => "PAL",
            _ => "Unknown",
        }
        .to_string();

        ViInspectorData {
            status: self.status,
            origin: self.origin,
            width: self.width,
            intr: self.intr,
            current: self.current,
            v_sync: self.v_sync,
            h_sync: self.h_sync,
            h_start: self.h_start,
            v_start: self.v_start,
            x_scale: self.x_scale,
            y_scale: self.y_scale,
            display_width: self.get_display_width(),
            display_height: self.get_display_height(),
            color_depth: self.get_color_depth(),
            display_enabled: self.is_enabled(),
            video_standard,
        }
    }
}

impl Default for VideoInterface {
    fn default() -> Self {
        Self::new()
    }
}

/// Color of a pixel in RDRAM, 5-5-5-1 or 8-8-8-8 bits.
fn color<const BYTES: usize>(pixel: &[u8]) -> u32 {
    0xFF00_0000
        | if BYTES == 2 {
            let p = u32::from(u16::from_be_bytes([pixel[0], pixel[1]]));
            let (r, g, b) = (p >> 11 & 0x1F, p >> 6 & 0x1F, p >> 1 & 0x1F);
            (r << 3 | r >> 2) << 16 | (g << 3 | g >> 2) << 8 | (b << 3 | b >> 2)
        } else {
            u32::from(pixel[0]) << 16 | u32::from(pixel[1]) << 8 | u32::from(pixel[2])
        }
}

/// Colours of the pixels of a line, in memory's order. A step to the next
/// place of the output is less than 4 pixels.
type Colors = [u32; 4 * SCREEN_W + 1];

impl Line {
    /// Draw the line from its `pixels`, with `BYTES` each. `colors` is only
    /// space to work in.
    fn draw<const BYTES: usize>(&self, out: &mut [u32], pixels: &[u8], colors: &mut Colors) {
        out[..self.left].fill(0xFF00_0000);
        out[self.right..].fill(0xFF00_0000);
        let mut out = &mut out[self.left..self.right];
        // Pixels mostly fill more than one place of the output: convert them
        // only once.
        for (color_of, pixel) in colors.iter_mut().zip(pixels.as_chunks::<BYTES>().0) {
            *color_of = color::<BYTES>(pixel);
        }
        let mut colors = &colors[..];
        let mut x = self.x0 & 0x3FF;
        // The usual one: every pixel twice, but for the first one maybe
        if self.step == 0x200 && x & 0x1FF == 0 {
            if x != 0 && !out.is_empty() {
                out[0] = colors[0];
                (out, colors) = (&mut out[1..], &colors[1..]);
            }
            let last = out.len() / 2;
            let (pairs, rest) = out.as_chunks_mut();
            for (pair, &color) in pairs.iter_mut().zip(colors) {
                *pair = [color; 2];
            }
            rest.fill(colors[last]);
            return;
        }
        for out in out {
            *out = colors[(x >> 10) as usize];
            x += self.step;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_vi_creation() {
        let vi = VideoInterface::new();
        assert_eq!(vi.width, 320);
        assert_eq!(vi.origin, 0);
    }

    #[test]
    fn test_vi_reset() {
        let mut vi = VideoInterface::new();
        vi.write_register(VI_ORIGIN, 0x00100000);
        vi.write_register(VI_WIDTH, 640);

        vi.reset();

        assert_eq!(vi.origin, 0);
        assert_eq!(vi.width, 320);
    }

    #[test]
    fn test_vi_origin_register() {
        let mut vi = VideoInterface::new();
        vi.write_register(VI_ORIGIN, 0x00100000);
        assert_eq!(vi.read_register(VI_ORIGIN), 0x00100000);
        assert_eq!(vi.get_framebuffer_origin(), 0x00100000);
    }

    #[test]
    fn test_vi_width_register() {
        let mut vi = VideoInterface::new();
        vi.write_register(VI_WIDTH, 640);
        assert_eq!(vi.read_register(VI_WIDTH), 640);
        assert_eq!(vi.get_width(), 640);
    }

    #[test]
    fn test_vi_current_register() {
        let mut vi = VideoInterface::new();
        vi.update_scanline(100);
        // VI_CURRENT reports half-lines (scanline * 2)
        assert_eq!(vi.read_register(VI_CURRENT), 200);

        // A write acknowledges the interrupt only. Libdragon waits for the line
        // of the interrupt, whose handler has written here in the meantime.
        vi.write_register(VI_CURRENT, 0);
        assert_eq!(vi.read_register(VI_CURRENT), 200);
    }

    #[test]
    fn test_vi_status_register() {
        let mut vi = VideoInterface::new();
        assert!(!vi.is_enabled());

        vi.write_register(VI_STATUS, VI_STATUS_TYPE_16);
        assert!(vi.is_enabled());
        assert_eq!(vi.get_color_depth(), 2);

        vi.write_register(VI_STATUS, VI_STATUS_TYPE_32);
        assert_eq!(vi.get_color_depth(), 3);
    }

    #[test]
    fn test_vi_scale_registers() {
        let mut vi = VideoInterface::new();

        vi.write_register(VI_X_SCALE, 0x0400);
        vi.write_register(VI_Y_SCALE, 0x0800);

        assert_eq!(vi.read_register(VI_X_SCALE), 0x0400);
        assert_eq!(vi.read_register(VI_Y_SCALE), 0x0800);
    }

    #[test]
    fn test_vi_sync_registers() {
        let mut vi = VideoInterface::new();

        // Test default NTSC values
        assert_eq!(vi.read_register(VI_V_SYNC), 0x020D);
        assert_eq!(vi.read_register(VI_H_SYNC), 0x0C15);

        // Test writing new values (PAL mode)
        vi.write_register(VI_V_SYNC, 0x0271);
        assert_eq!(vi.read_register(VI_V_SYNC), 0x0271);
    }

    #[test]
    fn test_vi_interrupt_generation() {
        let mut vi = VideoInterface::new();

        // Set interrupt line to scanline 100 (stored as 200 in VI_INTR)
        vi.write_register(VI_INTR, 200);

        // Update to different scanline - no interrupt
        assert!(!vi.update_scanline(50));

        // Update to matching scanline - interrupt triggered
        assert!(vi.update_scanline(100));

        // Update past the interrupt line - no interrupt
        assert!(!vi.update_scanline(150));
    }

    #[test]
    fn test_vi_intr_register() {
        let mut vi = VideoInterface::new();

        // VI_INTR stores the scanline * 2
        vi.write_register(VI_INTR, 0x200); // Scanline 256
        assert_eq!(vi.read_register(VI_INTR), 0x200);

        // Verify masking (10 bits)
        vi.write_register(VI_INTR, 0xFFFFFFFF);
        assert_eq!(vi.read_register(VI_INTR), 0x3FF);
    }

    #[test]
    fn test_vi_display_width_ntsc() {
        let vi = VideoInterface::new();
        // NTSC default: h_start = 0x006C02EC → start=0x6C=108, end=0x2EC=748
        // width = (748 - 108) / 2 = 320
        assert_eq!(vi.get_display_width(), 320);
    }

    #[test]
    fn test_vi_display_width_custom() {
        let mut vi = VideoInterface::new();
        // Set h_start: start=0x80 (128), end=0x380 (896) → (896-128)/2 = 384
        vi.write_register(VI_H_START, (0x080u32 << 16) | 0x380);
        assert_eq!(vi.get_display_width(), 384);
    }

    #[test]
    fn test_vi_display_width_fallback() {
        let mut vi = VideoInterface::new();
        // Set h_end <= h_start to trigger fallback
        vi.write_register(VI_H_START, (0x300u32 << 16) | 0x100);
        assert_eq!(vi.get_display_width(), 320);
    }

    #[test]
    fn test_vi_inspector_data_video_standard() {
        let mut vi = VideoInterface::new();

        // NTSC default (v_sync = 0x020D)
        let data = vi.inspector_data();
        assert_eq!(data.video_standard, "NTSC");

        // PAL (v_sync = 0x0271)
        vi.write_register(VI_V_SYNC, 0x0271);
        let data = vi.inspector_data();
        assert_eq!(data.video_standard, "PAL");

        // Unknown value
        vi.write_register(VI_V_SYNC, 0x01FF);
        let data = vi.inspector_data();
        assert_eq!(data.video_standard, "Unknown");
    }

    #[test]
    fn test_vi_inspector_data_display_width() {
        let vi = VideoInterface::new();
        let data = vi.inspector_data();
        // With NTSC defaults, display_width should be 320 (from H_START)
        assert_eq!(data.display_width, 320);
        // framebuffer width (VI_WIDTH) is also 320
        assert_eq!(data.width, 320);
    }

    /// A picture of 320 pixels per line is shown at twice its size: every
    /// picture line on two output lines, and nothing outside the active window.
    #[test]
    fn scaled_picture() {
        for (bytes, v_sync, area) in [
            (2usize, 525, NTSC_AREA),
            (4, 525, NTSC_AREA),
            (2, 625, PAL_AREA),
        ] {
            let mut rdram = Rdram::alone(0x10_0000);
            for y in 0..area.lines / 2 {
                for x in 0..320usize {
                    let a = 0x1000 + (y * 320 + x) * bytes;
                    let (r, g) = ((x & 31) as u32, (y & 31) as u32);
                    if bytes == 2 {
                        rdram.write_u16(a, (r << 11 | g << 6) as u16);
                    } else {
                        rdram.write_u32(a, r << 27 | g << 19);
                    }
                }
            }
            let mut vi = VideoInterface::new();
            vi.write_register(VI_STATUS, if bytes == 2 { 2 } else { 3 });
            vi.write_register(VI_ORIGIN, 0x1000);
            vi.write_register(VI_WIDTH, 320);
            vi.write_register(VI_V_SYNC, v_sync);
            let (left, top) = (area.left as u32, area.top as u32);
            let (right, bottom) = (left + SCREEN_W as u32, top + area.lines as u32);
            vi.write_register(VI_H_START, left << 16 | right);
            vi.write_register(VI_V_START, top << 16 | bottom);
            vi.write_register(VI_X_SCALE, 0x200);
            vi.write_register(VI_Y_SCALE, 0x400);
            let frame = vi.finish_field(0, &mut rdram);
            assert_eq!(frame.height as usize, area.lines);
            for (i, &px) in frame.pixels.iter().enumerate() {
                let (x, y) = (i % SCREEN_W, i / SCREEN_W);
                // The first 8 columns are blanked (guard band).
                let want = if x < 8 {
                    0
                } else {
                    let (r, g) = (((x / 2) & 31) as u32, ((y / 2) & 31) as u32);
                    let wide = |c: u32| if bytes == 2 { c << 3 | c >> 2 } else { c << 3 };
                    wide(r) << 16 | wide(g) << 8
                };
                assert_eq!(px, 0xFF00_0000 | want, "{bytes} bytes, {x},{y}");
            }
        }
    }

    /// The picture gets the size of the television the game sets up, also in
    /// a state saved when there was only one size.
    #[test]
    fn picture_size_follows_the_timing() {
        let mut rdram = Rdram::alone(0x1000);
        let mut vi = VideoInterface::new();
        let mut size = |vi: &mut VideoInterface, v_sync| {
            vi.write_register(VI_V_SYNC, v_sync);
            assert!(vi.is_consistent());
            vi.finish_field(vi.lines_per_field(), &mut rdram).height
        };
        // With and without interlacing
        for (v_sync, height) in [(525, 480), (624, 576), (625, 576), (524, 480)] {
            assert_eq!(size(&mut vi, v_sync), height, "{v_sync}");
        }
    }

    /// Lines already scanned out keep their picture when software draws into
    /// the same buffer during vertical blank; the next field shows it.
    #[test]
    fn drawing_in_vertical_blank() {
        let mut rdram = Rdram::alone(0x10_0000);
        let mut vi = VideoInterface::new();
        vi.write_register(VI_STATUS, 2);
        vi.write_register(VI_WIDTH, 320);
        vi.write_register(VI_H_START, 108 << 16 | 748);
        vi.write_register(VI_V_START, 34 << 16 | 514);
        vi.write_register(VI_X_SCALE, 0x200);
        vi.write_register(VI_Y_SCALE, 0x400);
        let mut shown = Vec::new();
        for _ in 0..2 {
            for line in 0..263 {
                vi.update_scanline(line);
                vi.scan_out(line, &mut rdram);
                if line == 257 {
                    rdram.write_u16(2 * (100 * 320 + 100), 0xF801);
                }
            }
            shown.push(vi.finish_field(263, &mut rdram).pixels[200 * SCREEN_W + 200]);
        }
        assert_eq!(shown, [0xFF00_0000, 0xFFFF_0000]);
    }
}

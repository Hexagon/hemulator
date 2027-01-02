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

mod filter;

use crate::memory::Rdram;
use crate::rdp::{NoPicture, PictureSource};
use filter::{Look, Noise, Pixels, MARGIN};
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

/// VI_STATUS register bits ([`Look`] has those for the picture)
const VI_STATUS_SERRATE: u32 = 0x40;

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
    #[serde(skip)]
    noted: Noted,
    #[serde(skip)]
    workspace: Workspace,
    /// Fields shown so far, for the noise.
    #[serde(default)]
    fields: u32,
    /// Whether the picture goes through the filters. It is a choice of the
    /// user and not a part of the machine, so a saved state leaves it alone.
    #[serde(skip, default = "on")]
    pub filters: bool,
    /// Whether the filters may add noise, which is another one in each field.
    /// Also a choice of the user.
    #[serde(skip, default = "on")]
    pub noise: bool,
}

/// A line of the picture in RDRAM, or nothing if it is not needed or not in
/// RDRAM.
#[derive(Clone, Copy, PartialEq, Eq, Default)]
struct Source {
    /// Number in [`Rdram::read_later`]
    number: Option<usize>,
    /// Pixels before the first one that is in RDRAM
    missing: usize,
}

/// Where the numbers of [`Source`] lead to: pixels and their 9th bits
trait Memory {
    fn line(&self, number: usize) -> (&[u8], &[u8]);
}

impl Memory for Rdram {
    fn line(&self, number: usize) -> (&[u8], &[u8]) {
        self.later(number)
    }
}

/// An output line that shows something.
#[derive(Clone, Copy, PartialEq, Eq)]
struct Line {
    look: Look,
    /// The places `left..right` show it, the others are black.
    left: usize,
    right: usize,
    /// Position of the first one in the source lines (22.10 fixed point),
    /// and the distance between two.
    x: u32,
    step: u32,
    /// The line above the one to show, that line and the two below
    sources: [Source; 4],
    /// Pixels in each of them
    len: usize,
    /// How much of the second line to mix in, in 1/32
    part: u8,
    /// This shows the same line as the one before, and the next one shows
    /// another (see [`Pixels::filter`]).
    is_repeated: bool,
    noise: Noise,
}

/// Lines of the picture in RDRAM that have been noted.
#[derive(Clone, Default)]
struct Noted {
    /// Address, length and number of the last ones
    last: [Option<(usize, usize, usize)>; 4],
    next: usize,
}

impl Noted {
    /// The number of a line in [`Rdram::read_later`]. Output lines need the
    /// same ones: it is noted only once as long as it does not change.
    fn number(&mut self, start: usize, len: usize, rdram: &mut Rdram) -> Option<usize> {
        for &(at, length, number) in self.last.iter().flatten() {
            if (at, length) == (start, len) && rdram.is_unchanged(number) {
                return Some(number);
            }
        }
        let number = rdram.read_later(start, len)?;
        self.last[self.next] = Some((start, len, number));
        self.next = (self.next + 1) % self.last.len();
        Some(number)
    }
}

/// Which line has been read, how, and how many pixels
type Read = (Source, Look, usize);

/// Each pixel `times` times in both directions
fn enlarged(frame: emu_core::types::Frame, times: usize) -> emu_core::types::Frame {
    if times <= 1 {
        return frame;
    }
    let times_32 = times as u32;
    let mut large = emu_core::types::Frame::new(frame.width * times_32, frame.height * times_32);
    let width = frame.width as usize;
    let lines = large.pixels.chunks_exact_mut(width * times * times);
    for (line, block) in frame.pixels.chunks_exact(width).zip(lines) {
        let (first, others) = block.split_at_mut(width * times);
        for (pixel, out) in line.iter().zip(first.chunks_exact_mut(times)) {
            out.fill(*pixel);
        }
        for other in others.chunks_exact_mut(width * times) {
            other.copy_from_slice(first);
        }
    }
    large
}

/// Threads for the filters of a sharp picture
const THREADS: usize = 4;

/// A line of a sharp picture as in RDRAM: its first pixel, the number of them, and those with
/// their 9th bits
#[derive(Default)]
struct SharpLine {
    first: usize,
    len: usize,
    bytes: Vec<u8>,
    hidden: Vec<u8>,
}

/// The lines that are in use
struct SharpLines<'a> {
    pixels: &'a [[u8; 4]],
    pixel_bytes: usize,
    lines: [SharpLine; 8],
    next: usize,
}

impl<'a> SharpLines<'a> {
    fn new(pixels: &'a [[u8; 4]], pixel_bytes: usize) -> Self {
        Self {
            pixels,
            pixel_bytes,
            lines: Default::default(),
            next: 0,
        }
    }

    /// The number is the first pixel, so a line that is used again has the same.
    fn number(&mut self, first: usize, len: usize) -> usize {
        if !(self.lines.iter()).any(|line| (line.first, line.len) == (first, len)) {
            let line = &mut self.lines[self.next];
            (line.first, line.len) = (first, len);
            let pixels = &self.pixels[first..first + len];
            line.bytes.clear();
            line.hidden.clear();
            if self.pixel_bytes == 2 {
                line.bytes.extend(pixels.iter().flat_map(|p| [p[1], p[0]]));
                line.hidden.extend(pixels.iter().map(|p| p[2]));
            } else {
                let bytes = pixels.iter().flat_map(|p| [p[3], p[2], p[1], p[0]]);
                line.bytes.extend(bytes);
                line.hidden.resize(len * 2, 3);
            }
            self.next = (self.next + 1) % self.lines.len();
        }
        first
    }
}

impl Memory for SharpLines<'_> {
    fn line(&self, number: usize) -> (&[u8], &[u8]) {
        let is_it = |line: &&SharpLine| line.first == number && line.len != 0;
        let line = self.lines.iter().find(is_it);
        line.map_or((&[], &[]), |line| (&line.bytes, &line.hidden))
    }
}

/// All inputs to filtering a sharp field. Noise is different in every field.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) struct SharpKey {
    source: PictureSource,
    before: u32,
    look: Look,
    status: u32,
    pal: bool,
    h_start: u32,
    v_start: u32,
    x_scale: u32,
    y_scale: u32,
    noise_field: Option<u32>,
}

/// Space for filtering, and what it still holds from the line before.
#[derive(Clone, Default)]
pub(crate) struct Workspace {
    /// Lines as they are in memory, with how they were read
    read: [(Option<Read>, Pixels); 4],
    /// Filtered lines: the one to show and the one below, which often is the
    /// next to show
    filtered: [(Option<Around>, Pixels); 2],
    /// The one of them that was used last
    last: usize,
    mixed: Pixels,
}

fn on() -> bool {
    true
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
            noted: Noted::default(),
            workspace: Workspace::default(),
            fields: 0,
            filters: on(),
            noise: on(),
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
            VI_X_SCALE => self.x_scale = value & 0x0FFF_0FFF,
            VI_Y_SCALE => self.y_scale = value & 0x0FFF_0FFF,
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
            self.fields = self.fields.wrapping_add(1);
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
        let line = scanline as i32 - area.top / 2;
        if (0..area.lines as i32 / 2).contains(&line) {
            self.fit_screen();
            self.scan_line(line, rdram);
        }
    }

    /// The picture at the end of a field of `scanlines` lines. A field too
    /// short for the whole picture shows the rest as it is now.
    pub fn finish_field(&mut self, scanlines: u32, rdram: &mut Rdram) -> emu_core::types::Frame {
        let area = self.area();
        self.fit_screen();
        let first = (scanlines as i32 - area.top / 2).max(0);
        for line in first..area.lines as i32 / 2 {
            self.scan_line(line, rdram);
        }
        self.read_lines(rdram);
        let mut frame = emu_core::types::Frame::new(SCREEN_W as u32, area.lines as u32);
        frame.pixels.copy_from_slice(&self.screen);
        frame
    }

    /// Scan out one of the lines of a field that a television shows. It fills
    /// two lines of the output picture, or one of them when the fields are
    /// shown between each other.
    fn scan_line(&mut self, line: i32, rdram: &mut Rdram) {
        let shown = self.line(line, rdram);
        let is_woven = self.status & VI_STATUS_SERRATE != 0;
        for half in 0..2 {
            if is_woven && half == self.field as usize {
                continue;
            }
            let row = line as usize * 2 + half;
            self.lines[row] = shown;
            if shown.is_none() {
                self.screen[row * SCREEN_W..][..SCREEN_W].fill(0xFF00_0000);
            }
        }
    }

    /// What line `line` of the area shows, if anything: the registers decide
    /// (`decode_vi_registers` in parallel-rdp). This only notes it, see
    /// [`Self::read_lines`].
    fn line(&mut self, line: i32, rdram: &mut Rdram) -> Option<Line> {
        let look = Look::new(self.status, self.filters, self.noise)?;
        let area = self.area();
        let high = |register: u32, mask: u32| (register >> 16 & mask) as i32;
        let low = |register: u32, mask: u32| (register & mask) as i32;

        // Height in half-lines, counted from the area's first one
        let limit = (area.top + area.lines as i32) | 1;
        let start = high(self.v_start, 0x3FF).min(limit);
        let end = match low(self.v_start, 0x3FF) {
            // Never reached (as in ares)
            end if end < start => limit,
            end => end.min(limit),
        };
        let height = (end - start) / 2;
        let top = (start - area.top) / 2;
        let (step_y, mut y) = (low(self.y_scale, 0xFFF), high(self.y_scale, 0xFFF));
        y -= step_y * top.min(0);
        let n = line - top.max(0);
        if !(0..height).contains(&n) {
            return None;
        }
        y += step_y * n;
        // Does the line before show the same one, and the line after not?
        let is_repeated = step_y < 0x400
            && n != 0
            && y >> 10 == (y - step_y) >> 10
            && y >> 10 != (y + step_y) >> 10;

        // Width in half-pixels. The VI leaves out some at both ends if they
        // are inside the area.
        let (mut start, mut end) = (
            high(self.h_start, 0x3FF) - area.left,
            low(self.h_start, 0x3FF) - area.left,
        );
        let (step, mut x) = (low(self.x_scale, 0xFFF), high(self.x_scale, 0xFFF));
        let mut left = start + 8;
        if start < 0 {
            x -= step * start;
            (start, left) = (0, 0);
        }
        let mut right = end - 7;
        if end > SCREEN_W as i32 {
            (end, right) = (SCREEN_W as i32, SCREEN_W as i32);
        }
        if left >= right || start >= end {
            return None;
        }
        x += step * (left - start);

        // The lines to read, from `MARGIN` pixels before the first one
        let first = (x >> 10) - MARGIN as i32;
        let last = ((x + step * (right - left - 1)) >> 10) + 1 + MARGIN as i32;
        let len = (last - first + 1) as usize;
        let bytes = look.bytes_per_pixel as i32;
        let origin = (self.origin & 0xFF_FFFF) as i32 & !(bytes - 1);
        let part = if look.smooth { (y >> 5 & 31) as u8 } else { 0 };
        let around = look.looks_around();
        let is_needed = [around, true, around || part != 0, around && part != 0];
        let sources = std::array::from_fn(|i| {
            if !is_needed[i] {
                return Source::default();
            }
            let y = (y >> 10) + i as i32 - 1;
            let start = origin + (y * self.width as i32 + first) * bytes;
            let end = (start + len as i32 * bytes).min(rdram.len() as i32);
            let missing = (-start).max(0);
            let start = start + missing;
            if start >= end {
                return Source::default();
            }
            let range = (start as usize, (end - start) as usize);
            Source {
                number: self.noted.number(range.0, range.1, rdram),
                missing: (missing / bytes) as usize,
            }
        });
        Some(Line {
            look,
            left: left as usize,
            right: right as usize,
            x: (x & 0x3FF) as u32,
            step: step as u32,
            sources,
            len,
            part,
            is_repeated,
            noise: Noise {
                line: n as u32,
                field: self.fields,
                skip: (left - start) as u32,
            },
        })
    }

    /// Draw the lines noted in this field. Waiting for the RDP to finish them
    /// takes less time now than when they were scanned out.
    fn read_lines(&mut self, rdram: &mut Rdram) {
        let mut previous: Option<(usize, Line)> = None;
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
                    self.workspace.draw(&line, out, rdram);
                }
            }
            previous = Some((start, line));
        }
        self.workspace.forget();
        self.noted = Noted::default();
        rdram.forget_later();
    }

    /// The field in a higher resolution, from the picture that the graphics card has drawn.
    /// Where that is another one than in RDRAM, RDRAM is shown. Without any, it is `original`
    /// in the same size.
    pub(crate) fn sharp_field(
        &self,
        sharp: &mut crate::rdp::Sharp,
        rdram: &Rdram,
        original: emu_core::types::Frame,
    ) -> emu_core::types::Frame {
        let frame = match self.sharp_picture(sharp, rdram) {
            Ok(frame) => Some(frame),
            Err(NoPicture::Late | NoPicture::Same) => return sharp.repeat(original),
            Err(NoPicture::NotDrawn) => None,
        };
        sharp.note(frame.as_ref());
        frame.unwrap_or_else(|| enlarged(original, sharp.scale() as usize / 2))
    }

    fn sharp_picture(
        &self,
        sharp: &mut crate::rdp::Sharp,
        rdram: &Rdram,
    ) -> Result<emu_core::types::Frame, NoPicture> {
        let look = Look::new(self.status, self.filters, self.noise).ok_or(NoPicture::NotDrawn)?;
        let bytes = look.bytes_per_pixel;
        let origin = self.origin & 0x7F_FFFF & !(bytes as u32 - 1);
        let area = self.area();
        // One more at each end for the filters
        let lines = (self.y_scale & 0xFFF) * (area.lines as u32 / 2) / 1024 + 4;
        let out_scale = sharp.scale() as usize;
        let mut workspaces = std::mem::take(&mut sharp.workspaces);
        workspaces.resize_with(THREADS, Workspace::default);
        let last_key = sharp.last_key;
        let picture = match sharp.read(origin, self.width, bytes as u32, lines, rdram) {
            Ok(picture) => picture,
            Err(reason) => {
                sharp.workspaces = workspaces;
                return Err(reason);
            }
        };
        let key = SharpKey {
            source: picture.source,
            before: picture.before,
            look,
            status: self.status,
            pal: self.is_pal(),
            h_start: self.h_start,
            v_start: self.v_start,
            x_scale: self.x_scale,
            y_scale: self.y_scale,
            noise_field: look.gamma_noise.then_some(self.fields),
        };
        if last_key == Some(key) {
            sharp.workspaces = workspaces;
            return Err(NoPicture::Same);
        }
        let begin = std::time::Instant::now();
        let (width, scale) = (self.width as usize, picture.scale as usize);
        let wide = width * scale;
        let count = picture.pixels.len();

        let (columns, rows) = (SCREEN_W * out_scale / 2, area.lines / 2 * out_scale);
        let mut frame = emu_core::types::Frame::new(columns as u32, rows as u32);
        let offset = picture.before as usize;
        let offset = ((offset % width) as i32, (offset / width) as i32);
        let part = rows.div_ceil(THREADS);
        let this = self;
        let draw = |first: usize, rows: &mut [u32], workspace: &mut Workspace| {
            let mut memory = SharpLines::new(picture.pixels, bytes);
            for (row, out) in rows.chunks_mut(columns).enumerate() {
                out.fill(0xFF00_0000);
                let row = (first + row) as i32;
                let scales = (out_scale as i32, scale as i32);
                let line = this.sharp_line(look, scales, row, offset, &mut |x, y, len| {
                    let at = y * wide as i32 + x;
                    let missing = (-at).clamp(0, len as i32);
                    let first = (at + missing) as usize;
                    let len = (len - missing as usize).min(count.saturating_sub(first));
                    Source {
                        number: (len != 0).then(|| memory.number(first, len)),
                        missing: missing as usize,
                    }
                });
                if let Some(line) = line {
                    workspace.draw(&line, out, &memory);
                }
            }
            workspace.forget();
        };
        std::thread::scope(|scope| {
            let parts = frame.pixels.chunks_mut(part * columns).zip(&mut workspaces);
            for (n, (rows, workspace)) in parts.enumerate() {
                let draw = &draw;
                let mut work = move || draw(n * part, rows, workspace);
                match n + 1 {
                    THREADS => work(),
                    _ => drop(scope.spawn(work)),
                }
            }
        });
        sharp.times[2] += begin.elapsed();
        sharp.workspaces = workspaces;
        sharp.last_key = Some(key);
        Ok(frame)
    }

    /// [`Self::line`] for the lines of a higher resolution
    fn sharp_line(
        &self,
        look: Look,
        (scale, image_scale): (i32, i32),
        row: i32,
        offset: (i32, i32),
        source: &mut dyn FnMut(i32, i32, usize) -> Source,
    ) -> Option<Line> {
        let area = self.area();
        let high = |register: u32, mask: u32| (register >> 16 & mask) as i32;
        let low = |register: u32, mask: u32| (register & mask) as i32;
        let limit = (area.top + area.lines as i32) | 1;
        let start = high(self.v_start, 0x3FF).min(limit);
        let end = match low(self.v_start, 0x3FF) {
            end if end < start => limit,
            end => end.min(limit),
        };
        let height = (end - start) / 2 * scale;
        let top = (start - area.top) / 2 * scale;
        let step_y = low(self.y_scale, 0xFFF) * image_scale / scale;
        let mut y = high(self.y_scale, 0xFFF) + (offset.1 << 10);
        if self.status & VI_STATUS_SERRATE != 0 && low(self.y_scale, 0xFFF) > 0x600 {
            // All lines are shown in each field, so both start with the same one.
            y &= !0x7FF;
        }
        y *= image_scale;
        y -= step_y * top.min(0);
        let n = row - top.max(0);
        if !(0..height).contains(&n) {
            return None;
        }
        y += step_y * n;
        let half = scale / 2;
        let mut start = (high(self.h_start, 0x3FF) - area.left) * half;
        let end = (low(self.h_start, 0x3FF) - area.left) * half;
        let step = low(self.x_scale, 0xFFF) * 2 * image_scale / scale;
        let mut x = (high(self.x_scale, 0xFFF) + (offset.0 << 10)) * image_scale;
        let mut left = start + 8 * half;
        if start < 0 {
            x -= step * start;
            (start, left) = (0, 0);
        }
        let right = match end > SCREEN_W as i32 * half {
            true => SCREEN_W as i32 * half,
            false => end - 7 * half,
        };
        if left >= right {
            return None;
        }
        x += step * (left - start);
        let first = (x >> 10) - MARGIN as i32;
        let last = ((x + step * (right - left - 1)) >> 10) + 1 + MARGIN as i32;
        let len = (last - first + 1) as usize;
        let part = if look.smooth { (y >> 5 & 31) as u8 } else { 0 };
        Some(Line {
            look,
            left: left as usize,
            right: right as usize,
            x: (x & 0x3FF) as u32,
            step: step as u32,
            sources: std::array::from_fn(|i| source(first, (y >> 10) + i as i32 - 1, len)),
            len,
            part,
            is_repeated: false,
            noise: Noise {
                line: n as u32,
                field: self.fields,
                skip: 0,
            },
        })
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

/// What a filtered line depends on: the lines above, at and below it, if
/// that can be read, and how.
type Around = (Source, Source, Option<Source>, Look, usize);

impl Workspace {
    /// Draw an output line.
    fn draw(&mut self, line: &Line, out: &mut [u32], memory: &dyn Memory) {
        let [above, shown, below, last] = line.sources;
        let top = self.filter(line, [above, shown, below], false, memory);
        let bottom = (line.part != 0)
            .then(|| self.filter(line, [shown, below, last], line.is_repeated, memory));
        let mut shown = &self.filtered[top].1;
        if let Some(bottom) = bottom {
            self.mixed.mix(shown, &self.filtered[bottom].1, line.part);
            shown = &self.mixed;
        }
        out[..line.left].fill(0xFF00_0000);
        out[line.right..].fill(0xFF00_0000);
        let out = &mut out[line.left..line.right];
        let x = line.x + ((MARGIN as u32) << 10);
        shown.scale(line.look, x, line.step, out, line.noise);
    }

    /// Forget the lines, before the memory changes.
    fn forget(&mut self) {
        self.read.iter_mut().for_each(|(key, _)| *key = None);
        self.filtered.iter_mut().for_each(|(key, _)| *key = None);
    }

    /// Where the filtered pixels of the middle one of three lines are. The
    /// result of the call before stays.
    fn filter(
        &mut self,
        line: &Line,
        [above, shown, below]: [Source; 3],
        is_repeated: bool,
        memory: &dyn Memory,
    ) -> usize {
        let down = (!is_repeated).then_some(below);
        let around = Some((above, shown, down, line.look, line.len));
        if let Some(at) = self.filtered.iter().position(|(has, _)| *has == around) {
            self.last = at;
            return at;
        }
        let sources = [above, shown, below].map(|source| self.read(line, source, memory));
        let [above, shown, below] = sources.map(|at| &self.read[at].1);
        self.last ^= 1;
        let (has, pixels) = &mut self.filtered[self.last];
        *has = around;
        pixels.filter(line.look, [above, shown], down.map(|_| below));
        self.last
    }

    /// Where the pixels of a source line are. This leaves the others of the
    /// output line in place.
    fn read(&mut self, line: &Line, source: Source, memory: &dyn Memory) -> usize {
        let key = |source| Some((source, line.look, line.len));
        if let Some(at) = self.read.iter().position(|(has, _)| *has == key(source)) {
            return at;
        }
        let is_free = |(has, _): &(_, Pixels)| !line.sources.iter().any(|&s| *has == key(s));
        let at = self.read.iter().position(is_free).unwrap_or(0);
        let (bytes, hidden) = source.number.map_or((&[][..], &[][..]), |n| memory.line(n));
        self.read[at].0 = key(source);
        let pixels = &mut self.read[at].1;
        pixels.read(line.look, line.len, source.missing, bytes, hidden);
        at
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::random::{mix, Rng};
    use crate::rdp::HiddenRam;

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

        vi.write_register(VI_STATUS, 2);
        assert!(vi.is_enabled());
        assert_eq!(vi.get_color_depth(), 2);

        vi.write_register(VI_STATUS, 3);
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
            // Without mixing of neighbours
            vi.write_register(VI_STATUS, if bytes == 2 { 0x302 } else { 0x303 });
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
                // The VI leaves out columns at both ends (guard band).
                let want = if !(8..SCREEN_W - 7).contains(&x) {
                    0
                } else {
                    let (r, g) = (((x / 2) & 31) as u32, ((y / 2) & 31) as u32);
                    r << 19 | g << 11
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
        vi.write_register(VI_STATUS, 0x302);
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
        assert_eq!(shown, [0xFF00_0000, 0xFFF8_0000]);
    }

    /// Random memory and registers, with everything `VI_STATUS` can ask for.
    /// Returns the registers in the order of their addresses.
    fn random_case(rng: &mut Rng, ram: &mut Rdram) -> ([u32; 14], Vec<u8>) {
        // Few colours that lie close, and mostly covered pixels, make the
        // filters do more than noise does.
        let wide = rng.chance(50);
        for bytes in ram.all_mut().as_chunks_mut::<4>().0 {
            let word = rng.word();
            *bytes = match wide {
                true => word,
                false => word & 0x1943_1943 | 0x4210_4210 | (0xE0 * (word >> 31)),
            }
            .to_be_bytes();
        }
        let hidden: Vec<u8> = (0..ram.len() / 2)
            .map(|_| (rng.word() & 3) as u8 | (3 * u8::from(rng.chance(60))))
            .collect();
        let pal = rng.chance(30);
        let area = if pal { PAL_AREA } else { NTSC_AREA };
        let mut near = |middle: i32| match rng.below(4) {
            0 => middle,
            1 => middle + rng.below(90) as i32 - 45,
            _ => middle + rng.below(7) as i32 - 3,
        } as u32;
        let (h0, h1) = (near(area.left), near(area.left + 640));
        let (v0, v1) = (near(area.top), near(area.top + area.lines as i32));
        let scale = |rng: &mut Rng, usual: [u32; 3]| {
            let step = match rng.below(4) {
                0 => rng.below(0x1000),
                _ => rng.pick(&usual),
            };
            let any = rng.word() & 0xFFF;
            rng.pick(&[0, 0x100, 0x200, any]) << 16 | step
        };
        let mut status = rng.word() & 0x1_031C | rng.pick(&[2, 3]);
        status |= if rng.chance(25) { 0x40 } else { 0 };
        let width = rng.pick(&[320, 640, 100, 321]);
        let (scale_x, mut scale_y) = (
            scale(rng, [0x200, 0x400, 0x1F3]),
            scale(rng, [0x400, 0x800, 0x380]),
        );
        // What is after the end of RDRAM is not the same there.
        while 320 * (scale_y & 0xFFF) / 1024 * width * 4 > 0xA_0000 {
            scale_y -= 0x80;
        }
        let registers = [
            status,
            0x4_0000 + 2 * rng.below(0x800),
            width,
            0,
            rng.below(2),
            0,
            if pal { 625 } else { 525 },
            0,
            0,
            h0 << 16 | h1,
            v0 << 16 | v1,
            0,
            scale_x,
            scale_y,
        ];
        (registers, hidden)
    }

    /// The pictures of random memory and registers are those of parallel-rdp:
    /// the hashes are of pictures that were compared with its own.
    #[test]
    fn same_as_parallel_rdp() {
        let mut rng = Rng(1);
        let hashes: [u64; 12] = std::array::from_fn(|field| {
            let mut ram = Rdram::alone(1 << 20);
            let (registers, hidden) = random_case(&mut rng, &mut ram);
            ram.set_hidden(HiddenRam::from_bytes(hidden.into()));
            let mut vi = VideoInterface::new();
            for (n, value) in (0..).zip(registers) {
                vi.write_register(4 * n, value);
            }
            vi.field = registers[4];
            vi.fields = field as u32;
            let frame = vi.finish_field(0, &mut ram);
            let pixels = frame.pixels.iter();
            pixels.fold(0, |hash, &pixel| mix(hash ^ u64::from(pixel)))
        });
        let theirs = [
            0x041A_97A6_CDA0_E08C,
            0xA068_7205_785B_75C7,
            0xB314_ABC8_B27C_96DF,
            0x57E0_8F60_0196_00F6,
            0x1C85_AA3B_CE16_DD22,
            0xEE84_296B_A0EF_3207,
            0x06C5_9F87_37AD_4623,
            0xE3F6_8741_6FC1_9D11,
            0x25BD_AEA6_5F03_FE2C,
            0xD41D_3E72_8815_8386,
            0xA655_D529_7210_83EE,
            0xED60_A754_39CA_F900,
        ];
        assert_eq!(hashes, theirs);
    }

    /// Memory with random pixels, and a VI that shows it with all filters.
    fn random_picture(seed: u64) -> (Rdram, VideoInterface) {
        let mut ram = Rdram::alone(1 << 20);
        let (_, hidden) = random_case(&mut Rng(seed), &mut ram);
        ram.set_hidden(HiddenRam::from_bytes(hidden.into()));
        let mut vi = VideoInterface::new();
        vi.write_register(VI_STATUS, 0x1_0012);
        vi.write_register(VI_ORIGIN, 0x1000);
        (ram, vi)
    }

    /// Pictures of a few pixels are done as wide ones.
    #[test]
    fn narrow_pictures() {
        let (mut ram, mut vi) = random_picture(2);
        vi.write_register(VI_X_SCALE, 0x400);
        vi.write_register(VI_H_START, 208 << 16 | 748);
        let wide = vi.finish_field(0, &mut ram);
        for width in 16..60 {
            vi.write_register(VI_H_START, 208 << 16 | (208 + width));
            let narrow = vi.finish_field(0, &mut ram);
            let rows = narrow.pixels.chunks(SCREEN_W);
            for (narrow, wide) in rows.zip(wide.pixels.chunks(SCREEN_W)) {
                let end = 100 + width as usize - 7;
                assert_eq!(narrow[..end], wide[..end], "{width}");
                assert!(narrow[end..].iter().all(|&p| p == 0xFF00_0000), "{width}");
            }
        }
    }

    /// Noise makes another picture of each field, unless it is left out.
    #[test]
    fn noise_can_be_left_out() {
        let (mut ram, mut vi) = random_picture(4);
        vi.write_register(VI_STATUS, 0x311E);
        let mut is_still = |vi: &mut VideoInterface| {
            let first = vi.finish_field(0, &mut ram);
            vi.fields += 1;
            vi.finish_field(0, &mut ram).pixels == first.pixels
        };
        assert!(!is_still(&mut vi));
        vi.noise = false;
        assert!(is_still(&mut vi));
    }

    /// Without the filters the picture shows the pixels of the memory.
    #[test]
    fn filters_can_be_off() {
        let (mut ram, mut vi) = random_picture(3);
        vi.filters = false;
        let frame = vi.finish_field(0, &mut ram);
        let p = u32::from(ram.read_u16(0x1000 + 2 * (100 * 320 + 50)));
        let want = 0xFF00_0000 | (p >> 11) << 19 | (p >> 6 & 31) << 11 | (p >> 1 & 31) << 3;
        assert_eq!(frame.pixels[200 * SCREEN_W + 100], want);
        vi.filters = true;
        assert_ne!(vi.finish_field(0, &mut ram).pixels, frame.pixels);
    }
}

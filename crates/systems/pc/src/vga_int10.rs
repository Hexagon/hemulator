//! INT 10h video services for the VGA chip
//!
//! When the machine has a VGA ([`crate::bus::PcBus::vga_active`]), INT 10h is
//! served here: mode sets program the chip through [`crate::vga_bios`], text
//! output honours the current mode's columns, rows, page and character
//! height, and graphics modes draw characters and pixels into the planes.
//! The BIOS data area is kept up to date the way a VGA BIOS does.
//!
//! # References
//! - IBM VGA Technical Reference, BIOS interface
//! - Ralf Brown's Interrupt List, INT 10h and BIOS data area 40:49-40:89

use crate::bios_io::IoOp;
use crate::cpu::PcCpu;
use crate::font;
use crate::vga_bios::{self, ModeInfo};

const BDA_MODE: u32 = 0x449;
const BDA_COLS: u32 = 0x44A;
const BDA_PAGE_SIZE: u32 = 0x44C;
const BDA_PAGE_START: u32 = 0x44E;
const BDA_CURSOR_POS: u32 = 0x450;
const BDA_CURSOR_SHAPE: u32 = 0x460;
const BDA_ACTIVE_PAGE: u32 = 0x462;
const BDA_CRTC_PORT: u32 = 0x463;
const BDA_MODE_CONTROL: u32 = 0x465;
const BDA_PALETTE: u32 = 0x466;
const BDA_ROWS: u32 = 0x484;
const BDA_CHAR_HEIGHT: u32 = 0x485;
const BDA_VIDEO_CONTROL: u32 = 0x487;
const BDA_SWITCHES: u32 = 0x488;
const BDA_VGA_FLAGS: u32 = 0x489;

/// ROM font locations written by `bios::generate_minimal_bios`
pub const FONT_8X16_OFFSET: u16 = 0xA000;
pub const FONT_8X14_OFFSET: u16 = 0xB000;
pub const FONT_8X8_OFFSET: u16 = 0xC000;

impl PcCpu {
    /// Record a port access for a possible CPU replay (see
    /// [`crate::bios_io`]); a no-op unless a V86 call is being recorded
    fn vga_log(&mut self, op: IoOp) {
        if let Some(log) = &mut self.vga_port_log {
            log.push(op);
        }
    }

    /// Write CRTC register `i` (index/data word at 3x4h)
    fn vga_set_crtc(&mut self, i: u8, v: u8) {
        self.cpu.memory.vga.set_crtc(i as usize, v);
        let port = self.cpu.memory.vga.io_base() + 4;
        self.vga_log(IoOp::Out16(port, (v as u16) << 8 | i as u16));
    }

    /// Write sequencer register `i` (index/data word at 3C4h)
    fn vga_set_seq(&mut self, i: u8, v: u8) {
        self.cpu.memory.vga.set_seq(i as usize, v);
        self.vga_log(IoOp::Out16(0x3C4, (v as u16) << 8 | i as u16));
    }

    /// Write attribute controller register `i`: status read to reset the
    /// flip-flop, index, data, then palette address source back on
    fn vga_set_attr(&mut self, i: usize, v: u8) {
        self.cpu.memory.vga.set_attr(i, v);
        let status = self.cpu.memory.vga.io_base() + 0xA;
        self.vga_log(IoOp::In8(status));
        self.vga_log(IoOp::Out8(0x3C0, i as u8 & 0x1F));
        self.vga_log(IoOp::Out8(0x3C0, v));
        self.vga_log(IoOp::Out8(0x3C0, 0x20));
    }

    /// Write one DAC entry (write index, then R, G, B)
    fn vga_set_dac(&mut self, index: u8, r: u8, g: u8, b: u8) {
        self.cpu.memory.vga.set_dac_entry(index, r, g, b);
        self.vga_log(IoOp::Out8(0x3C8, index));
        for c in [r, g, b] {
            self.vga_log(IoOp::Out8(0x3C9, c & 0x3F));
        }
    }

    /// Record a font load into plane 2 as CPU accesses
    fn vga_log_font(&mut self, source: vga_bios::FontSource, first: u16, count: u16, map: u8) {
        let restore = vga_bios::TextAccess::current(&self.cpu.memory.vga);
        for op in vga_bios::font_ops(restore, source, first, count, map) {
            self.vga_log(op);
        }
    }

    /// Load a ROM font (8, 14 or 16 lines) into character map `map`
    fn vga_load_rom_font(&mut self, height: u8, map: u8) {
        if self.vga_port_log.is_some() {
            self.vga_log_font(vga_bios::FontSource::Rom(height), 0, 256, map);
        } else {
            vga_bios::load_font(&mut self.cpu.memory.vga, height, map);
        }
    }

    /// Write a VGA port
    fn vga_port_out(&mut self, port: u16, v: u8) {
        self.cpu.memory.vga.io_write(port, v);
        self.vga_log(IoOp::Out8(port, v));
    }

    fn al(&self) -> u8 {
        self.cpu.ax as u8
    }
    fn ah(&self) -> u8 {
        (self.cpu.ax >> 8) as u8
    }
    fn bl(&self) -> u8 {
        self.cpu.bx as u8
    }
    fn bh(&self) -> u8 {
        (self.cpu.bx >> 8) as u8
    }
    fn set_al(&mut self, v: u8) {
        self.cpu.ax = (self.cpu.ax & !0xFF) | v as u32;
    }

    fn bda_word(&self, addr: u32) -> u16 {
        self.mem_read(addr) as u16 | (self.mem_read(addr + 1) as u16) << 8
    }

    fn set_bda_word(&mut self, addr: u32, v: u16) {
        self.mem_write(addr, v as u8);
        self.mem_write(addr + 1, (v >> 8) as u8);
    }

    /// Information about the current BIOS mode
    fn vga_mode(&self) -> ModeInfo {
        let mode = self.mem_read(BDA_MODE) & 0x7F;
        vga_bios::mode_info(mode).unwrap_or_else(|| vga_bios::mode_info(3).unwrap())
    }

    fn text_rows(&self) -> u32 {
        self.mem_read(BDA_ROWS) as u32 + 1
    }

    fn text_cols(&self) -> u32 {
        self.bda_word(BDA_COLS).max(1) as u32
    }

    fn char_height(&self) -> u32 {
        (self.mem_read(BDA_CHAR_HEIGHT) as u32).max(1)
    }

    fn cursor(&self, page: u8) -> (u32, u32) {
        let addr = BDA_CURSOR_POS + (page as u32 & 7) * 2;
        (self.mem_read(addr) as u32, self.mem_read(addr + 1) as u32)
    }

    fn set_cursor(&mut self, page: u8, col: u32, row: u32) {
        let addr = BDA_CURSOR_POS + (page as u32 & 7) * 2;
        self.mem_write(addr, col as u8);
        self.mem_write(addr + 1, row as u8);
    }

    /// Linear address of a text cell
    fn text_cell(&self, page: u8, col: u32, row: u32) -> u32 {
        let info = self.vga_mode();
        let page_size = self.bda_word(BDA_PAGE_SIZE) as u32;
        ((info.segment as u32) << 4)
            + (page as u32 & 7) * page_size
            + (row * self.text_cols() + col) * 2
    }

    /// Handle INT 10h function `ah` for the VGA. Returns false when the
    /// function is not a video BIOS function handled here.
    pub(crate) fn vga_int10h(&mut self) -> bool {
        match self.ah() {
            0x00 => self.vga_set_mode(self.al()),
            0x01 => self.vga_set_cursor_shape(),
            0x02 => {
                let (row, col) = ((self.cpu.dx >> 8) & 0xFF, self.cpu.dx & 0xFF);
                self.set_cursor(self.bh(), col, row);
            }
            0x03 => {
                let (col, row) = self.cursor(self.bh());
                self.cpu.dx = (row << 8) | col;
                // 40:60 = end line, 40:61 = start line -> CH start, CL end
                self.cpu.cx = self.bda_word(BDA_CURSOR_SHAPE) as u32;
            }
            0x05 => self.vga_select_page(self.al() & 7),
            0x06 | 0x07 => {
                let (top, left) = ((self.cpu.cx >> 8) & 0xFF, self.cpu.cx & 0xFF);
                let (bottom, right) = ((self.cpu.dx >> 8) & 0xFF, self.cpu.dx & 0xFF);
                let page = self.mem_read(BDA_ACTIVE_PAGE);
                self.vga_scroll(
                    page,
                    (top, left, bottom, right),
                    self.al() as u32,
                    self.bh(),
                    self.ah() == 0x06,
                );
            }
            0x08 => {
                let page = self.bh();
                let (col, row) = self.cursor(page);
                if self.vga_mode().text {
                    let a = self.text_cell(page, col, row);
                    let ch = self.mem_read(a);
                    let at = self.mem_read(a + 1);
                    self.cpu.ax = (at as u32) << 8 | ch as u32;
                } else {
                    // TODO: match the glyph against the font in graphics modes
                    self.cpu.ax &= 0xFF00;
                }
            }
            0x09 | 0x0A => {
                let page = self.bh();
                let (col, row) = self.cursor(page);
                let attr = if self.ah() == 0x09 || !self.vga_mode().text {
                    Some(self.bl())
                } else {
                    None
                };
                let cols = self.text_cols();
                for i in 0..(self.cpu.cx & 0xFFFF) {
                    if col + i >= cols {
                        break;
                    }
                    self.vga_put_char(page, col + i, row, self.al(), attr);
                }
            }
            0x0B => {
                // CGA palette: BH=0 background/border, BH=1 palette select
                let value = self.bl();
                let mut pal = self.mem_read(BDA_PALETTE);
                if self.bh() == 0 {
                    pal = (pal & 0xE0) | (value & 0x1F);
                } else {
                    pal = (pal & 0xDF) | ((value & 1) << 5);
                }
                self.mem_write(BDA_PALETTE, pal);
                self.vga_apply_cga_palette(pal);
            }
            0x0C => {
                let (x, y) = (self.cpu.cx & 0xFFFF, self.cpu.dx & 0xFFFF);
                self.vga_write_pixel(self.bh(), x, y, self.al());
            }
            0x0D => {
                let (x, y) = (self.cpu.cx & 0xFFFF, self.cpu.dx & 0xFFFF);
                let v = self.vga_read_pixel(self.bh(), x, y);
                self.set_al(v);
            }
            0x0E => self.vga_teletype(self.al(), self.bl()),
            0x0F => {
                let mode = self.mem_read(BDA_MODE);
                let cols = self.text_cols() as u8;
                self.cpu.ax = (cols as u32) << 8 | mode as u32;
                let page = self.mem_read(BDA_ACTIVE_PAGE);
                self.cpu.bx = (self.cpu.bx & 0xFF) | (page as u32) << 8;
            }
            0x10 => self.vga_palette(),
            0x11 => self.vga_character_generator(),
            0x12 => self.vga_alternate_select(),
            0x13 => self.vga_write_string(),
            0x1A => {
                if self.al() == 0x00 {
                    self.set_al(0x1A);
                    self.cpu.bx = 0x0008; // VGA with analog color display
                }
            }
            _ => return false,
        }
        self.vga_sync_hw_cursor();
        true
    }

    /// INT 10h AH=00h (AL = mode, bit 7 = keep display memory)
    pub(crate) fn vga_set_mode(&mut self, requested: u8) {
        let mode = requested & 0x7F;
        let clear = requested & 0x80 == 0;
        let info = if self.vga_port_log.is_some() {
            // Recorded for the CPU: registers now (later steps read them),
            // display memory only through the recorded accesses
            let Some(info) = vga_bios::set_mode_registers(&mut self.cpu.memory.vga, mode) else {
                return;
            };
            let ops = vga_bios::mode_port_ops(mode).unwrap_or_default();
            for op in ops
                .into_iter()
                .chain(vga_bios::mode_memory_ops(mode, clear))
            {
                self.vga_log(op);
            }
            info
        } else {
            let Some(info) = vga_bios::set_mode(&mut self.cpu.memory.vga, mode, clear) else {
                return; // Unsupported mode: keep the current one
            };
            info
        };
        self.mem_write(BDA_MODE, mode);
        self.set_bda_word(BDA_COLS, info.cols as u16);
        self.set_bda_word(BDA_PAGE_SIZE, info.page_size);
        self.set_bda_word(BDA_PAGE_START, 0);
        for i in 0..16 {
            self.mem_write(BDA_CURSOR_POS + i, 0);
        }
        let (start, end) = if info.text {
            (info.char_height - 3, info.char_height - 2)
        } else {
            (0x06, 0x07)
        };
        self.mem_write(BDA_CURSOR_SHAPE, end);
        self.mem_write(BDA_CURSOR_SHAPE + 1, start);
        self.mem_write(BDA_ACTIVE_PAGE, 0);
        let crtc_port = if mode == 0x07 || mode == 0x0F {
            0x3B4
        } else {
            0x3D4
        };
        self.set_bda_word(BDA_CRTC_PORT, crtc_port);
        const MODE_CONTROL: [u8; 8] = [0x2C, 0x28, 0x2D, 0x29, 0x2A, 0x2E, 0x1E, 0x29];
        self.mem_write(
            BDA_MODE_CONTROL,
            MODE_CONTROL.get(mode as usize).copied().unwrap_or(0x29),
        );
        self.mem_write(BDA_PALETTE, if mode == 0x06 { 0x3F } else { 0x30 });
        self.mem_write(BDA_ROWS, info.rows - 1);
        self.set_bda_word(BDA_CHAR_HEIGHT, info.char_height as u16);
        // Bit 7: memory not cleared on the last mode set; 256KB VGA
        let control = 0x60 | if clear { 0 } else { 0x80 };
        self.mem_write(BDA_VIDEO_CONTROL, control);
        self.mem_write(BDA_SWITCHES, 0xF9);
        self.mem_write(BDA_VGA_FLAGS, 0x51);
        // Point INT 43h at the graphics font for this mode
        let font = match info.char_height {
            14 => FONT_8X14_OFFSET,
            16 => FONT_8X16_OFFSET,
            _ => FONT_8X8_OFFSET,
        };
        self.set_bda_word(0x43 * 4, font);
        self.set_bda_word(0x43 * 4 + 2, 0xF000);
        if info.text {
            self.vga_set_crtc(0x0A, start);
            self.vga_set_crtc(0x0B, end);
        }
    }

    /// INT 10h AH=01h with VGA cursor emulation (CGA 8-line shapes are
    /// scaled to the character height)
    fn vga_set_cursor_shape(&mut self) {
        let start = (self.cpu.cx >> 8) as u8;
        let end = self.cpu.cx as u8;
        self.mem_write(BDA_CURSOR_SHAPE, end);
        self.mem_write(BDA_CURSOR_SHAPE + 1, start);
        let h = self.char_height() as u8;
        let (mut s, mut e) = (start & 0x1F, end & 0x1F);
        if h > 8 && s <= 7 && e <= 7 && start & 0x60 == 0 {
            if e < s {
                // Two-part cursor: show the full cell
                s = 0;
                e = h - 1;
            } else if s >= 3 || e == 7 {
                // Underline style: keep the distance to the bottom
                let height = e - s;
                e = h - 1 - (7 - e).min(h - 1);
                s = e.saturating_sub(height);
            } else {
                s = s * h / 8;
                e = ((e as u16 + 1) * h as u16 / 8) as u8 - 1;
            }
        }
        self.vga_set_crtc(0x0A, (start & 0x20) | s);
        self.vga_set_crtc(0x0B, e);
    }

    fn vga_select_page(&mut self, page: u8) {
        let info = self.vga_mode();
        self.mem_write(BDA_ACTIVE_PAGE, page);
        let page_size = self.bda_word(BDA_PAGE_SIZE) as u32;
        let start = page as u32 * page_size;
        self.set_bda_word(BDA_PAGE_START, start as u16);
        // CRTC start address counts words in text/CGA modes
        let crtc_start = if info.text || info.segment == 0xB800 {
            start / 2
        } else {
            start
        };
        self.vga_set_crtc(0x0C, (crtc_start >> 8) as u8);
        self.vga_set_crtc(0x0D, crtc_start as u8);
    }

    /// Point the CRTC cursor location at the active page's cursor
    fn vga_sync_hw_cursor(&mut self) {
        let info = self.vga_mode();
        if !info.text {
            return;
        }
        let page = self.mem_read(BDA_ACTIVE_PAGE);
        let (col, row) = self.cursor(page);
        let start = self.bda_word(BDA_PAGE_START) as u32 / 2;
        let loc = start + row * self.text_cols() + col;
        // Only touch the CRTC when the location changes (a BIOS call that
        // moves no cursor performs no port I/O)
        let vga = &self.cpu.memory.vga;
        if vga.crtc(0x0E) != (loc >> 8) as u8 || vga.crtc(0x0F) != loc as u8 {
            self.vga_set_crtc(0x0E, (loc >> 8) as u8);
            self.vga_set_crtc(0x0F, loc as u8);
        }
    }

    /// Store a character (and attribute) at a text cell or draw it in a
    /// graphics mode
    fn vga_put_char(&mut self, page: u8, col: u32, row: u32, ch: u8, attr: Option<u8>) {
        let info = self.vga_mode();
        if info.text {
            let a = self.text_cell(page, col, row);
            self.mem_write(a, ch);
            if let Some(at) = attr {
                self.mem_write(a + 1, at);
            }
            return;
        }
        let color = attr.unwrap_or(0x0F);
        let h = self.char_height();
        let glyph: Vec<u8> = match h {
            14 => font::get_font_8x14(ch).to_vec(),
            16 => font::get_font_8x16(ch).to_vec(),
            _ => font::get_font_8x8(ch).to_vec(),
        };
        let xor = color & 0x80 != 0 && info.bpp < 8;
        let fg = if info.bpp < 8 { color & 0x7F } else { color };
        for (dy, bits) in glyph.iter().enumerate() {
            for dx in 0..8 {
                let x = col * 8 + dx;
                let y = row * h + dy as u32;
                let on = bits & (0x80 >> dx) != 0;
                if xor {
                    if on {
                        self.vga_write_pixel(page, x, y, fg | 0x80);
                    }
                } else {
                    self.vga_write_pixel(page, x, y, if on { fg } else { 0 });
                }
            }
        }
    }

    fn vga_teletype(&mut self, ch: u8, color: u8) {
        let page = self.mem_read(BDA_ACTIVE_PAGE);
        let (mut col, mut row) = self.cursor(page);
        let (cols, rows) = (self.text_cols(), self.text_rows());
        match ch {
            0x07 => {}
            0x08 => col = col.saturating_sub(1),
            0x0A => row += 1,
            0x0D => col = 0,
            _ => {
                let attr = if self.vga_mode().text {
                    None
                } else {
                    Some(color)
                };
                self.vga_put_char(page, col, row, ch, attr);
                col += 1;
                if col >= cols {
                    col = 0;
                    row += 1;
                }
            }
        }
        if row >= rows {
            // Scroll up one line, new line takes the attribute under the cursor
            let fill = if self.vga_mode().text {
                let a = self.text_cell(page, col.min(cols - 1), rows - 1);
                self.mem_read(a + 1)
            } else {
                0
            };
            self.vga_scroll(page, (0, 0, rows - 1, cols - 1), 1, fill, true);
            row = rows - 1;
        }
        self.set_cursor(page, col, row);
    }

    /// Scroll a window up (or down) by `lines` text rows (0 = clear)
    fn vga_scroll(
        &mut self,
        page: u8,
        (top, left, bottom, right): (u32, u32, u32, u32),
        lines: u32,
        fill: u8,
        up: bool,
    ) {
        let (cols, rows) = (self.text_cols(), self.text_rows());
        let right = right.min(cols - 1);
        let bottom = bottom.min(rows - 1);
        if top > bottom || left > right {
            return;
        }
        let height = bottom - top + 1;
        let lines = if lines == 0 || lines > height {
            height
        } else {
            lines
        };
        let text = self.vga_mode().text;
        let ch = self.char_height();
        let order: Vec<u32> = if up {
            (top..=bottom).collect()
        } else {
            (top..=bottom).rev().collect()
        };
        for r in order {
            let src = if up { r + lines } else { r.wrapping_sub(lines) };
            let from = if up { src <= bottom } else { r >= top + lines };
            if text {
                for c in left..=right {
                    let dst = self.text_cell(page, c, r);
                    if from {
                        let s = self.text_cell(page, c, src);
                        let (a, b) = (self.mem_read(s), self.mem_read(s + 1));
                        self.mem_write(dst, a);
                        self.mem_write(dst + 1, b);
                    } else {
                        self.mem_write(dst, b' ');
                        self.mem_write(dst + 1, fill);
                    }
                }
            } else {
                for dy in 0..ch {
                    for x in left * 8..(right + 1) * 8 {
                        let v = if from {
                            self.vga_read_pixel(page, x, src * ch + dy)
                        } else {
                            fill
                        };
                        self.vga_write_pixel(page, x, r * ch + dy, v);
                    }
                }
            }
        }
    }

    /// Plane, plane offset and bit (or shift) of a pixel in the current mode
    fn vga_pixel_location(&self, page: u8, x: u32, y: u32) -> Option<(u32, u32)> {
        let info = self.vga_mode();
        if info.text || x >= info.width as u32 || y >= info.height as u32 {
            return None;
        }
        let page_base = page as u32 * info.page_size as u32;
        Some(match info.mode {
            0x04..=0x06 => {
                let ppb = 8 / info.bpp as u32; // pixels per byte
                let addr = (y & 1) * 0x2000 + (y >> 1) * 80 + x / ppb;
                (addr, ppb)
            }
            0x13 => (y * 320 + x, 1),
            _ => (page_base + y * (info.width as u32 / 8) + x / 8, 8),
        })
    }

    /// Write a pixel directly into display memory (AL bit 7 = XOR in the
    /// 1, 2 and 4 bpp modes)
    pub(crate) fn vga_write_pixel(&mut self, page: u8, x: u32, y: u32, color: u8) {
        // TODO: In V86 mode write through the CPU (record IoOps like the mode
        // set) so a monitor that virtualizes video memory sees the pixels
        let info = self.vga_mode();
        let Some((addr, ppb)) = self.vga_pixel_location(page, x, y) else {
            return;
        };
        let vga = &mut self.cpu.memory.vga;
        match info.mode {
            0x13 => {
                let plane = (addr & 3) as usize;
                vga.plane_mut(plane)[(addr & !3) as usize & 0xFFFF] = color;
            }
            0x04 | 0x05 => {
                // Odd/even: even bytes in plane 0, odd bytes in plane 1
                let plane = (addr & 1) as usize;
                let off = (addr & !1) as usize & 0xFFFF;
                let shift = (3 - (x % ppb)) * 2;
                let byte = &mut vga.plane_mut(plane)[off];
                let v = (color & 3) << shift;
                if color & 0x80 != 0 {
                    *byte ^= v;
                } else {
                    *byte = (*byte & !(3 << shift)) | v;
                }
            }
            _ => {
                let mask = 0x80u8 >> (x % 8);
                let off = addr as usize & 0xFFFF;
                let planes = if info.bpp == 1 { 1 } else { 4 };
                for p in 0..planes {
                    let set = color & (1 << p) != 0;
                    let byte = &mut vga.plane_mut(p)[off];
                    if color & 0x80 != 0 {
                        if set {
                            *byte ^= mask;
                        }
                    } else if set {
                        *byte |= mask;
                    } else {
                        *byte &= !mask;
                    }
                }
            }
        }
    }

    pub(crate) fn vga_read_pixel(&self, page: u8, x: u32, y: u32) -> u8 {
        let info = self.vga_mode();
        let Some((addr, ppb)) = self.vga_pixel_location(page, x, y) else {
            return 0;
        };
        let vga = &self.cpu.memory.vga;
        match info.mode {
            0x13 => vga.plane((addr & 3) as usize)[(addr & !3) as usize & 0xFFFF],
            0x04 | 0x05 => {
                let byte = vga.plane((addr & 1) as usize)[(addr & !1) as usize & 0xFFFF];
                (byte >> ((3 - (x % ppb)) * 2)) & 3
            }
            _ => {
                let mask = 0x80u8 >> (x % 8);
                let planes = if info.bpp == 1 { 1 } else { 4 };
                (0..planes).fold(0, |v, p| {
                    if vga.plane(p)[addr as usize & 0xFFFF] & mask != 0 {
                        v | (1 << p)
                    } else {
                        v
                    }
                })
            }
        }
    }

    /// CGA palette (INT 10h AH=0Bh) mapped onto the attribute controller
    fn vga_apply_cga_palette(&mut self, pal: u8) {
        let mode = self.mem_read(BDA_MODE);
        let ega = |c: u8| (c & 7) | ((c & 8) << 1);
        if matches!(mode, 0x04 | 0x05) {
            let base = if pal & 0x10 != 0 { 0x10 } else { 0 };
            let set = if pal & 0x20 != 0 {
                [3, 5, 7]
            } else {
                [2, 4, 6]
            };
            self.vga_set_attr(0, ega(pal & 0x0F));
            for (i, c) in set.iter().enumerate() {
                self.vga_set_attr(i + 1, ega(c | (base >> 1)));
            }
        } else {
            // Text and other modes: border (overscan) color
            self.vga_set_attr(0x11, ega(pal & 0x0F));
        }
    }

    fn read_linear(&self, seg: u16, off: u32) -> u8 {
        self.mem_read(((seg as u32) << 4) + (off & 0xFFFF))
    }

    fn write_linear(&mut self, seg: u16, off: u32, v: u8) {
        self.mem_write(((seg as u32) << 4) + (off & 0xFFFF), v);
    }

    /// INT 10h AH=10h: palette registers and DAC
    fn vga_palette(&mut self) {
        let (bx, cx, dx) = (
            self.cpu.bx & 0xFFFF,
            self.cpu.cx & 0xFFFF,
            self.cpu.dx & 0xFFFF,
        );
        let es = self.cpu.es;
        match self.al() {
            0x00 => self.vga_set_attr(self.bl() as usize & 0x1F, self.bh()),
            0x01 => self.vga_set_attr(0x11, self.bh()),
            0x02 => {
                for i in 0..17 {
                    let v = self.read_linear(es, dx + i);
                    let reg = if i == 16 { 0x11 } else { i as usize };
                    self.vga_set_attr(reg, v);
                }
            }
            0x03 => {
                let mode = self.cpu.memory.vga.attr(0x10);
                let blink = if self.bl() & 1 != 0 { 0x08 } else { 0x00 };
                self.vga_set_attr(0x10, (mode & !0x08) | blink);
            }
            0x07 => {
                let v = self.cpu.memory.vga.attr(self.bl() as usize & 0x1F);
                self.cpu.bx = (bx & 0xFF) | (v as u32) << 8;
            }
            0x08 => {
                let v = self.cpu.memory.vga.attr(0x11);
                self.cpu.bx = (bx & 0xFF) | (v as u32) << 8;
            }
            0x09 => {
                for i in 0..17 {
                    let reg = if i == 16 { 0x11 } else { i as usize };
                    let v = self.cpu.memory.vga.attr(reg);
                    self.write_linear(es, dx + i, v);
                }
            }
            0x10 => {
                let (r, g, b) = ((dx >> 8) as u8, (cx >> 8) as u8, cx as u8);
                self.vga_set_dac(bx as u8, r, g, b);
            }
            0x12 => {
                for i in 0..cx {
                    let o = dx + i * 3;
                    let (r, g, b) = (
                        self.read_linear(es, o),
                        self.read_linear(es, o + 1),
                        self.read_linear(es, o + 2),
                    );
                    self.cpu.memory.vga.set_dac_entry((bx + i) as u8, r, g, b);
                }
                // A replay reads the table straight from the caller's buffer
                if cx > 0 {
                    self.vga_log(IoOp::Out8(0x3C8, bx as u8));
                    self.vga_log(IoOp::OutBytes {
                        port: 0x3C9,
                        seg: es,
                        off: dx as u16,
                        count: (cx.min(256) * 3) as u16,
                    });
                }
            }
            0x13 => {
                // Color page select (P54S paging)
                let mode = self.cpu.memory.vga.attr(0x10);
                if self.bl() == 0 {
                    let p54s = if self.bh() & 1 != 0 { 0x80 } else { 0 };
                    self.vga_set_attr(0x10, (mode & 0x7F) | p54s);
                } else {
                    let page = if mode & 0x80 != 0 {
                        self.bh() & 0x0F
                    } else {
                        (self.bh() & 3) << 2
                    };
                    self.vga_set_attr(0x14, page);
                }
            }
            0x15 => {
                let (r, g, b) = self.cpu.memory.vga.dac_entry(bx as u8);
                self.cpu.dx = (dx & 0xFF) | (r as u32) << 8;
                self.cpu.cx = (g as u32) << 8 | b as u32;
            }
            0x17 => {
                for i in 0..cx {
                    let (r, g, b) = self.cpu.memory.vga.dac_entry((bx + i) as u8);
                    let o = dx + i * 3;
                    self.write_linear(es, o, r);
                    self.write_linear(es, o + 1, g);
                    self.write_linear(es, o + 2, b);
                }
            }
            0x18 => self.vga_port_out(0x3C6, self.bl()),
            0x19 => {
                let mask = self.cpu.memory.vga.io_read(0x3C6);
                self.cpu.bx = (bx & 0xFF00) | mask as u32;
            }
            0x1A => {
                let vga = &self.cpu.memory.vga;
                let (mode, select) = (vga.attr(0x10), vga.attr(0x14));
                let page = if mode & 0x80 != 0 {
                    select & 0x0F
                } else {
                    (select >> 2) & 3
                };
                self.cpu.bx = (page as u32) << 8 | (mode >> 7) as u32;
            }
            0x1B => {
                // Sum to gray: 30% red, 59% green, 11% blue
                for i in 0..cx {
                    let index = (bx + i) as u8;
                    let (r, g, b) = self.cpu.memory.vga.dac_entry(index);
                    let gray = ((r as u32 * 77 + g as u32 * 151 + b as u32 * 28 + 128) >> 8) as u8;
                    self.vga_set_dac(index, gray, gray, gray);
                }
            }
            _ => {}
        }
    }

    /// Reprogram a text mode for a character height (INT 10h AH=11h AL=1xh)
    fn vga_text_char_height(&mut self, h: u8) {
        let max_scan = self.cpu.memory.vga.crtc(9);
        self.vga_set_crtc(9, (max_scan & 0xE0) | (h - 1));
        self.vga_set_crtc(0x0A, h.saturating_sub(3));
        self.vga_set_crtc(0x0B, h.saturating_sub(2));
        // 400 displayed lines in the VGA text modes
        let rows = (400 / h as u32) as u8;
        let cols = self.text_cols();
        self.mem_write(BDA_ROWS, rows - 1);
        self.set_bda_word(BDA_CHAR_HEIGHT, h as u16);
        self.set_bda_word(
            BDA_PAGE_SIZE,
            ((rows as u32 * cols * 2 + 0xFF) & !0xFF) as u16,
        );
        self.mem_write(BDA_CURSOR_SHAPE, h - 2);
        self.mem_write(BDA_CURSOR_SHAPE + 1, h - 3);
    }

    /// INT 10h AH=11h: character generator
    fn vga_character_generator(&mut self) {
        let al = self.al();
        let block = self.bl() & 7;
        match al {
            0x00 | 0x10 => {
                // User font: ES:BP table, CX chars, DX first char, BH bytes/char
                let (count, first, height) = (
                    self.cpu.cx & 0xFFFF,
                    self.cpu.dx & 0xFFFF,
                    self.bh().max(1) as u32,
                );
                let (es, bp) = (self.cpu.es, self.cpu.bp);
                let base = (block as usize & 3) * 0x4000 + (block as usize >> 2) * 0x2000;
                if self.vga_port_log.is_some() {
                    let source = vga_bios::FontSource::User {
                        seg: es,
                        off: bp as u16,
                        height: height as u8,
                    };
                    self.vga_log_font(source, first as u16, count.min(256) as u16, block);
                } else {
                    for c in 0..count {
                        for row in 0..height.min(32) {
                            let v = self.read_linear(es, bp + c * height + row);
                            let off = base + (((first + c) & 0xFF) as usize) * 32 + row as usize;
                            self.cpu.memory.vga.plane_mut(2)[off & 0xFFFF] = v;
                        }
                    }
                }
                if al == 0x10 {
                    self.vga_text_char_height(height as u8);
                }
            }
            0x01 | 0x11 => {
                self.vga_load_rom_font(14, block);
                if al == 0x11 {
                    self.vga_text_char_height(14);
                }
            }
            0x02 | 0x12 => {
                self.vga_load_rom_font(8, block);
                if al == 0x12 {
                    self.vga_text_char_height(8);
                }
            }
            0x04 | 0x14 => {
                self.vga_load_rom_font(16, block);
                if al == 0x14 {
                    self.vga_text_char_height(16);
                }
            }
            0x03 => self.vga_set_seq(3, self.bl()),
            0x20 => {
                // User 8x8 graphics characters 80h-FFh: INT 1Fh = ES:BP
                let (es, bp) = (self.cpu.es, self.cpu.bp as u16);
                self.set_bda_word(0x1F * 4, bp);
                self.set_bda_word(0x1F * 4 + 2, es);
            }
            0x21..=0x24 => {
                // Graphics font for INT 43h
                let (seg, off) = match al {
                    0x22 => (0xF000, FONT_8X14_OFFSET),
                    0x23 => (0xF000, FONT_8X8_OFFSET),
                    0x24 => (0xF000, FONT_8X16_OFFSET),
                    _ => (self.cpu.es, self.cpu.bp as u16),
                };
                self.set_bda_word(0x43 * 4, off);
                self.set_bda_word(0x43 * 4 + 2, seg);
                let rows = match self.bl() {
                    0 => self.cpu.dx as u8,
                    1 => 14,
                    3 => 43,
                    _ => 25,
                };
                self.mem_write(BDA_ROWS, rows.saturating_sub(1));
            }
            0x30 => {
                // Font information: ES:BP pointer, CX height, DL rows - 1
                let (seg, off) = match self.bh() {
                    0 => (self.bda_word(0x1F * 4 + 2), self.bda_word(0x1F * 4)),
                    1 => (self.bda_word(0x43 * 4 + 2), self.bda_word(0x43 * 4)),
                    2 | 5 => (0xF000, FONT_8X14_OFFSET),
                    3 => (0xF000, FONT_8X8_OFFSET),
                    4 => (0xF000, FONT_8X8_OFFSET + 0x400),
                    _ => (0xF000, FONT_8X16_OFFSET),
                };
                self.cpu.es = seg;
                self.cpu.bp = off as u32;
                self.cpu.cx = self.char_height();
                let rows = self.mem_read(BDA_ROWS);
                self.cpu.dx = (self.cpu.dx & 0xFF00) | rows as u32;
            }
            _ => {}
        }
    }

    /// INT 10h AH=12h: alternate select
    fn vga_alternate_select(&mut self) {
        match self.bl() {
            0x10 => {
                // BH=0 color, BL=3 (256KB), CH feature bits, CL switches
                self.cpu.bx = 0x0003;
                self.cpu.cx = 0x0009;
            }
            0x30..=0x36 => self.set_al(0x12),
            _ => {}
        }
    }

    /// INT 10h AH=13h: write string (ES:BP, CX chars, DH,DL position)
    fn vga_write_string(&mut self) {
        let mode = self.al();
        let page = self.bh();
        let mut attr = self.bl();
        let count = self.cpu.cx & 0xFFFF;
        let (es, bp) = (self.cpu.es, self.cpu.bp);
        let saved = self.cursor(page);
        let (row, col) = ((self.cpu.dx >> 8) & 0xFF, self.cpu.dx & 0xFF);
        self.set_cursor(page, col, row);
        let active = self.mem_read(BDA_ACTIVE_PAGE);
        let mut off = bp;
        for _ in 0..count {
            let ch = self.read_linear(es, off);
            off += 1;
            if mode & 0x02 != 0 {
                attr = self.read_linear(es, off);
                off += 1;
            }
            let (c, r) = self.cursor(page);
            match ch {
                0x07 | 0x08 | 0x0A | 0x0D if page == active => self.vga_teletype(ch, attr),
                _ => {
                    self.vga_put_char(page, c, r, ch, Some(attr));
                    let (mut c, mut r) = (c + 1, r);
                    if c >= self.text_cols() {
                        c = 0;
                        r = (r + 1).min(self.text_rows() - 1);
                    }
                    self.set_cursor(page, c, r);
                }
            }
        }
        if mode & 0x01 == 0 {
            self.set_cursor(page, saved.0, saved.1);
        }
    }
}

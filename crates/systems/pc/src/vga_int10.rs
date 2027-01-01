//! INT 10h video services for the VGA chip, the CGA and the monochrome adapters
//!
//! Mode sets program the chip through [`crate::vga_bios`], [`crate::cga_bios`]
//! or [`crate::mda_bios`], text output honours the current mode's columns, rows, page and character
//! height, and graphics modes draw characters and pixels into the planes.
//! The BIOS data area is kept up to date the way a VGA BIOS does.
//!
//! # References
//! - IBM VGA Technical Reference, BIOS interface
//! - Ralf Brown's Interrupt List, INT 10h and BIOS data area 40:49-40:89

use crate::bios_io::IoOp;
use crate::cga_bios;
use crate::cpu::PcCpu;
use crate::font;
use crate::mda_bios;
use crate::svga_bios::SvgaMode;
use crate::vga_bios::{self, ModeInfo};
use emu_core::vga::Model;

pub(crate) const BDA_MODE: u32 = 0x449;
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

/// Lines of a character in the font with that height
fn rom_glyph(ch: u8, height: u32) -> &'static [u8] {
    match height {
        14 => font::get_font_8x14(ch),
        16 => font::get_font_8x16(ch),
        _ => font::get_font_8x8(ch),
    }
}

impl PcCpu {
    /// Record a port access for a possible CPU replay (see
    /// [`crate::bios_io`]); a no-op unless a V86 call is being recorded
    pub(crate) fn vga_log(&mut self, op: IoOp) {
        let op = op.with_rom_at(|offset| self.video_rom_place(offset));
        let op = op.with_card_at(self.cpu.memory.voodoo3_port());
        if let Some(log) = &mut self.vga_port_log {
            log.push(op);
        }
    }

    /// Segment and offset of something in the ROM that the functions for the
    /// video adapter use. `offset` is its place in the built-in BIOS.
    fn video_rom_place(&self, offset: u16) -> (u16, u16) {
        if self.cpu.memory.external_bios.is_some() {
            crate::external_bios::video_rom_place(offset)
        } else {
            (vga_bios::ROM_SEGMENT, offset)
        }
    }

    /// The same as a far pointer
    pub(crate) fn video_rom_pointer(&self, offset: u16) -> u32 {
        let (segment, offset) = self.video_rom_place(offset);
        (segment as u32) << 16 | offset as u32
    }

    /// Set up the video adapter when a BIOS from a file calls its ROM
    pub(crate) fn start_video_rom(&mut self) {
        use crate::external_bios::{VIDEO_ENTRY, VIDEO_ROM_SEGMENT};
        // The INT 10h of the BIOS stays there for others, as with real adapters
        for at in 0..4 {
            let byte = self.mem_read(0x10 * 4 + at);
            self.mem_write(0x42 * 4 + at, byte);
        }
        self.set_interrupt_vector(0x10, VIDEO_ROM_SEGMENT, VIDEO_ENTRY);
        let (segment, font) = self.video_rom_place(FONT_8X8_OFFSET);
        self.set_interrupt_vector(0x1F, segment, font + 0x400);
        self.vga_set_mode(0x03);
    }

    /// Write CRTC register `i` (index/data word at 3x4h)
    fn vga_set_crtc(&mut self, i: u8, v: u8) {
        if let Some(mda) = &mut self.cpu.memory.mda {
            mda.set_crtc(i, v);
            return;
        }
        if self.cpu.memory.cga_active() {
            self.cpu.memory.cga.set_crtc(i, v);
            return;
        }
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
    pub(crate) fn vga_set_attr(&mut self, i: usize, v: u8) {
        self.cpu.memory.vga.set_attr(i, v);
        let status = self.cpu.memory.vga.io_base() + 0xA;
        self.vga_log(IoOp::In8(status));
        self.vga_log(IoOp::Out8(0x3C0, i as u8 & 0x1F));
        self.vga_log(IoOp::Out8(0x3C0, v));
        self.vga_log(IoOp::Out8(0x3C0, 0x20));
    }

    /// Write one DAC entry (write index, then R, G, B)
    pub(crate) fn vga_set_dac(&mut self, index: u8, r: u8, g: u8, b: u8) {
        self.cpu.memory.vga.set_dac_entry(index, r, g, b);
        self.vga_log(IoOp::Out8(0x3C8, index));
        for c in [r, g, b] {
            self.vga_log(IoOp::Out8(0x3C9, c));
        }
    }

    /// Record a font load into plane 2 as CPU accesses
    fn vga_log_font(&mut self, source: vga_bios::FontSource, first: u16, count: u16, map: u8) {
        let restore = vga_bios::TextAccess::of_mode(self.mem_read(BDA_MODE) & 0x7F);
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

    pub(crate) fn al(&self) -> u8 {
        self.cpu.ax as u8
    }
    fn ah(&self) -> u8 {
        (self.cpu.ax >> 8) as u8
    }
    pub(crate) fn bl(&self) -> u8 {
        self.cpu.bx as u8
    }
    pub(crate) fn bh(&self) -> u8 {
        (self.cpu.bx >> 8) as u8
    }
    pub(crate) fn set_al(&mut self, v: u8) {
        self.cpu.ax = (self.cpu.ax & !0xFF) | v as u32;
    }

    fn bda_word(&self, addr: u32) -> u16 {
        self.mem_read(addr) as u16 | (self.mem_read(addr + 1) as u16) << 8
    }

    fn set_bda_word(&mut self, addr: u32, v: u16) {
        self.mem_write(addr, v as u8);
        self.mem_write(addr + 1, (v >> 8) as u8);
    }

    fn is_ega(&self) -> bool {
        self.cpu.memory.vga.model().is_ega() && self.cpu.memory.vga_active()
    }

    /// Whether the adapter is the GD5446
    pub(crate) fn is_svga(&self) -> bool {
        self.cpu.memory.vga.model() == Model::Gd5446 && self.cpu.memory.vga_active()
    }

    /// Whether the BIOS has the VESA functions
    fn has_vbe(&self) -> bool {
        let model = self.cpu.memory.vga.model();
        matches!(model, Model::Gd5446 | Model::Nv20 | Model::Avenger)
            && self.cpu.memory.vga_active()
    }

    /// Information about the current BIOS mode
    fn vga_mode(&self) -> ModeInfo {
        if self.cpu.memory.mda.is_some() {
            return mda_bios::mode_info();
        }
        let mode = self.mem_read(BDA_MODE) & 0x7F;
        if self.cpu.memory.cga_active() {
            return cga_bios::mode_info(mode).unwrap_or_else(|| cga_bios::mode_info(3).unwrap());
        }
        let model = self.cpu.memory.vga.model();
        vga_bios::mode_info_for(model, mode)
            .unwrap_or_else(|| vga_bios::mode_info_for(model, 3).unwrap())
    }

    fn text_rows(&self) -> u32 {
        // The BIOS data area has the number of rows from the EGA on
        if !self.cpu.memory.vga_active() {
            return 25;
        }
        self.mem_read(BDA_ROWS) as u32 + 1
    }

    fn text_cols(&self) -> u32 {
        self.bda_word(BDA_COLS).max(1) as u32
    }

    fn char_height(&self) -> u32 {
        if !self.cpu.memory.vga_active() {
            return self.vga_mode().char_height as u32;
        }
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

    /// Handle INT 10h function `ah`. Returns false when the function is not a
    /// video BIOS function handled here.
    pub(crate) fn vga_int10h(&mut self) -> bool {
        match self.ah() {
            // Functions of the EGA and VGA BIOS. Without one, the registers stay as
            // they are, which is how programs see that there is none.
            0x10..=0x12 | 0x1A..=0x1C if !self.cpu.memory.vga_active() => {}
            // Added with the VGA
            0x10 if self.is_ega() && self.al() > 0x03 => {}
            0x11 if self.is_ega() && matches!(self.al(), 0x04 | 0x14 | 0x24) => {}
            0x1A..=0x1C if self.is_ega() => {}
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
                    let ch = self.graphics_char(page, col, row);
                    self.set_al(ch);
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
            0x4F if self.has_vbe() => self.vbe_function(),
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
            0x1B => {
                if self.cpu.bx & 0xFFFF == 0 {
                    self.vga_state_information();
                    self.set_al(0x1B);
                }
            }
            _ => return false,
        }
        self.vga_sync_hw_cursor();
        true
    }

    /// What the BIOS of a machine without an EGA writes down about a mode
    fn show_mode_in_bda(&mut self, info: ModeInfo, cursor: u16, port: u16) {
        self.mem_write(BDA_MODE, info.mode);
        self.set_bda_word(BDA_COLS, info.cols as u16);
        self.set_bda_word(BDA_PAGE_SIZE, info.page_size);
        self.set_bda_word(BDA_PAGE_START, 0);
        for i in 0..16 {
            self.mem_write(BDA_CURSOR_POS + i, 0);
        }
        self.set_bda_word(BDA_CURSOR_SHAPE, cursor);
        self.mem_write(BDA_ACTIVE_PAGE, 0);
        self.set_bda_word(BDA_CRTC_PORT, port);
    }

    /// INT 10h AH=00h on a CGA. A mode that it does not have changes nothing.
    fn cga_set_mode(&mut self, mode: u8, clear: bool) {
        let Some(info) = cga_bios::set_mode(&mut self.cpu.memory.cga, mode, clear) else {
            return;
        };
        self.show_mode_in_bda(info, 0x0607, 0x3D4);
        let registers = cga_bios::registers(mode);
        let (control, color) = registers.map_or((0x29, 0x30), |r| (r.mode_control, r.color_select));
        self.mem_write(BDA_MODE_CONTROL, control);
        self.mem_write(BDA_PALETTE, color);
    }

    /// Lines of a character in the graphics modes. The BIOS of a CGA machine has the
    /// first 128; INT 1Fh points at the others (DOS sets it with GRAFTABL).
    fn graphics_glyph(&self, ch: u8, height: u32) -> Vec<u8> {
        if ch < 0x80 || !self.cpu.memory.cga_active() {
            return rom_glyph(ch, height).to_vec();
        }
        let table = (self.bda_word(0x1F * 4 + 2) as u32) << 4;
        let offset = self.bda_word(0x1F * 4).wrapping_add((ch as u16 - 0x80) * 8);
        (0..8)
            .map(|line| self.mem_read(table + offset.wrapping_add(line) as u32))
            .collect()
    }

    /// The character whose pixels are in a text cell of a graphics mode, or 0
    fn graphics_char(&self, page: u8, col: u32, row: u32) -> u8 {
        let height = self.char_height();
        let lines: Vec<u8> = (0..height)
            .map(|dy| {
                (0..8).fold(0, |bits, dx| {
                    let pixel = self.vga_read_pixel(page, col * 8 + dx, row * height + dy);
                    bits << 1 | u8::from(pixel != 0)
                })
            })
            .collect();
        (0..=255)
            .find(|&ch| self.graphics_glyph(ch, height) == lines)
            .unwrap_or(0)
    }

    /// INT 10h AH=00h (AL = mode, bit 7 = keep display memory)
    pub(crate) fn vga_set_mode(&mut self, requested: u8) {
        let mode = requested & 0x7F;
        let clear = requested & 0x80 == 0;
        if let Some(mda) = &mut self.cpu.memory.mda {
            // The BIOS sets the only mode there is, whatever a program asks for.
            mda_bios::set_mode(mda, clear);
            self.show_mode_in_bda(mda_bios::mode_info(), mda_bios::CURSOR, 0x3B4);
            self.mem_write(BDA_MODE_CONTROL, mda_bios::MODE_CONTROL);
            return;
        }
        if self.cpu.memory.cga_active() {
            self.cga_set_mode(mode, clear);
            return;
        }
        let info = if self.vga_port_log.is_some() {
            // Recorded for the CPU: registers now (later steps read them),
            // display memory only through the recorded accesses
            let Some(info) = vga_bios::set_mode_registers(&mut self.cpu.memory.vga, mode) else {
                return;
            };
            let ops =
                vga_bios::mode_port_ops(self.cpu.memory.vga.model(), mode).unwrap_or_default();
            for op in ops
                .into_iter()
                .chain(vga_bios::mode_memory_ops(mode, clear))
            {
                self.vga_log(op);
            }
            if clear {
                vga_bios::clear_geforce(&mut self.cpu.memory.vga, mode);
            }
            info
        } else {
            let Some(info) = vga_bios::set_mode(&mut self.cpu.memory.vga, mode, clear) else {
                return; // Unsupported mode: keep the current one
            };
            info
        };
        if let Some(ports) = self.cpu.memory.voodoo3_port() {
            // The scratch register with their address, which the operating system may change
            let vga = &mut self.cpu.memory.vga;
            let crtc = vga.io_base() + 4;
            vga.io_write(crtc, 0x1C);
            vga.io_write(crtc + 1, (ports >> 8) as u8);
        }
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
        self.set_bda_word(BDA_CRTC_PORT, vga_bios::crtc_port(mode));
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
        self.mem_write(BDA_VGA_FLAGS, if self.is_ega() { 0 } else { 0x51 });
        // Point INT 43h at the graphics font for this mode
        let font = match info.char_height {
            14 => FONT_8X14_OFFSET,
            16 => FONT_8X16_OFFSET,
            _ => FONT_8X8_OFFSET,
        };
        let (segment, font) = self.video_rom_place(font);
        self.set_interrupt_vector(0x43, segment, font);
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
        if self.cpu.memory.vga_active() && h > 8 && s <= 7 && e <= 7 && start & 0x60 == 0 {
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
        if !self.cpu.memory.vga_active()
            || vga.crtc(0x0E) != (loc >> 8) as u8
            || vga.crtc(0x0F) != loc as u8
        {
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
        let glyph = self.graphics_glyph(ch, h);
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

    pub(crate) fn vga_teletype(&mut self, ch: u8, color: u8) {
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
        if let Some(mode) = SvgaMode::from_number(info.mode) {
            // The pitch and the start are as programs set them
            let start = y * self.svga_pitch() + self.svga_start();
            return Some(if mode.is_planar() {
                (start + x / 8, 8)
            } else {
                (start + x * mode.bytes_per_pixel(), 1)
            });
        }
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
        // The memory of a VGA repeats
        let offset_mask = if info.mode < 0x14 { 0xFFFF } else { 0xF_FFFF };
        if self.cpu.memory.cga_active() {
            let shift = (ppb - 1 - x % ppb) * info.bpp as u32;
            let mask = ((1u8 << info.bpp) - 1) << shift;
            let value = color << shift & mask;
            let old = self.cpu.memory.cga.mem_read(addr);
            let new = if color & 0x80 != 0 {
                old ^ value
            } else {
                old & !mask | value
            };
            self.mem_write(0xB8000 + addr, new);
            return;
        }
        let vga = &mut self.cpu.memory.vga;
        if let Some(mode) = SvgaMode::from_number(info.mode).filter(|m| !m.is_planar()) {
            // TODO: The functions have 8 bits for a color, which is all of it in
            // the lowest byte also with more bits per pixel
            for i in 0..mode.bytes_per_pixel() {
                vga.set_packed_byte(addr + i, if i == 0 { color } else { 0 });
            }
            return;
        }
        match info.mode {
            0x13 => {
                let plane = (addr & 3) as usize;
                *vga.plane_byte_mut(plane, (addr & !3) as usize & 0xFFFF) = color;
            }
            0x04 | 0x05 => {
                // Odd/even: even bytes in plane 0, odd bytes in plane 1
                let plane = (addr & 1) as usize;
                let off = (addr & !1) as usize & 0xFFFF;
                let shift = (3 - (x % ppb)) * 2;
                let byte = vga.plane_byte_mut(plane, off);
                let v = (color & 3) << shift;
                if color & 0x80 != 0 {
                    *byte ^= v;
                } else {
                    *byte = (*byte & !(3 << shift)) | v;
                }
            }
            _ => {
                let mask = 0x80u8 >> (x % 8);
                let off = addr as usize & offset_mask;
                let planes = if info.bpp == 1 { 1 } else { 4 };
                for p in 0..planes {
                    let set = color & (1 << p) != 0;
                    let byte = vga.plane_byte_mut(p, off);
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
        // The memory of a VGA repeats
        let offset_mask = if info.mode < 0x14 { 0xFFFF } else { 0xF_FFFF };
        if self.cpu.memory.cga_active() {
            let shift = (ppb - 1 - x % ppb) * info.bpp as u32;
            return self.cpu.memory.cga.mem_read(addr) >> shift & ((1 << info.bpp) - 1);
        }
        let vga = &self.cpu.memory.vga;
        if SvgaMode::from_number(info.mode).is_some_and(|m| !m.is_planar()) {
            return vga.packed_byte(addr);
        }
        match info.mode {
            0x13 => vga.plane_byte((addr & 3) as usize, (addr & !3) as usize & 0xFFFF),
            0x04 | 0x05 => {
                let byte = vga.plane_byte((addr & 1) as usize, (addr & !1) as usize & 0xFFFF);
                (byte >> ((3 - (x % ppb)) * 2)) & 3
            }
            _ => {
                let mask = 0x80u8 >> (x % 8);
                let planes = if info.bpp == 1 { 1 } else { 4 };
                (0..planes).fold(0, |v, p| {
                    if vga.plane_byte(p, addr as usize & offset_mask) & mask != 0 {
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
        if self.cpu.memory.mda.is_some() {
            return;
        }
        if self.cpu.memory.cga_active() {
            self.cpu.memory.cga.io_write(0x3D9, pal);
            return;
        }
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

    pub(crate) fn read_linear(&self, seg: u16, off: u32) -> u8 {
        self.mem_read(((seg as u32) << 4) + (off & 0xFFFF))
    }

    pub(crate) fn write_linear(&mut self, seg: u16, off: u32, v: u8) {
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
        let max_scan = if self.vga_port_log.is_some() {
            vga_bios::mode_crtc(self.mem_read(BDA_MODE) & 0x7F, 9)
        } else {
            self.cpu.memory.vga.crtc(9)
        };
        self.vga_set_crtc(9, (max_scan & 0xE0) | (h - 1));
        self.vga_set_crtc(0x0A, h.saturating_sub(3));
        self.vga_set_crtc(0x0B, h.saturating_sub(2));
        let lines = if self.is_ega() { 350 } else { 400 };
        let rows = (lines / h as u32) as u8;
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
                            *self.cpu.memory.vga.plane_byte_mut(2, off & 0xFFFF) = v;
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
                    0x22 => self.video_rom_place(FONT_8X14_OFFSET),
                    0x23 => self.video_rom_place(FONT_8X8_OFFSET),
                    0x24 => self.video_rom_place(FONT_8X16_OFFSET),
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
                    2 | 5 => self.video_rom_place(FONT_8X14_OFFSET),
                    3 => self.video_rom_place(FONT_8X8_OFFSET),
                    4 => self.video_rom_place(FONT_8X8_OFFSET + 0x400),
                    _ => self.video_rom_place(FONT_8X16_OFFSET),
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
            0x80..=0xAF if self.is_svga() => self.cirrus_function(self.bl()),
            0x30..=0x36 if !self.is_ega() => self.set_al(0x12),
            _ => {}
        }
    }

    /// INT 10h AH=1Bh: 64 bytes about the adapter and its mode at ES:DI.
    /// DISPLAY.SYS of DOS takes the adapter for an EGA without it.
    fn vga_state_information(&mut self) {
        let info = self.vga_mode();
        let mut state = [0u8; 64];
        let (seg, off) = self.video_rom_place(vga_bios::ROM_FUNCTIONALITY);
        state[..2].copy_from_slice(&off.to_le_bytes());
        state[2..4].copy_from_slice(&seg.to_le_bytes());
        // Mode, columns, page, cursors, CRTC port, mode control and palette
        for (i, byte) in state[0x04..0x22].iter_mut().enumerate() {
            *byte = self.mem_read(BDA_MODE + i as u32);
        }
        state[0x22] = self.mem_read(BDA_ROWS) + 1;
        state[0x23] = self.mem_read(BDA_CHAR_HEIGHT);
        state[0x24] = self.mem_read(BDA_CHAR_HEIGHT + 1);
        state[0x25] = 0x08; // VGA with analog color display, no other
        let colors: u16 = match info.mode {
            0x07 | 0x0F => 0, // monochrome
            _ if info.text => 16,
            _ => 1u16 << info.bpp.min(15),
        };
        state[0x27..0x29].copy_from_slice(&colors.to_le_bytes());
        state[0x29] = match info.page_size {
            0 => 1,
            size if info.segment == 0xA000 => (0x1_0000 / size as u32).clamp(1, 8) as u8,
            size => (0x8000 / size as u32).clamp(1, 8) as u8,
        };
        state[0x2A] = match info.height {
            _ if info.text => 2, // 400 lines
            200 => 0,
            350 => 1,
            _ => 3,
        };
        let maps = self.cpu.memory.vga.seq(3);
        state[0x2B] = (maps & 0x03) | (maps & 0x10) >> 2;
        state[0x2C] = (maps & 0x0C) >> 2 | (maps & 0x20) >> 3;
        // Every mode on every display, cursor adapted to the character height
        let blink = self.cpu.memory.vga.attr(0x10) & 0x08 != 0;
        state[0x2D] = 0x11 | (blink as u8) << 5;
        state[0x31] = 3; // 256 KB
        let (es, di) = (self.cpu.es, self.cpu.di);
        for (i, byte) in state.into_iter().enumerate() {
            self.write_linear(es, di.wrapping_add(i as u32), byte);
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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::bus::{PcBus, VideoAdapterType};

    /// A machine with the BIOS and the adapter in a video mode
    fn machine(adapter: VideoAdapterType, mode: u8) -> PcCpu {
        let mut bus = PcBus::new();
        bus.set_video_adapter_type(adapter);
        let model = emu_core::cpu_8086::CpuModel::Intel80286;
        bus.load_bios(&crate::bios::bios_for(model));
        let mut cpu = PcCpu::with_model(bus, model);
        cpu.set_interrupt_vector(0x1F, 0xF000, FONT_8X8_OFFSET + 0x400);
        call(&mut cpu, mode as u32, 0, 0, 0);
        cpu
    }

    fn call(cpu: &mut PcCpu, ax: u32, bx: u32, cx: u32, dx: u32) {
        (cpu.cpu.ax, cpu.cpu.bx) = (ax, bx);
        (cpu.cpu.cx, cpu.cpu.dx) = (cx, dx);
        assert!(cpu.vga_int10h());
    }

    #[test]
    fn a_font_load_for_a_monitor_leaves_text_mode_whatever_the_chip_shows() {
        for adapter in [VideoAdapterType::Vga, VideoAdapterType::Svga] {
            // Windows 98 keeps its startup picture on the screen while a
            // program in a virtual machine is in text mode.
            let mut cpu = machine(adapter, 0x03);
            vga_bios::set_mode_registers(&mut cpu.cpu.memory.vga, 0x13);
            cpu.cpu.memory.vga.set_crtc(9, 0x80);

            cpu.vga_port_log = Some(Vec::new());
            call(&mut cpu, 0x1110, 0x0E00, 256, 0);
            let log = cpu.vga_port_log.take().unwrap();

            let last = |port: u16, index: u8| {
                log.iter().rev().find_map(|op| match *op {
                    IoOp::Out16(p, v) if p == port && v as u8 == index => Some((v >> 8) as u8),
                    _ => None,
                })
            };
            assert_eq!(last(0x3C4, 2), Some(0x03), "planes of text and attributes");
            assert_eq!(last(0x3C4, 4), Some(0x02), "odd and even planes");
            assert_eq!(last(0x3CE, 4), Some(0x00), "read map");
            assert_eq!(last(0x3CE, 5), Some(0x10), "odd and even, not 256 colors");
            assert_eq!(last(0x3CE, 6), Some(0x0E), "text at B8000h, not graphics");
            assert_eq!(last(0x3D4, 9), Some(0x4D), "14 lines, not doubled");
        }
    }

    fn picture(cpu: &mut PcCpu) -> (usize, usize, Vec<u32>) {
        let mut pixels = Vec::new();
        // The cursor is off in some frames
        for _ in 0..9 {
            cpu.cpu.memory.advance_video(16_700_000);
        }
        let (width, height) = cpu.cpu.memory.render(&mut pixels);
        (width, height, pixels)
    }

    #[test]
    fn modes_have_their_sizes() {
        use VideoAdapterType::*;
        for (adapter, mode, size) in [
            (Mda, 0x07, (720, 350)),
            (Hercules, 0x07, (720, 350)),
            (Cga, 0x03, (640, 200)),
            (Cga, 0x04, (640, 200)),
            (Ega, 0x01, (320, 350)),
            (Ega, 0x03, (640, 350)),
            (Ega, 0x04, (320, 200)),
            (Ega, 0x06, (640, 200)),
            (Ega, 0x0D, (320, 200)),
            (Ega, 0x0E, (640, 200)),
            (Ega, 0x10, (640, 350)),
            (Vga, 0x03, (720, 400)),
            (Vga, 0x13, (320, 200)),
        ] {
            let cpu = machine(adapter, mode);
            assert_eq!(cpu.cpu.memory.resolution(), size, "{adapter:?} {mode:02X}");
            assert_eq!(cpu.mem_read(BDA_MODE), mode);
        }
    }

    #[test]
    fn a_mode_the_adapter_does_not_have_changes_nothing() {
        for (adapter, mode) in [(VideoAdapterType::Cga, 0x0D), (VideoAdapterType::Ega, 0x13)] {
            let mut cpu = machine(adapter, 0x03);
            call(&mut cpu, mode, 0, 0, 0);
            call(&mut cpu, 0x0F00, 0, 0, 0);
            assert_eq!(cpu.cpu.ax, 0x5003);
        }
    }

    #[test]
    fn a_monochrome_adapter_is_always_in_its_only_mode() {
        for adapter in [VideoAdapterType::Mda, VideoAdapterType::Hercules] {
            let mut cpu = machine(adapter, 0x07);
            cpu.mem_write(0xB0000, b'x');
            call(&mut cpu, 0x0083, 0, 0, 0); // Mode 3, and keep the memory
            assert_eq!(cpu.mem_read(0xB0000), b'x');
            call(&mut cpu, 0x0003, 0, 0, 0);
            assert_eq!(cpu.mem_read(0xB0000), b' ');
            call(&mut cpu, 0x0F00, 0, 0, 0);
            assert_eq!(cpu.cpu.ax, 0x5007);
            assert_eq!(cpu.bda_word(BDA_CRTC_PORT), 0x3B4);
            assert_eq!(cpu.bda_word(BDA_CURSOR_SHAPE), 0x0B0C);
            // The lines of the cursor are those of the 6845.
            call(&mut cpu, 0x0100, 0, 0x0007, 0);
            let mda = cpu.cpu.memory.mda.as_ref().unwrap();
            assert_eq!([10, 11].map(|register| mda.crtc(register)), [0, 7]);
        }
    }

    #[test]
    fn programs_find_out_which_adapter_there_is() {
        for (adapter, combination, ega_memory) in [
            (VideoAdapterType::Mda, 0x1A00, 0xFF10),
            (VideoAdapterType::Hercules, 0x1A00, 0xFF10),
            (VideoAdapterType::Cga, 0x1A00, 0xFF10),
            (VideoAdapterType::Ega, 0x1A00, 0x0003),
            (VideoAdapterType::ExegaII, 0x1A00, 0x0003),
            (VideoAdapterType::Vga, 0x1A1A, 0x0003),
        ] {
            let mut cpu = machine(adapter, 0x03);
            call(&mut cpu, 0x1A00, 0, 0, 0);
            assert_eq!(cpu.cpu.ax, combination, "{adapter:?}");
            call(&mut cpu, 0x1200, 0xFF10, 0, 0);
            assert_eq!(cpu.cpu.bx, ega_memory, "{adapter:?}");
        }
    }

    #[test]
    fn the_vga_describes_its_mode() {
        let state = |adapter, mode| {
            let mut cpu = machine(adapter, mode);
            (cpu.cpu.es, cpu.cpu.di) = (0x2000, 0x10);
            call(&mut cpu, 0x1B00, 0, 0, 0);
            let state: Vec<u8> = (0..64).map(|i| cpu.mem_read(0x2_0010 + i)).collect();
            (cpu.cpu.ax, state, cpu)
        };
        let (ax, text, cpu) = state(VideoAdapterType::Vga, 0x03);
        assert_eq!(ax, 0x1B1B);
        assert_eq!(text[0x04..0x07], [0x03, 80, 0]);
        assert_eq!(text[0x1E..0x20], [0xD4, 0x03]);
        assert_eq!(text[0x22..0x2B], [25, 16, 0, 8, 0, 16, 0, 8, 2]);
        let word = |at: usize| u16::from_le_bytes([text[at], text[at + 1]]) as u32;
        let functionality = (word(2) << 4) + word(0);
        assert_eq!(cpu.mem_read(functionality), 0xFF);
        assert_eq!(cpu.mem_read(functionality + 7), 0x07);

        let (_, graphics, _) = state(VideoAdapterType::Vga, 0x12);
        assert_eq!(graphics[0x22..0x2B], [30, 16, 0, 8, 0, 16, 0, 1, 3]);
        let (ax, none, _) = state(VideoAdapterType::Ega, 0x03);
        assert_eq!((ax, &none[..]), (0x1B00, &[0; 64][..]));
    }

    #[test]
    fn a_character_in_every_mode_can_be_read_back() {
        for adapter in VideoAdapterType::ALL {
            for mode in (0x00..=0x07).chain(0x0D..=0x13) {
                let mut cpu = machine(adapter, mode);
                if cpu.mem_read(BDA_MODE) != mode {
                    continue;
                }
                call(&mut cpu, 0x0200, 0, 0, 0x0507);
                for ch in [b'A', 0xB1] {
                    call(&mut cpu, 0x0900 | ch as u32, 0x0001, 1, 0);
                    call(&mut cpu, 0x0800, 0, 0, 0);
                    assert_eq!(cpu.cpu.ax as u8, ch, "{adapter:?} {mode:02X}");
                }
            }
        }
    }

    #[test]
    fn pixels_can_be_written_inverted_and_read() {
        for adapter in VideoAdapterType::ALL {
            for (mode, color) in [(0x04, 2), (0x06, 1), (0x10, 0x0B), (0x13, 0x47)] {
                let mut cpu = machine(adapter, mode);
                if cpu.mem_read(BDA_MODE) != mode {
                    continue;
                }
                call(&mut cpu, 0x0C00 | color, 0, 101, 33);
                call(&mut cpu, 0x0D00, 0, 101, 33);
                assert_eq!(cpu.cpu.ax & 0xFF, color, "{adapter:?} {mode:02X}");
                call(&mut cpu, 0x0D00, 0, 100, 33);
                assert_eq!(cpu.cpu.ax & 0xFF, 0);
                let (.., pixels) = picture(&mut cpu);
                assert!(pixels.iter().any(|&p| p != pixels[0]));
                if mode != 0x13 {
                    call(&mut cpu, 0x0C80 | color, 0, 101, 33);
                    call(&mut cpu, 0x0D00, 0, 101, 33);
                    assert_eq!(cpu.cpu.ax & 0xFF, 0);
                }
            }
        }
    }

    #[test]
    fn windows_scroll_both_ways() {
        for adapter in VideoAdapterType::ALL {
            let mut cpu = machine(adapter, 0x03);
            let base = if adapter.is_monochrome() {
                0xB0000
            } else {
                0xB8000
            };
            let cell = |column: u32, row: u32| base + (row * 80 + column) * 2;
            for row in 0..25 {
                cpu.mem_write(cell(3, row), b'a' + row as u8);
                cpu.mem_write(cell(9, row), b'.');
            }
            // Rows 2-10, columns 0-5, two up and then one down
            call(&mut cpu, 0x0602, 0x1E00, 0x0200, 0x0A05);
            assert_eq!(cpu.mem_read(cell(3, 1)), b'b');
            assert_eq!(cpu.mem_read(cell(3, 2)), b'e');
            assert_eq!(cpu.mem_read(cell(3, 10)), b' ');
            assert_eq!(cpu.mem_read(cell(3, 10) + 1), 0x1E);
            assert_eq!(cpu.mem_read(cell(3, 11)), b'l');
            call(&mut cpu, 0x0701, 0x0700, 0x0200, 0x0A05);
            assert_eq!(cpu.mem_read(cell(3, 2)), b' ');
            assert_eq!(cpu.mem_read(cell(3, 3)), b'e');
            assert_eq!(cpu.mem_read(cell(9, 5)), b'.');
        }
    }

    #[test]
    fn writing_a_character_alone_keeps_its_attribute() {
        let mut cpu = machine(VideoAdapterType::Cga, 0x03);
        cpu.mem_write(0xB8001, 0x1F);
        call(&mut cpu, 0x0A58, 0, 2, 0);
        assert_eq!(
            [0, 1, 2].map(|i| cpu.mem_read(0xB8000 + i)),
            [b'X', 0x1F, b'X']
        );
    }

    #[test]
    fn the_cursor_is_seen_where_the_next_character_goes() {
        for (adapter, width) in [
            (VideoAdapterType::Mda, 9),
            (VideoAdapterType::Cga, 8),
            (VideoAdapterType::Ega, 8),
            (VideoAdapterType::Vga, 9),
        ] {
            let mut cpu = machine(adapter, 0x03);
            call(&mut cpu, 0x0200, 0, 0, 0x0304);
            let mut lit = Vec::new();
            for _ in 0..4 {
                let (columns, _, pixels) = picture(&mut cpu);
                let first = pixels.iter().position(|&p| p != 0xFF00_0000);
                lit.extend(
                    first.map(|i| (i % columns, i / columns / (pixels.len() / columns / 25))),
                );
            }
            assert!(lit.contains(&(4 * width, 3)), "{adapter:?} {lit:?}");
        }
    }

    #[test]
    fn palettes_of_the_four_color_mode() {
        let mut cpu = machine(VideoAdapterType::Cga, 0x04);
        call(&mut cpu, 0x0C03, 0, 0, 0);
        assert_eq!(picture(&mut cpu).2[0], 0xFFFF_FFFF);
        call(&mut cpu, 0x0B00, 0x0100, 0, 0);
        call(&mut cpu, 0x0B00, 0x0001, 0, 0);
        let (.., pixels) = picture(&mut cpu);
        assert_eq!((pixels[0], pixels[2]), (0xFFAA_5500, 0xFF00_00AA));
    }
}

//! Texas Instruments TMS9918A Video Display Processor
//!
//! The TMS9918A is a graphics chip used in multiple systems:
//! - Sega SG-1000
//! - ColecoVision
//! - Sega SC-3000
//! - MSX (original)
//! - TI-99/4A
//!
//! # Features
//! - 256×192 pixel resolution
//! - 16 color palette
//! - 4 graphics modes (Text, Graphics I, Graphics II, Multicolor)
//! - 32 hardware sprites (4 per scanline)
//! - Tilemap-based background rendering
//! - Frame interrupts

use crate::logging::{log, LogCategory, LogLevel};
use crate::renderer::Renderer;
use crate::types::Frame;

/// Scanlines per frame of the TMS9918A/TMS9928A (NTSC)
pub const LINES_PER_FRAME: u16 = 262;
/// Scanlines per frame of the TMS9929A (PAL)
pub const LINES_PER_FRAME_PAL: u16 = 313;
/// Active display lines
pub const ACTIVE_LINES: u16 = 192;

/// Display modes, selected by the M1 and M2 bits
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Mode {
    Graphics,
    Multicolor,
    Text,
    TextAndMulticolor,
}

/// TMS9918A VDP state and rendering
pub struct Tms9918a {
    // Video RAM (16KB)
    vram: [u8; 0x4000],

    // VDP registers (8 registers)
    registers: [u8; 8],

    // Internal state
    address_register: u16,
    read_ahead_buffer: u8,
    write_latch: bool,
    read_mode: bool,

    // Rendering
    frame: Frame,

    // Interrupts
    frame_interrupt_pending: bool,

    // Sprite flags
    sprite_overflow: bool,
    sprite_collision: bool,
    fifth_sprite_number: u8,

    // Current scanline
    scanline: u16,
    lines_per_frame: u16,

    // TMS9918A color palette (16 colors, ARGB8888 format)
    palette: [u32; 16],
}

impl Tms9918a {
    /// Create a new TMS9918A VDP
    pub fn new() -> Self {
        Self {
            vram: [0; 0x4000],
            registers: [0; 8],
            address_register: 0,
            read_ahead_buffer: 0,
            write_latch: false,
            read_mode: false,
            frame: Frame::new(256, 192),
            frame_interrupt_pending: false,
            sprite_overflow: false,
            sprite_collision: false,
            fifth_sprite_number: 31,
            scanline: 0,
            lines_per_frame: LINES_PER_FRAME,
            palette: [
                // TMS9918A standard palette (ARGB8888)
                0xFF000000, // 0: Transparent
                0xFF000000, // 1: Black
                0xFF21C842, // 2: Medium Green
                0xFF5EDC78, // 3: Light Green
                0xFF5455ED, // 4: Dark Blue
                0xFF7D76FC, // 5: Light Blue
                0xFFD4524D, // 6: Dark Red
                0xFF42EBF5, // 7: Cyan
                0xFFFC5554, // 8: Medium Red
                0xFFFF7978, // 9: Light Red
                0xFFD4C154, // A: Dark Yellow
                0xFFE6CE80, // B: Light Yellow
                0xFF21B03B, // C: Dark Green
                0xFFC95BBA, // D: Magenta
                0xFFCCCCCC, // E: Gray
                0xFFFFFFFF, // F: White
            ],
        }
    }

    /// Write to VDP control port
    pub fn write_control(&mut self, data: u8) {
        if !self.write_latch {
            // First byte - lower 8 bits of address
            self.address_register = (self.address_register & 0x3F00) | data as u16;
            self.write_latch = true;
        } else {
            // Second byte - determines mode
            self.write_latch = false;

            if (data & 0x80) != 0 {
                // Register write (bit 7 = 1)
                let reg = data & 0x07;
                let value = (self.address_register & 0xFF) as u8;
                self.registers[reg as usize] = value;
                log(LogCategory::PPU, LogLevel::Debug, || {
                    format!("TMS9918A: Register R{} = ${:02X}", reg, value)
                });
                self.read_mode = false;
            }

            // The address register is loaded in both cases, so a register write
            // also moves the VRAM pointer
            self.address_register = (self.address_register & 0x00FF) | ((data as u16 & 0x3F) << 8);

            if (data & 0x80) == 0 {
                // Bit 6 determines read/write mode
                self.read_mode = (data & 0x40) == 0;

                // If entering read mode, fill read-ahead buffer
                if self.read_mode {
                    self.read_ahead_buffer = self.read_vram(self.address_register as usize);
                    self.address_register = self.address_register.wrapping_add(1) & 0x3FFF;
                }
            }
        }
    }

    /// Write to VDP data port
    pub fn write_data(&mut self, data: u8) {
        self.write_latch = false;
        self.read_mode = false;

        // Write to VRAM. The TMS9918A also latches the written byte into the
        // read-ahead buffer, so a following data read returns it.
        let address = self.vram_address(self.address_register as usize);
        self.vram[address] = data;
        self.read_ahead_buffer = data;
        self.address_register = self.address_register.wrapping_add(1) & 0x3FFF;
    }

    /// Read from VDP data port
    pub fn read_data(&mut self) -> u8 {
        self.write_latch = false;

        // Return buffered value
        let value = self.read_ahead_buffer;

        // Read next byte into buffer
        self.read_ahead_buffer = self.read_vram(self.address_register as usize);
        self.address_register = self.address_register.wrapping_add(1) & 0x3FFF;

        value
    }

    /// Read from VDP status port
    pub fn read_status(&mut self) -> u8 {
        self.write_latch = false;
        let mut status = 0;

        // Bit 7: Frame interrupt pending
        if self.frame_interrupt_pending {
            status |= 0x80;
        }

        // Bit 6: 5th sprite flag (sprite overflow)
        if self.sprite_overflow {
            status |= 0x40;
        }

        // Bit 5: Sprite collision
        if self.sprite_collision {
            status |= 0x20;
        }

        // Bits 4-0: 5th sprite number
        // Contains the number of the first sprite that caused overflow (or 31 if no overflow)
        status |= self.fifth_sprite_number & 0x1F;

        // Reading the status register clears F, 5S and C
        self.frame_interrupt_pending = false;
        self.sprite_overflow = false;
        self.sprite_collision = false;

        status
    }

    /// Select the number of scanlines per frame: [`LINES_PER_FRAME`] or
    /// [`LINES_PER_FRAME_PAL`]
    pub fn set_lines_per_frame(&mut self, lines: u16) {
        self.lines_per_frame = lines;
        self.scanline %= lines;
    }

    /// Memory cell behind a VRAM address.
    ///
    /// R1 bit 7 selects how addresses are split into DRAM rows and columns. With
    /// the bit clear (4K chips) other cells of the 16K chips are reached, so data
    /// written before the bit is set seems to move.
    fn vram_address(&self, address: usize) -> usize {
        if self.registers[1] & 0x80 != 0 {
            address & 0x3FFF
        } else {
            (address & 0x203F) | ((address >> 6) & 0x40) | ((address & 0x0FC0) << 1)
        }
    }

    #[inline]
    fn read_vram(&self, address: usize) -> u8 {
        self.vram[self.vram_address(address)]
    }

    /// Advance the VDP to `scanline` (counted from the first active line).
    ///
    /// Every active-display line that is passed is rendered with the VDP state
    /// at that moment, so register/VRAM changes mid-frame and the sprite status
    /// flags behave as on hardware. The frame flag (status bit 7) is set when
    /// the beam leaves the active display (start of line 192), regardless of
    /// the interrupt-enable bit; see [`Self::interrupt_line`].
    pub fn set_scanline(&mut self, scanline: u16) {
        let target = scanline % self.lines_per_frame;
        while self.scanline != target {
            if self.scanline < ACTIVE_LINES {
                self.render_scanline(self.scanline as u8);
            }
            self.scanline = (self.scanline + 1) % self.lines_per_frame;
            if self.scanline == ACTIVE_LINES {
                self.frame_interrupt_pending = true;
            }
        }
    }

    /// Color around the picture, as ARGB
    pub fn backdrop_color(&self) -> u32 {
        self.color(0)
    }

    /// Video RAM and registers
    pub fn memory(&self) -> (&[u8], &[u8]) {
        (&self.vram, &self.registers)
    }

    /// Current scanline of the VDP
    pub fn scanline(&self) -> u16 {
        self.scanline
    }

    /// Render the full frame at once (all 192 active lines).
    ///
    /// Systems that drive the VDP with [`Self::set_scanline`] do not need this;
    /// it is kept for tests and tools that only want a picture of VRAM.
    pub fn render_frame(&mut self) {
        for line in 0..ACTIVE_LINES as u8 {
            self.render_scanline(line);
        }
    }

    /// Frame flag (status bit 7) is set
    pub fn frame_interrupt_pending(&self) -> bool {
        self.frame_interrupt_pending
    }

    /// State of the /INT output pin: frame flag set and interrupts enabled (R1 bit 5).
    ///
    /// The pin is level-triggered. On the SG-1000 it drives the Z80 /INT line; on the
    /// ColecoVision it drives /NMI, which is edge-triggered by the CPU.
    pub fn interrupt_line(&self) -> bool {
        self.frame_interrupt_pending && (self.registers[1] & 0x20) != 0
    }

    /// Clear frame interrupt flag (used when interrupt is acknowledged)
    pub fn clear_frame_interrupt(&mut self) {
        self.frame_interrupt_pending = false;
    }

    /// Get tile viewer data for debugging (returns VRAM, palette, and register data)
    pub fn get_tile_viewer_data(&self) -> (Vec<u8>, Vec<u32>, Vec<u8>) {
        (
            self.vram.to_vec(),
            self.palette.to_vec(),
            self.registers.to_vec(),
        )
    }

    /// Get VDP state for save state
    pub fn get_state(&self) -> serde_json::Value {
        serde_json::json!({
            "vram": self.vram.to_vec(),
            "registers": self.registers.to_vec(),
            "address_register": self.address_register,
            "read_ahead_buffer": self.read_ahead_buffer,
            "write_latch": self.write_latch,
            "read_mode": self.read_mode,
            "frame_interrupt_pending": self.frame_interrupt_pending,
            "sprite_overflow": self.sprite_overflow,
            "sprite_collision": self.sprite_collision,
            "fifth_sprite_number": self.fifth_sprite_number,
            "scanline": self.scanline,
            "frame": self.frame,
        })
    }

    /// Set VDP state from save state
    pub fn set_state(&mut self, state: &serde_json::Value) -> Result<(), serde_json::Error> {
        macro_rules! load_u8 {
            ($state:expr, $field:literal, $target:expr) => {
                if let Some(val) = $state.get($field).and_then(|v| v.as_u64()) {
                    $target = val as u8;
                }
            };
        }

        macro_rules! load_u16 {
            ($state:expr, $field:literal, $target:expr) => {
                if let Some(val) = $state.get($field).and_then(|v| v.as_u64()) {
                    $target = val as u16;
                }
            };
        }

        macro_rules! load_bool {
            ($state:expr, $field:literal, $target:expr) => {
                if let Some(val) = $state.get($field).and_then(|v| v.as_bool()) {
                    $target = val;
                }
            };
        }

        // The lines drawn so far (states from before December 2026 lack them)
        if let Some(frame) = state.get("frame") {
            use serde::de::{Deserialize, Error};
            let frame = Frame::deserialize(frame)?;
            if (frame.width, frame.height) != (256, 192) || frame.pixels.len() != 256 * 192 {
                return Err(serde_json::Error::custom("the picture has the wrong size"));
            }
            self.frame = frame;
        }

        // Load VRAM
        if let Some(vram) = state.get("vram").and_then(|v| v.as_array()) {
            for (i, val) in vram.iter().enumerate() {
                if i >= self.vram.len() {
                    break;
                }
                if let Some(byte) = val.as_u64() {
                    self.vram[i] = byte as u8;
                }
            }
        }

        // Load registers
        if let Some(registers) = state.get("registers").and_then(|v| v.as_array()) {
            for (i, val) in registers.iter().enumerate() {
                if i >= self.registers.len() {
                    break;
                }
                if let Some(byte) = val.as_u64() {
                    self.registers[i] = byte as u8;
                }
            }
        }

        load_u16!(state, "address_register", self.address_register);
        load_u8!(state, "read_ahead_buffer", self.read_ahead_buffer);
        load_bool!(state, "write_latch", self.write_latch);
        load_bool!(state, "read_mode", self.read_mode);
        load_bool!(
            state,
            "frame_interrupt_pending",
            self.frame_interrupt_pending
        );
        load_bool!(state, "sprite_overflow", self.sprite_overflow);
        load_bool!(state, "sprite_collision", self.sprite_collision);
        load_u8!(state, "fifth_sprite_number", self.fifth_sprite_number);
        load_u16!(state, "scanline", self.scanline);
        self.scanline %= self.lines_per_frame;

        Ok(())
    }

    /// Resolve a 4-bit colour code to ARGB; colour 0 (transparent) shows the backdrop (R7 low nibble)
    #[inline]
    fn color(&self, code: u8) -> u32 {
        let code = code & 0x0F;
        if code == 0 {
            self.palette[(self.registers[7] & 0x0F) as usize]
        } else {
            self.palette[code as usize]
        }
    }

    /// Render a single scanline
    fn render_scanline(&mut self, line: u8) {
        // Bit 6 of register 1 is the blank bit (0=display blanked, 1=display enabled)
        let display_enabled = (self.registers[1] & 0x40) != 0;

        // Clear scanline to backdrop color (register 7, lower 4 bits)
        let backdrop_color = self.color(0);
        let line_offset = (line as usize) * 256;
        self.frame.pixels[line_offset..line_offset + 256].fill(backdrop_color);

        if display_enabled {
            let mode = self.mode();
            match mode {
                Mode::Graphics => self.render_graphics(line, line_offset),
                Mode::Multicolor => self.render_multicolor(line, line_offset),
                Mode::Text => self.render_text(line, line_offset),
                Mode::TextAndMulticolor => self.render_text_and_multicolor(line_offset),
            }

            // The text modes have no sprites
            if matches!(mode, Mode::Graphics | Mode::Multicolor) {
                self.render_sprites(line, line_offset);
            }
        }
    }

    /// Display mode without the M3 bit, which only affects table addressing
    fn mode(&self) -> Mode {
        let m1 = (self.registers[1] & 0x10) != 0;
        let m2 = (self.registers[1] & 0x08) != 0;
        match (m1, m2) {
            (false, false) => Mode::Graphics,
            (false, true) => Mode::Multicolor,
            (true, false) => Mode::Text,
            (true, true) => Mode::TextAndMulticolor,
        }
    }

    /// M3 bit: split the pattern and color tables in thirds of the screen
    fn thirds(&self) -> bool {
        (self.registers[0] & 0x02) != 0
    }

    /// Address of the 8 pattern bytes for a name in a given character row.
    ///
    /// With M3 set, each third of the screen selects its own 256 patterns. R4 bit
    /// 2 is then the table half and the lower bits are ANDed with the third (a
    /// hardware quirk that games rely on; the usual value is R4=$03).
    fn pattern_address(&self, name: usize, row: usize) -> usize {
        let r4 = self.registers[4] as usize;
        if self.thirds() {
            ((r4 & 0x04) << 11) | (((row >> 3) & r4 & 0x03) << 11) | (name << 3)
        } else {
            ((r4 & 0x07) << 11) | (name << 3)
        }
    }

    /// Draw one 8-pixel pattern row in two colours
    #[inline]
    fn draw_pattern_row(&mut self, x0: usize, line_offset: usize, pattern: u8, fg: u32, bg: u32) {
        for bit in 0..8 {
            let on = (pattern & (0x80 >> bit)) != 0;
            self.frame.pixels[line_offset + x0 + bit] = if on { fg } else { bg };
        }
    }

    /// Render Graphics I, or Graphics II if M3 is set
    fn render_graphics(&mut self, line: u8, line_offset: usize) {
        let name_table_base = ((self.registers[2] & 0x0F) as usize) << 10;
        let r3 = self.registers[3] as usize;
        let tile_row = (line / 8) as usize;
        let pattern_row = (line % 8) as usize;

        for tile_col in 0..32 {
            let name = self.read_vram(name_table_base + tile_row * 32 + tile_col) as usize;
            let color_address = if self.thirds() {
                // One color byte per pattern row. R3 bit 7 is the table half; the
                // other bits are ANDed with the character index.
                let index = (tile_row >> 3) << 8 | name;
                ((r3 & 0x80) << 6) | ((index & ((r3 & 0x7F) << 3 | 0x07)) << 3) | pattern_row
            } else {
                // One color byte per group of 8 patterns
                (r3 << 6) + (name >> 3)
            };
            let color_byte = self.read_vram(color_address);
            let fg = self.color(color_byte >> 4);
            let bg = self.color(color_byte);
            let pattern = self.read_vram(self.pattern_address(name, tile_row) + pattern_row);
            self.draw_pattern_row(tile_col * 8, line_offset, pattern, fg, bg);
        }
    }

    /// Render Text mode (40×24, 6×8 characters, 8-pixel borders left and right)
    fn render_text(&mut self, line: u8, line_offset: usize) {
        let name_table_base = ((self.registers[2] & 0x0F) as usize) << 10;
        let fg = self.color(self.registers[7] >> 4);
        let bg = self.color(self.registers[7]);
        let tile_row = (line / 8) as usize;
        let pattern_row = (line % 8) as usize;

        for char_col in 0..40 {
            let name = self.read_vram(name_table_base + tile_row * 40 + char_col) as usize;
            let pattern = self.read_vram(self.pattern_address(name, tile_row) + pattern_row);
            for bit in 0..6 {
                let on = (pattern & (0x80 >> bit)) != 0;
                self.frame.pixels[line_offset + 8 + char_col * 6 + bit] = if on { fg } else { bg };
            }
        }
    }

    /// Render Multicolor mode (64×48 blocks of 4×4 pixels)
    fn render_multicolor(&mut self, line: u8, line_offset: usize) {
        let name_table_base = ((self.registers[2] & 0x0F) as usize) << 10;
        let tile_row = (line / 8) as usize;
        // Each name row uses 2 pattern bytes, selected by (row & 3)
        let byte_in_pattern = (tile_row & 3) * 2 + ((line % 8) / 4) as usize;

        for tile_col in 0..32 {
            let name = self.read_vram(name_table_base + tile_row * 32 + tile_col) as usize;
            let colors = self.read_vram(self.pattern_address(name, tile_row) + byte_in_pattern);
            let left = self.color(colors >> 4);
            let right = self.color(colors);
            let x = line_offset + tile_col * 8;
            self.frame.pixels[x..x + 4].fill(left);
            self.frame.pixels[x + 4..x + 8].fill(right);
        }
    }

    /// M1 and M2 together (undocumented) show stripes: 4 pixels of text color and
    /// 2 of background, whatever is in VRAM
    fn render_text_and_multicolor(&mut self, line_offset: usize) {
        let fg = self.color(self.registers[7] >> 4);
        for char_col in 0..40 {
            let x = line_offset + 8 + char_col * 6;
            self.frame.pixels[x..x + 4].fill(fg);
        }
    }

    /// Render sprites on one line
    ///
    /// Sprite 0 has the highest priority. Only the first 4 sprites on a line are
    /// shown; the 5th sets the 5S flag and its number. Collision (C flag) is set
    /// when two shown sprites have overlapping pattern pixels, also for sprites
    /// with transparent colour 0.
    fn render_sprites(&mut self, line: u8, line_offset: usize) {
        let sprite_attr_base = ((self.registers[5] & 0x7F) as usize) << 7;
        let sprite_pattern_base = ((self.registers[6] & 0x07) as usize) << 11;
        let size16 = (self.registers[1] & 0x02) != 0;
        let mag: i16 = if (self.registers[1] & 0x01) != 0 {
            2
        } else {
            1
        };
        let pixels_wide: i16 = if size16 { 16 } else { 8 };
        let height = pixels_wide * mag;

        // occupied: any sprite pattern pixel (for collision)
        // drawn: an opaque pixel of a higher-priority sprite (for priority)
        let mut occupied = [false; 256];
        let mut drawn = [false; 256];
        let mut shown = 0;
        let line_i16 = line as i16;
        let mut last_sprite = 31u8;

        for sprite_num in 0..32usize {
            let attr_addr = sprite_attr_base + sprite_num * 4;
            let y_raw = self.read_vram(attr_addr);
            if y_raw == 0xD0 {
                last_sprite = sprite_num as u8;
                break;
            }
            last_sprite = sprite_num as u8;

            // Sprite is displayed one line below its Y value; values past $D0 wrap above the top
            let y_top = if y_raw > 0xD0 {
                y_raw as i16 - 256
            } else {
                y_raw as i16
            } + 1;
            if line_i16 < y_top || line_i16 >= y_top + height {
                continue;
            }

            if shown == 4 {
                if !self.sprite_overflow {
                    self.sprite_overflow = true;
                    self.fifth_sprite_number = sprite_num as u8;
                }
                break;
            }
            shown += 1;

            let x_raw = self.read_vram(attr_addr + 1) as i16;
            let pattern_num = self.read_vram(attr_addr + 2) as usize;
            let attr = self.read_vram(attr_addr + 3);
            let x_start = if attr & 0x80 != 0 { x_raw - 32 } else { x_raw };
            let color_code = attr & 0x0F;
            let color = self.palette[color_code as usize];

            let row = ((line_i16 - y_top) / mag) as usize;
            let pattern_addr = if size16 {
                sprite_pattern_base + (pattern_num & 0xFC) * 8 + row
            } else {
                sprite_pattern_base + pattern_num * 8 + row
            };
            // 16×16: left column at +0..15, right column at +16..31
            let bits: u16 = if size16 {
                ((self.read_vram(pattern_addr) as u16) << 8)
                    | self.read_vram(pattern_addr + 16) as u16
            } else {
                (self.read_vram(pattern_addr) as u16) << 8
            };

            for px in 0..pixels_wide {
                if bits & (0x8000 >> px) == 0 {
                    continue;
                }
                for m in 0..mag {
                    let x = x_start + px * mag + m;
                    if !(0..256).contains(&x) {
                        continue;
                    }
                    let xi = x as usize;
                    if occupied[xi] {
                        self.sprite_collision = true;
                    }
                    occupied[xi] = true;
                    if color_code != 0 && !drawn[xi] {
                        drawn[xi] = true;
                        self.frame.pixels[line_offset + xi] = color;
                    }
                }
            }
        }

        if !self.sprite_overflow {
            self.fifth_sprite_number = last_sprite;
        }
    }
}

impl Default for Tms9918a {
    fn default() -> Self {
        Self::new()
    }
}

impl Renderer for Tms9918a {
    fn get_frame(&self) -> &Frame {
        &self.frame
    }

    fn clear(&mut self, color: u32) {
        self.frame.pixels.fill(color);
    }

    fn reset(&mut self) {
        let lines_per_frame = self.lines_per_frame;
        *self = Self::new();
        self.lines_per_frame = lines_per_frame;
    }

    fn resize(&mut self, _width: u32, _height: u32) {
        // TMS9918A has fixed resolution
    }

    fn name(&self) -> &str {
        "TMS9918A VDP"
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn set_reg(vdp: &mut Tms9918a, reg: u8, value: u8) {
        vdp.write_control(value);
        vdp.write_control(0x80 | reg);
    }

    fn write_vram(vdp: &mut Tms9918a, addr: u16, data: &[u8]) {
        vdp.write_control(addr as u8);
        vdp.write_control(0x40 | (addr >> 8) as u8);
        for &b in data {
            vdp.write_data(b);
        }
    }

    /// Graphics II with the usual R3=$FF / R4=$03 and tables at $2000 / $0000
    fn graphics_ii() -> Tms9918a {
        let mut vdp = Tms9918a::new();
        set_reg(&mut vdp, 0, 0x02);
        set_reg(&mut vdp, 1, 0xC0);
        set_reg(&mut vdp, 2, 0x0E); // names $3800
        set_reg(&mut vdp, 3, 0xFF); // colors $2000
        set_reg(&mut vdp, 4, 0x03); // patterns $0000
        set_reg(&mut vdp, 5, 0x76); // sprite attributes $3B00
        set_reg(&mut vdp, 6, 0x03); // sprite patterns $1800
        set_reg(&mut vdp, 7, 0x01);
        write_vram(&mut vdp, 0x3B00, &[0xD0]);
        vdp
    }

    #[test]
    fn graphics_ii_uses_per_third_tables() {
        let mut vdp = graphics_ii();
        // Name 0 in the middle third (row 8) uses pattern/colour 256 + 0
        write_vram(&mut vdp, 0x0800, &[0xF0]); // pattern 256, row 0
        write_vram(&mut vdp, 0x2800, &[0xF4]); // colour 256, row 0: white on dark blue
        vdp.render_frame();
        let px = &vdp.get_frame().pixels[64 * 256..];
        assert_eq!(px[0], vdp.palette[15]);
        assert_eq!(px[4], vdp.palette[4]);
    }

    #[test]
    fn graphics_ii_masks_from_r3_r4() {
        let mut vdp = graphics_ii();
        // R4 = $00 masks the pattern index to 0-255 for all thirds
        set_reg(&mut vdp, 4, 0x00);
        write_vram(&mut vdp, 0x0000, &[0xFF]);
        write_vram(&mut vdp, 0x2800, &[0xF1]);
        vdp.render_frame();
        assert_eq!(vdp.get_frame().pixels[64 * 256], vdp.palette[15]);
    }

    #[test]
    fn sprite_zero_has_priority_and_collision_is_flagged() {
        let mut vdp = graphics_ii();
        // Two overlapping 8×8 sprites, Y=9 -> first line 10
        write_vram(&mut vdp, 0x3B00, &[9, 20, 0, 0x0F, 9, 20, 0, 0x08, 0xD0]);
        write_vram(&mut vdp, 0x1800, &[0xFF; 8]);
        vdp.render_frame();
        let frame = vdp.get_frame();
        assert_eq!(frame.pixels[10 * 256 + 20], vdp.palette[15]);
        assert_ne!(frame.pixels[9 * 256 + 20], vdp.palette[15]);
        let status = vdp.read_status();
        assert_ne!(status & 0x20, 0, "collision flag");
        assert_eq!(vdp.read_status() & 0x20, 0, "status read clears flags");
    }

    #[test]
    fn sprite_16x16_quadrant_layout() {
        let mut vdp = graphics_ii();
        set_reg(&mut vdp, 1, 0xC2); // 16×16 sprites
        write_vram(&mut vdp, 0x3B00, &[0xFF, 0, 4, 0x0F, 0xD0]); // Y=$FF -> line 0
                                                                 // Pattern 4: bytes 0-15 left column, 16-31 right column; only right-bottom set
        let mut pat = [0u8; 32];
        pat[24] = 0x80; // right column, row 8
        write_vram(&mut vdp, 0x1800 + 4 * 8, &pat);
        vdp.render_frame();
        let frame = vdp.get_frame();
        assert_eq!(frame.pixels[8 * 256 + 8], vdp.palette[15]);
        assert_ne!(frame.pixels[8 * 256], vdp.palette[15]);
    }

    #[test]
    fn frame_flag_set_at_line_192_and_int_needs_enable() {
        let mut vdp = graphics_ii();
        vdp.set_scanline(191);
        assert!(!vdp.frame_interrupt_pending());
        vdp.set_scanline(192);
        assert!(vdp.frame_interrupt_pending());
        assert!(!vdp.interrupt_line(), "IE off");
        set_reg(&mut vdp, 1, 0xE0);
        assert!(vdp.interrupt_line());
        vdp.read_status();
        assert!(!vdp.interrupt_line());
    }

    #[test]
    fn register_write_moves_the_vram_pointer() {
        let mut vdp = graphics_ii();
        set_reg(&mut vdp, 7, 0x34); // Pointer: $0734
        vdp.write_data(0x5A);
        assert_eq!(vdp.read_vram(0x0734), 0x5A);
    }

    #[test]
    fn address_split_for_4k_memory_moves_data() {
        let mut vdp = graphics_ii();
        set_reg(&mut vdp, 1, 0x00);
        write_vram(&mut vdp, 0x1041, &[0xA5]); // A12, A6 and A0
        assert_eq!(vdp.read_vram(0x1041), 0xA5);
        set_reg(&mut vdp, 1, 0x80);
        assert_eq!(vdp.read_vram(0x00C1), 0xA5);
        // Every cell is still reachable
        set_reg(&mut vdp, 1, 0x00);
        let mut seen = vec![false; 0x4000];
        for address in 0..0x4000 {
            seen[vdp.vram_address(address)] = true;
        }
        assert!(seen.iter().all(|&s| s));
    }

    #[test]
    fn text_mode_with_m3_uses_thirds() {
        let mut vdp = graphics_ii();
        set_reg(&mut vdp, 1, 0xD0);
        set_reg(&mut vdp, 7, 0xF4);
        write_vram(&mut vdp, 0x0800, &[0x80]); // Name 0, middle third
        vdp.render_frame();
        let px = &vdp.get_frame().pixels;
        assert_eq!(px[64 * 256 + 8], vdp.palette[15]);
        assert_eq!(px[8], vdp.palette[4]);
    }

    #[test]
    fn m1_and_m2_together_show_stripes() {
        let mut vdp = graphics_ii();
        set_reg(&mut vdp, 1, 0xD8);
        set_reg(&mut vdp, 7, 0xF4);
        vdp.render_frame();
        let row: Vec<bool> = vdp.get_frame().pixels[..256]
            .iter()
            .map(|&p| p == vdp.palette[15])
            .collect();
        assert_eq!(
            row[7..15],
            [false, true, true, true, true, false, false, true]
        );
        assert!(!row[248]);
    }

    #[test]
    fn pal_frame_has_313_lines() {
        let mut vdp = graphics_ii();
        vdp.set_lines_per_frame(LINES_PER_FRAME_PAL);
        vdp.set_scanline(312);
        assert_eq!(vdp.scanline(), 312);
        vdp.reset();
        vdp.set_scanline(300);
        assert_eq!(vdp.scanline(), 300);
    }
}

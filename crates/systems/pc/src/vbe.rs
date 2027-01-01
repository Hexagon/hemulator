//! INT 10h services of the BIOSes of the GD5446, GeForce 3 and Voodoo3 beyond those of a
//! VGA BIOS: the VESA BIOS Extension (AH=4Fh), and the functions of the GD5446
//! (AH=12h, BL=80h and up)
//!
//! Not implemented: saving the state (4F04h), the protected mode interface
//! (4F0Ah) and, with the GD5446, DDC (4F15h). They fail as the standard says.
//!
//! # References
//! - VESA BIOS Extension (VBE) Core Functions 2.0
//! - VESA BIOS Extension/Display Data Channel (VBE/DDC) 1.1
//! - Cirrus Logic, CL-GD5446 Technical Reference Manual, appendix C3

use crate::bios_io::IoOp;
use crate::cpu::PcCpu;
use crate::geforce_bios;
use crate::svga_bios::{self, SvgaMode};
use crate::vga_bios;
use crate::vga_int10::BDA_MODE;
use crate::voodoo3_bios;
use emu_core::vga::Model;

/// AX: the function is there and worked
const OK: u32 = 0x004F;
/// AX: it is there and failed
const FAILED: u32 = 0x014F;

impl PcCpu {
    /// Write a register of the sequencer (3C4h), the graphics controller
    /// (3CEh) or the CRT controller (3D4h)
    fn svga_write(&mut self, port: u16, index: u8, v: u8) {
        self.cpu.memory.vga.io_write(port, index);
        self.cpu.memory.vga.io_write(port + 1, v);
        self.vga_log(IoOp::Out16(port, u16::from_le_bytes([index, v])));
    }

    fn svga_read(&mut self, port: u16, index: u8) -> u8 {
        let vga = &mut self.cpu.memory.vga;
        let before = vga.io_read(port);
        vga.io_write(port, index);
        let v = vga.io_read(port + 1);
        vga.io_write(port, before);
        v
    }

    fn svga_mode(&self) -> Option<&'static SvgaMode> {
        SvgaMode::from_number(self.mem_read(BDA_MODE) & 0x7F)
    }

    fn is_geforce(&self) -> bool {
        self.cpu.memory.vga.model() == Model::Nv20
    }

    /// Bytes of display memory
    fn svga_memory(&self) -> u32 {
        svga_bios::memory_size(self.cpu.memory.vga.model())
    }

    /// 64 KB blocks of it
    fn memory_blocks(&self) -> u16 {
        (self.svga_memory() >> 16) as u16
    }

    /// Set a register in the memory range of the GeForce 3, through its ports
    fn geforce_write(&mut self, register: u32, v: u32) {
        for op in geforce_bios::register_ops(0x3D4, register, v) {
            if let IoOp::Out16(port, v) = op {
                let [low, high] = v.to_le_bytes();
                self.cpu.memory.vga.io_write(port, low);
                self.cpu.memory.vga.io_write(port + 1, high);
            }
            self.vga_log(op);
        }
    }

    fn geforce_read(&self, register: u32) -> u32 {
        let vga = &self.cpu.memory.vga;
        u32::from_le_bytes([0, 1, 2, 3].map(|i| vga.nv_register_read(register + i)))
    }

    /// Bytes from a line to the next, in a plane if there are planes
    pub(crate) fn svga_pitch(&self) -> u32 {
        let unit = match self.svga_mode() {
            Some(mode) if !mode.is_planar() => 8,
            _ => 2,
        };
        self.cpu.memory.vga.line_offset() * unit
    }

    /// Address of the first byte on the screen
    pub(crate) fn svga_start(&self) -> u32 {
        let unit = match self.svga_mode() {
            Some(mode) if !mode.is_planar() => 4,
            _ => 1,
        };
        self.cpu.memory.vga.start_address() * unit
    }

    // ------------------------------------------------------------------
    // VESA
    // ------------------------------------------------------------------

    /// INT 10h AH=4Fh
    pub(crate) fn vbe_function(&mut self) {
        let status = match self.al() {
            0x00 => self.vbe_info(),
            0x01 => self.vbe_mode_info(),
            0x02 => self.vbe_set_mode(self.cpu.bx as u16),
            0x03 => {
                let number = self.mem_read(BDA_MODE) & 0x7F;
                let mode = SvgaMode::from_number(number).map_or(number as u16, |m| m.vesa);
                self.cpu.bx = mode as u32;
                true
            }
            0x05 => self.vbe_window(),
            0x06 => self.vbe_line_length(),
            0x07 => self.vbe_display_start(),
            0x08 => self.vbe_palette_width(),
            0x09 => self.vbe_palette(),
            0x10 => match self.bl() {
                // Power management 1.0: only on
                0x00 => {
                    self.cpu.bx = 0x0010;
                    true
                }
                0x01 => self.bh() == 0,
                0x02 => {
                    self.cpu.bx &= 0xFF;
                    true
                }
                _ => false,
            },
            0x15 if self.is_geforce() || self.is_voodoo3() => self.vbe_ddc(),
            _ => false,
        };
        self.cpu.ax = if status { OK } else { FAILED };
    }

    fn write_block(&mut self, bytes: &[u8]) {
        let (es, di) = (self.cpu.es, self.cpu.di);
        for (i, &byte) in bytes.iter().enumerate() {
            self.write_linear(es, di + i as u32, byte);
        }
    }

    /// 4F00h: what the adapter can do
    fn vbe_info(&mut self) -> bool {
        let (es, di) = (self.cpu.es, self.cpu.di);
        let signature = [0, 1, 2, 3].map(|i| self.read_linear(es, di + i));
        let extended = &signature == b"VBE2";
        let mut block = vec![0; if extended { 512 } else { 256 }];
        let mut put = |at: usize, bytes: &[u8]| block[at..at + bytes.len()].copy_from_slice(bytes);
        let is_geforce = self.is_geforce();
        let has_wide_palette = is_geforce || self.is_voodoo3();
        let (name, modes) = if is_geforce {
            (geforce_bios::OEM_STRING, geforce_bios::MODE_LIST)
        } else if self.is_voodoo3() {
            (voodoo3_bios::OEM_STRING, voodoo3_bios::MODE_LIST)
        } else {
            (svga_bios::OEM_STRING, svga_bios::MODE_LIST)
        };
        let [name, modes] = [name, modes].map(|at| self.video_rom_pointer(at).to_le_bytes());
        put(0x00, b"VESA");
        put(0x04, &0x0200u16.to_le_bytes());
        put(0x06, &name);
        // The palette can have 8 bits
        put(0x0A, &[has_wide_palette as u8]);
        put(0x0E, &modes);
        put(0x12, &self.memory_blocks().to_le_bytes());
        if extended {
            put(0x14, &0x0100u16.to_le_bytes());
            put(0x16, &name);
            put(0x1A, &name);
            put(0x1E, &name);
        }
        self.write_block(&block);
        true
    }

    /// 4F01h: about mode CX
    fn vbe_mode_info(&mut self) -> bool {
        let model = self.cpu.memory.vga.model();
        let Some(mode) = SvgaMode::from_vesa(model, self.cpu.cx as u16 & 0x1FF) else {
            return false;
        };
        let linear = if mode.is_planar() {
            None
        } else {
            self.cpu.memory.linear_display()
        };
        let mut block = [0; 256];
        let mut put = |at: usize, bytes: &[u8]| block[at..at + bytes.len()].copy_from_slice(bytes);
        // There, with all information, text output, color, graphics
        let attributes = 0x1F | if linear.is_some() { 0x80 } else { 0 };
        put(0x00, &[attributes, 0]);
        put(0x02, &[0x07]); // window A: there, can be read and written
        let window_function = if self.is_geforce() {
            geforce_bios::WINDOW_FUNCTION
        } else if self.is_voodoo3() {
            voodoo3_bios::WINDOW_FUNCTION
        } else {
            svga_bios::WINDOW_FUNCTION
        };
        put(0x04, &self.bank_kb().to_le_bytes());
        put(0x06, &64u16.to_le_bytes());
        put(0x08, &0xA000u16.to_le_bytes());
        put(0x0C, &self.video_rom_pointer(window_function).to_le_bytes());
        put(0x10, &(mode.pitch() as u16).to_le_bytes());
        put(0x12, &mode.width.to_le_bytes());
        put(0x14, &mode.height.to_le_bytes());
        put(0x16, &[8, 16]);
        let (planes, model) = match mode.bpp {
            4 => (4, 3),
            8 => (1, 4),
            _ => (1, 6),
        };
        put(0x18, &[planes, mode.bpp, 1, model, 0]);
        let pages = mode.pages(self.svga_memory());
        put(0x1D, &[(pages - 1).min(0xFF) as u8, 1]);
        // Size and position of red, green, blue and the rest
        let colors: [u8; 8] = match mode.bpp {
            15 => [5, 10, 5, 5, 5, 0, 1, 15],
            16 => [5, 11, 6, 5, 5, 0, 0, 0],
            24 => [8, 16, 8, 8, 8, 0, 0, 0],
            32 => [8, 16, 8, 8, 8, 0, 8, 24],
            _ => [0; 8],
        };
        put(0x1F, &colors);
        put(0x28, &linear.unwrap_or(0).to_le_bytes());
        self.write_block(&block);
        true
    }

    /// 4F02h. Bit 15 keeps the memory; bit 14 asks for linear addresses,
    /// which always work next to the window.
    fn vbe_set_mode(&mut self, requested: u16) -> bool {
        let model = self.cpu.memory.vga.model();
        let number = requested & 0x1FF;
        let number = match SvgaMode::from_vesa(model, number) {
            Some(mode) if requested & 0x4000 != 0 && mode.is_planar() => return false,
            Some(mode) => mode.number,
            None if number < 0x80 => number as u8,
            None => return false,
        };
        if vga_bios::mode_info_for(model, number).is_none() {
            return false;
        }
        self.vga_set_mode(number | (requested >> 8 & 0x80) as u8);
        true
    }

    /// KB in a step of the bank of the window
    fn bank_kb(&self) -> u16 {
        if self.is_geforce() {
            geforce_bios::GRANULARITY
        } else if self.is_voodoo3() {
            voodoo3_bios::GRANULARITY
        } else {
            svga_bios::GRANULARITY
        }
    }

    /// 4F05h: the bank of window A
    fn vbe_window(&mut self) -> bool {
        if self.is_voodoo3() {
            return self.voodoo3_window();
        }
        // The GeForce has a bank for writes and one for reads.
        let (port, registers): (u16, &[u8]) = if self.is_geforce() {
            (0x3D4, &[0x1D, 0x1E])
        } else {
            (0x3CE, &[0x09])
        };
        match (self.bh(), self.bl()) {
            (0, 0) => {
                let bank = self.cpu.dx & 0xFFFF;
                let banks = self.svga_memory() / (self.bank_kb() as u32 * 1024);
                // The registers have 8 bits, which do not reach all of a large memory.
                if bank >= banks.min(256) {
                    return false;
                }
                for register in registers {
                    self.svga_write(port, *register, bank as u8);
                }
                true
            }
            (1, 0) => {
                self.cpu.dx = self.svga_read(port, registers[0]) as u32;
                true
            }
            _ => false,
        }
    }

    /// 4F06h: bytes from a line to the next
    fn vbe_line_length(&mut self) -> bool {
        let Some(mode) = self.svga_mode() else {
            return false;
        };
        // Pixels in a byte of a line, and bytes in a step of the register
        let (pixels, bytes, unit) = if mode.is_planar() {
            (8, 1, 2)
        } else {
            (1, mode.bytes_per_pixel(), 8)
        };
        let longest = match self.cpu.memory.vga.model() {
            Model::Nv20 => 0xFFF * unit,
            Model::Avenger => voodoo3_bios::LONGEST,
            _ => 0x1FF * unit,
        };
        let wanted = self.cpu.cx & 0xFFFF;
        let pitch = match self.bl() {
            0 => wanted.div_ceil(pixels) * bytes,
            1 => self.svga_pitch(),
            2 => wanted,
            3 => longest,
            _ => return false,
        };
        let pitch = pitch.next_multiple_of(unit);
        if pitch > longest || self.bl() != 3 && pitch * pixels / bytes < mode.width as u32 {
            return false;
        }
        if matches!(self.bl(), 0 | 2) && self.is_voodoo3() {
            self.voodoo3_set_pitch(pitch);
        } else if matches!(self.bl(), 0 | 2) {
            let offset = pitch / unit;
            self.svga_write(0x3D4, 0x13, offset as u8);
            if self.is_geforce() {
                let [offset_8, offset_11] = geforce_bios::pitch_registers(pitch);
                self.svga_write(0x3D4, 0x19, offset_8);
                self.svga_write(0x3D4, 0x42, offset_11);
            } else {
                let extended = self.svga_read(0x3D4, 0x1B) & !0x10;
                self.svga_write(0x3D4, 0x1B, extended | (offset >> 4 & 0x10) as u8);
            }
        }
        let planes = if mode.is_planar() { 4 } else { 1 };
        self.cpu.bx = pitch;
        self.cpu.cx = pitch * pixels / bytes;
        self.cpu.dx = (self.svga_memory() / planes / pitch).min(0xFFFF);
        true
    }

    /// 4F07h: the pixel in the top left corner of the screen
    fn vbe_display_start(&mut self) -> bool {
        let Some(mode) = self.svga_mode() else {
            return false;
        };
        let pitch = self.svga_pitch();
        let pixel = mode.bytes_per_pixel();
        match self.bl() {
            // The chip takes a new start at the retrace anyway
            0x00 | 0x80 => {
                let (x, y) = (self.cpu.cx & 0xFFFF, self.cpu.dx & 0xFFFF);
                let (start, pan) = if mode.is_planar() {
                    (y * pitch + x / 8, x % 8)
                } else {
                    // Bytes that are not a multiple of four, in half pixels
                    let at = y * pitch + x * pixel;
                    (at / 4, (at & 3) * 2)
                };
                if start >= self.svga_memory() / 4 {
                    return false;
                }
                if self.is_geforce() {
                    // TODO: move the picture by single pixels as well, with register
                    // 13h of the attribute controller
                    self.geforce_write(geforce_bios::START, start * 4);
                    return true;
                }
                if self.is_voodoo3() {
                    self.voodoo3_set_start(y * pitch + x * pixel);
                    return true;
                }
                let extended = self.svga_read(0x3D4, 0x1B) & !0x0D;
                let overlay = self.svga_read(0x3D4, 0x1D) & !0x80;
                self.svga_write(0x3D4, 0x0C, (start >> 8) as u8);
                self.svga_write(0x3D4, 0x0D, start as u8);
                self.svga_write(
                    0x3D4,
                    0x1B,
                    extended | (start >> 16 & 1) as u8 | (start >> 15 & 0x0C) as u8,
                );
                self.svga_write(0x3D4, 0x1D, overlay | (start >> 12 & 0x80) as u8);
                self.vga_set_attr(0x13, pan as u8);
                true
            }
            0x01 => {
                let start = self.svga_start();
                self.cpu.bx &= 0xFF;
                self.cpu.dx = start / pitch.max(1);
                let rest = start % pitch.max(1);
                self.cpu.cx = if mode.is_planar() {
                    rest * 8
                } else {
                    rest / pixel
                };
                true
            }
            _ => false,
        }
    }

    /// 4F08h: bits for each color of the palette
    fn vbe_palette_width(&mut self) -> bool {
        if self.is_voodoo3() {
            let wanted = (self.bl() == 0).then(|| self.bh());
            let width = self.voodoo3_palette_width(wanted);
            self.cpu.bx = width << 8 | self.bl() as u32;
            return self.bl() <= 1;
        }
        let register = geforce_bios::GENERAL_CONTROL;
        let control = self.geforce_read(register);
        let mut is_wide = self.is_geforce() && control & geforce_bios::WIDE_PALETTE != 0;
        if self.bl() == 0 && self.is_geforce() {
            is_wide = self.bh() >= 8;
            let bit = is_wide as u32 * geforce_bios::WIDE_PALETTE;
            self.geforce_write(register, control & !geforce_bios::WIDE_PALETTE | bit);
        }
        // Without it, the DAC has six bits, whatever is asked for.
        let width = if is_wide { 8 } else { 6 };
        self.cpu.bx = width << 8 | self.bl() as u32;
        self.bl() <= 1
    }

    /// 4F15h: what the monitor says about itself
    fn vbe_ddc(&mut self) -> bool {
        match self.bl() {
            // DDC2B, with less than a second for a block
            0x00 => {
                self.cpu.bx = 0x0102;
                true
            }
            // The only block
            0x01 if self.cpu.dx as u16 == 0 => {
                self.write_block(&emu_core::ddc::monitor());
                true
            }
            _ => false,
        }
    }

    /// 4F09h: CX colors from DX, four bytes each: blue, green, red and one
    /// that is not used
    fn vbe_palette(&mut self) -> bool {
        let (count, first) = (self.cpu.cx & 0xFFFF, self.cpu.dx & 0xFFFF);
        if first + count > 256 {
            return false;
        }
        let (es, di) = (self.cpu.es, self.cpu.di);
        for i in 0..count {
            let at = di + i * 4;
            let index = (first + i) as u8;
            match self.bl() {
                0x00 | 0x80 => {
                    let [b, g, r] = [0, 1, 2].map(|j| self.read_linear(es, at + j));
                    self.vga_set_dac(index, r, g, b);
                }
                0x01 => {
                    let (r, g, b) = self.cpu.memory.vga.dac_entry(index);
                    for (j, v) in [b, g, r, 0].into_iter().enumerate() {
                        self.write_linear(es, at + j as u32, v);
                    }
                }
                _ => return false,
            }
        }
        true
    }

    // ------------------------------------------------------------------
    // Functions of the chip
    // ------------------------------------------------------------------

    /// INT 10h AH=12h with BL from 80h
    pub(crate) fn cirrus_function(&mut self, function: u8) {
        match function {
            // The chip, and its revision
            0x80 => {
                self.cpu.ax = 0x0039;
                self.cpu.bx &= 0xFF00;
            }
            0x81 => self.cpu.ax = 0x0100,
            0x82 => self.set_al(0),
            0x85 => self.set_al(self.memory_blocks() as u8),
            // 60 Hz in all modes, 1024 lines at most
            0x9A => {
                self.cpu.ax = 0;
                self.cpu.bx = 0;
                self.cpu.cx = 0x1132;
                self.cpu.dx = 0;
            }
            // Whether there is a mode AL. No parameter tables.
            0xA0 => {
                let model = self.cpu.memory.vga.model();
                let there = vga_bios::mode_info_for(model, self.al()).is_some();
                self.cpu.ax = (there as u32) << 8 | self.al() as u32;
                self.cpu.bx = 0;
                self.cpu.ds = 0xFFFF;
                self.cpu.si = 0xFFFF;
                self.cpu.es = 0xFFFF;
                self.cpu.di = 0xFFFF;
            }
            // A color monitor
            0xA1 => self.cpu.bx = 0x0E00,
            // No DDC
            0xA7 => self.cpu.ax = 0x000D,
            0xAE => self.set_al(0),
            _ => {}
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::bus::{PcBus, VideoAdapterType};
    use emu_core::cpu_8086::{CpuModel, Memory8086};

    /// Where the buffer for the BIOS is
    const BUFFER: u32 = 0x2_0000;

    const ADAPTERS: [VideoAdapterType; 3] = [
        VideoAdapterType::Svga,
        VideoAdapterType::GeForce3,
        VideoAdapterType::Voodoo3,
    ];

    fn machine() -> PcCpu {
        machine_with(VideoAdapterType::Svga)
    }

    fn machine_with(adapter: VideoAdapterType) -> PcCpu {
        let mut bus = PcBus::new();
        bus.set_video_adapter_type(adapter);
        bus.load_bios(&crate::bios::bios_for(CpuModel::Intel80486));
        let mut cpu = PcCpu::with_model(bus, CpuModel::Intel80486);
        cpu.cpu.es = (BUFFER >> 4) as u16;
        cpu
    }

    /// Call a function with AX, BX, CX and DX
    fn call(cpu: &mut PcCpu, registers: [u32; 4]) -> u32 {
        [cpu.cpu.ax, cpu.cpu.bx, cpu.cpu.cx, cpu.cpu.dx] = registers;
        assert!(cpu.vga_int10h());
        cpu.cpu.ax
    }

    #[test]
    fn drivers_find_the_memory_size_in_the_chip() {
        let mut cpu = machine();
        for mode in [0x03, 0x12, 0x5F] {
            call(&mut cpu, [mode, 0, 0, 0]);
            cpu.cpu.memory.io_write(0x3C4, 0x15);
            assert_eq!(cpu.cpu.memory.io_read(0x3C5) & 0x0F, 4, "mode {mode:02X}h");
        }
    }

    fn word(cpu: &PcCpu, address: u32) -> u16 {
        u16::from_le_bytes([cpu.mem_read(address), cpu.mem_read(address + 1)])
    }

    fn pixel(cpu: &mut PcCpu, x: usize, y: usize) -> u32 {
        // The start address counts from the next picture
        cpu.cpu.memory.advance_video(40_000_000);
        let mut pixels = Vec::new();
        let (width, _) = cpu.cpu.memory.vga.render(&mut pixels);
        pixels[y * width + x]
    }

    #[test]
    fn every_listed_mode_can_be_set() {
        ADAPTERS.into_iter().for_each(check_listed_modes);
    }

    fn check_listed_modes(adapter: VideoAdapterType) {
        let mut cpu = machine_with(adapter);
        assert_eq!(call(&mut cpu, [0x4F00, 0, 0, 0]), OK);
        let list = (word(&cpu, BUFFER + 0x10) as u32) << 4;
        let list = list + word(&cpu, BUFFER + 0x0E) as u32;
        let mut modes = 0;
        loop {
            let mode = word(&cpu, list + modes * 2);
            if mode == 0xFFFF {
                break;
            }
            modes += 1;
            assert_eq!(call(&mut cpu, [0x4F01, 0, mode as u32, 0]), OK);
            let size = (word(&cpu, BUFFER + 0x12), word(&cpu, BUFFER + 0x14));
            let pitch = word(&cpu, BUFFER + 0x10);
            assert_eq!(call(&mut cpu, [0x4F02, mode as u32, 0, 0]), OK);
            let picture = cpu.cpu.memory.vga.resolution();
            assert_eq!(picture, (size.0 as usize, size.1 as usize), "{mode:X}");
            assert_eq!(call(&mut cpu, [0x4F06, 1, 0, 0]), OK);
            assert_eq!((cpu.cpu.bx, cpu.cpu.cx), (pitch as u32, size.0 as u32));
            assert_eq!(call(&mut cpu, [0x4F03, 0, 0, 0]), OK);
            assert_eq!(cpu.cpu.bx, mode as u32);
        }
        let all = svga_bios::modes(cpu.cpu.memory.vga.model());
        assert_eq!(modes, all.len() as u32);
        assert_eq!(call(&mut cpu, [0x4F02, 0x1FF, 0, 0]), FAILED);
    }

    #[test]
    fn window_and_linear_addresses_draw_pixels() {
        check_window(VideoAdapterType::Svga, 0xE000_0000);
        check_window(VideoAdapterType::GeForce3, 0xE800_0000);
        check_window(VideoAdapterType::Voodoo3, 0xE800_0000);
    }

    fn check_window(adapter: VideoAdapterType, address: u32) {
        let mut cpu = machine_with(adapter);
        assert_eq!(call(&mut cpu, [0x4F01, 0, 0x111, 0]), OK);
        let linear = word(&cpu, BUFFER + 0x28) as u32 | (word(&cpu, BUFFER + 0x2A) as u32) << 16;
        assert_eq!(linear, address);
        let bank_size = word(&cpu, BUFFER + 0x04) as u32 * 1024;
        assert_eq!(call(&mut cpu, [0x4F02, 0x4111, 0, 0]), OK);
        // Green at the start of line 100, blue next to it
        let at = 100 * 1280;
        cpu.cpu.memory.write(linear + at + 1, 0x07);
        cpu.cpu.memory.write(linear + at, 0xE0);
        assert_eq!(pixel(&mut cpu, 0, 100), 0xFF00_FF00);
        let bank = at / bank_size;
        assert_eq!(call(&mut cpu, [0x4F05, 0, 0, bank]), OK);
        let window = 0xA_0000 + at % bank_size;
        assert_eq!(cpu.cpu.memory.read(window), 0xE0);
        cpu.cpu.memory.write(window + 2, 0x1F);
        assert_eq!(pixel(&mut cpu, 1, 100), 0xFF00_00FF);
        assert_eq!(call(&mut cpu, [0x4F05, 0x100, 0, 0]), OK);
        assert_eq!(cpu.cpu.dx, bank);
        assert_eq!(call(&mut cpu, [0x4F05, 0, 0, 512]), FAILED);
    }

    #[test]
    fn the_screen_can_start_anywhere() {
        let mut cpu = machine();
        call(&mut cpu, [0x4F02, 0x101, 0, 0]);
        assert_eq!(call(&mut cpu, [0x4F06, 0, 1024, 0]), OK);
        assert_eq!((cpu.cpu.bx, cpu.cpu.dx), (1024, 4096));
        // A red color 200
        cpu.mem_write(BUFFER + 2, 63);
        assert_eq!(call(&mut cpu, [0x4F09, 0, 1, 200]), OK);
        assert_eq!(cpu.cpu.memory.vga.dac_entry(200), (63, 0, 0));
        for (x, y) in [(0, 480), (201, 1000), (6, 3000)] {
            cpu.cpu.memory.vga.linear_write(y * 1024 + x + 3, 200);
            assert_eq!(call(&mut cpu, [0x4F07, 0, x, y]), OK);
            assert_eq!(pixel(&mut cpu, 3, 0), 0xFFFF_0000, "{x},{y}");
            assert_eq!(call(&mut cpu, [0x4F07, 1, 0, 0]), OK);
            assert_eq!((cpu.cpu.cx, cpu.cpu.dx), (x & !3, y));
        }
    }

    #[test]
    fn text_works_in_every_mode() {
        for (adapter, mode) in ADAPTERS.into_iter().flat_map(|adapter| {
            let vga = machine_with(adapter).cpu.memory.vga.model();
            svga_bios::modes(vga)
                .iter()
                .map(move |mode| (adapter, mode))
        }) {
            let mut cpu = machine_with(adapter);
            call(&mut cpu, [0x4F02, mode.vesa as u32, 0, 0]);
            call(&mut cpu, [0x0200, 0, 0, 0x0502]);
            call(&mut cpu, [0x09DB, 0x07, 1, 0]);
            assert_ne!(pixel(&mut cpu, 20, 85), 0xFF00_0000, "{mode:?}");
            assert_eq!(pixel(&mut cpu, 30, 85), 0xFF00_0000, "{mode:?}");
            call(&mut cpu, [0x0800, 0, 0, 0]);
            assert_eq!(cpu.cpu.ax as u8, 0xDB, "{mode:?}");
            // Setting the mode again clears the screen
            call(&mut cpu, [mode.number as u32, 0, 0, 0]);
            assert_eq!(pixel(&mut cpu, 20, 85), 0xFF00_0000, "{mode:?}");
        }
    }

    #[test]
    fn large_cards_move_their_screen_and_have_a_wide_palette() {
        check_screen_and_palette(VideoAdapterType::GeForce3);
        check_screen_and_palette(VideoAdapterType::Voodoo3);
    }

    fn check_screen_and_palette(adapter: VideoAdapterType) {
        let mut cpu = machine_with(adapter);
        call(&mut cpu, [0x4F02, 0x4118, 0, 0]);
        // 2000 pixels in a line need bits above those of the VGA
        assert_eq!(call(&mut cpu, [0x4F06, 0, 2000, 0]), OK);
        let lines = cpu.svga_memory() / 8000;
        assert_eq!((cpu.cpu.bx, cpu.cpu.dx), (8000, lines));
        let linear = cpu.cpu.memory.linear_display().unwrap();
        cpu.cpu.memory.write(linear + 1700 * 8000 + 7 * 4 + 1, 0xFF);
        assert_eq!(call(&mut cpu, [0x4F07, 0x80, 7, 1700]), OK);
        assert_eq!(pixel(&mut cpu, 0, 0), 0xFF00_FF00);
        assert_eq!(call(&mut cpu, [0x4F07, 1, 0, 0]), OK);
        assert_eq!((cpu.cpu.cx, cpu.cpu.dx), (7, 1700));

        call(&mut cpu, [0x4F02, 0x101, 0, 0]);
        assert_eq!(call(&mut cpu, [0x4F08, 1, 0, 0]), OK);
        assert_eq!(cpu.cpu.bx >> 8, 6);
        assert_eq!(call(&mut cpu, [0x4F08, 0x0800, 0, 0]), OK);
        assert_eq!(cpu.cpu.bx >> 8, 8);
        cpu.mem_write(BUFFER + 2, 0x81);
        assert_eq!(call(&mut cpu, [0x4F09, 0, 1, 0]), OK);
        assert_eq!(pixel(&mut cpu, 0, 0), 0xFF81_0000);
        // A mode set brings back the six bits.
        call(&mut cpu, [0x03, 0, 0, 0]);
        assert_eq!(call(&mut cpu, [0x4F08, 1, 0, 0]), OK);
        assert_eq!(cpu.cpu.bx >> 8, 6);
    }

    #[test]
    fn the_monitor_tells_about_itself() {
        check_monitor(VideoAdapterType::GeForce3);
        check_monitor(VideoAdapterType::Voodoo3);
    }

    fn check_monitor(adapter: VideoAdapterType) {
        let mut cpu = machine_with(adapter);
        assert_eq!(call(&mut cpu, [0x4F15, 0, 0, 0]), OK);
        assert_eq!(call(&mut cpu, [0x4F15, 1, 0, 0]), OK);
        assert_eq!(word(&cpu, BUFFER), 0xFF00);
        let sum = (0..128).fold(0u8, |sum, i| sum.wrapping_add(cpu.mem_read(BUFFER + i)));
        assert_eq!(sum, 0);
        let mut other = machine();
        assert_eq!(call(&mut other, [0x4F15, 0, 0, 0]), FAILED);
    }

    // The code in the ROM that programs call for a new bank
    #[test]
    fn the_window_function_of_large_cards_sets_both_banks() {
        check_window_function(VideoAdapterType::GeForce3);
        check_window_function(VideoAdapterType::Voodoo3);
    }

    fn check_window_function(adapter: VideoAdapterType) {
        let mut cpu = machine_with(adapter);
        call(&mut cpu, [0x4F02, 0x101, 0, 0]);
        call(&mut cpu, [0x4F01, 0, 0x101, 0]);
        let function = [BUFFER + 0x0C, BUFFER + 0x0E].map(|at| word(&cpu, at));
        for (bh, dx) in [(0, 5), (1, 0)] {
            // CALL FAR
            let [offset, segment] = function.map(u16::to_le_bytes);
            let code = [0x9A, offset[0], offset[1], segment[0], segment[1]];
            for (at, byte) in (0x1_0000..).zip(code) {
                cpu.mem_write(at, byte);
            }
            (cpu.cpu.cs, cpu.cpu.ip) = (0x1000, 0);
            (cpu.cpu.ss, cpu.cpu.sp) = (0x3000, 0x100);
            (cpu.cpu.bx, cpu.cpu.dx) = (bh << 8, dx);
            for _ in 0..30 {
                cpu.step();
                if (cpu.cpu.cs, cpu.cpu.ip) == (0x1000, 5) {
                    break;
                }
            }
            assert_eq!((cpu.cpu.cs, cpu.cpu.ip), (0x1000, 5));
        }
        assert_eq!(cpu.cpu.dx as u16, 5);
        cpu.cpu.memory.write(0xA_0001, 0x77);
        assert_eq!(cpu.cpu.memory.read(0xA_0001), 0x77);
        let linear = cpu.cpu.memory.linear_display().unwrap();
        assert_eq!(cpu.cpu.memory.read(linear + 5 * 0x8000 + 1), 0x77);
    }

    #[test]
    fn a_vga_has_none_of_it() {
        let mut cpu = machine();
        cpu.cpu.memory.set_video_adapter_type(VideoAdapterType::Vga);
        cpu.cpu.ax = 0x4F00;
        assert!(!cpu.vga_int10h());
        assert_eq!(cpu.cpu.ax, 0x4F00);
        assert_eq!(cpu.cpu.memory.linear_display(), None);
    }

    #[test]
    fn the_bios_names_the_chip() {
        let mut cpu = machine();
        assert_eq!(call(&mut cpu, [0x1200, 0x80, 0, 0]), 0x39);
        assert_eq!(call(&mut cpu, [0x1200, 0x85, 0, 0]) as u8, 64);
        assert_eq!(call(&mut cpu, [0x125F, 0xA0, 0, 0]), 0x15F);
        assert_eq!(call(&mut cpu, [0x1220, 0xA0, 0, 0]), 0x020);
    }
}

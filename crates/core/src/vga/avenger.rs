//! 3dfx Voodoo3 with its VGA
//!
//! [`voodoo::avenger`](crate::voodoo::avenger) is the chip without the VGA: its 2D and
//! 3D engine, the picture that it makes itself and its registers. This joins the two:
//!
//! - The ports of the chip, and the registers of its VGA among them
//! - Bits 1Ah and 1Bh of the CRT controller for larger pictures, the scratch registers
//!   after them, and the timing of the picture with the clock of the chip
//! - The palette, which the VGA and the chip share
//! - The window at A0000h with its banks for reading and writing
//! - The three regions of the card on the PCI bus, as a [`PciDevice`]
//!
//! # Not as in the card
//! - The VGA has its own 256 KB. In the card they are a part of the 16 MB, which a
//!   register chooses.
//! - The bits that lock registers of the VGA, turn it off or take it away from its ports
//!   on the ISA bus do nothing.
//!
//! References: 3dfx, *Avenger High Performance Graphics Engine for 3D Game Acceleration*,
//! revision 0.97, sections 5, 14 and 16.

use super::Vga;
use crate::pci::Function;
use crate::pci_device::{Master, PciDevice};
use crate::voodoo::avenger::{self as chip, Avenger, Beam};
use serde::{Deserialize, Serialize};

pub use crate::voodoo::avenger::{pci_function, pll_for, MEMORY_SIZE};

/// Where the BIOS reaches the ports of the chip in [`Vga::io_write`], wherever the
/// machine has them
pub const BIOS_PORTS: u16 = 0xD000;

/// Offsets among the ports
pub const VGA_INIT0: u16 = 0x28;
pub const VGA_INIT1: u16 = 0x2C;
pub const PLL0: u16 = 0x40;
pub const DAC_MODE: u16 = 0x4C;
pub const VIDEO_CONFIG: u16 = 0x5C;
pub const SCREEN_SIZE: u16 = 0x98;
pub const DESKTOP_START: u16 = 0xE4;
pub const DESKTOP_STRIDE: u16 = 0xE8;

/// Bits of `VGA_INIT0`
pub const WIDE_PALETTE: u32 = 1 << 2;
pub const EXTENSIONS: u32 = 1 << 6;
pub const WAKE_UP: u32 = 1 << 8;
pub const EXTENDED_PICTURE: u32 = 1 << 12;

/// The ports of the VGA among those of the chip. They are 300h below their usual place.
const VGA_PORTS: std::ops::Range<u32> = 0xB0..0xE0;
const DAC_DATA: std::ops::Range<u32> = 0x54..0x58;

/// The registers of the CRT controller that a VGA does not have
const FIRST_CRTC: u8 = 0x1A;
const HORIZONTAL: usize = 0;
const VERTICAL: usize = 1;
const CONFIG_INDEX: u8 = 0x1C;

/// The region of the memory. Region 0 has the registers and region 2 the ports.
const MEMORY: usize = 1;

/// The chip beside the VGA
#[derive(Debug, Default, Clone, Serialize, Deserialize)]
pub(super) struct Voodoo3 {
    chip: Avenger,
    /// Registers 1Ah to 21h of the CRT controller
    crtc: [u8; 8],
    /// The configuration space, which programs can read through the CRT controller
    #[serde(skip)]
    config: Vec<u8>,
}

/// What [`Vga::registers`] keeps of the chip
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct Registers {
    chip: chip::Registers,
    crtc: [u8; 8],
}

impl Voodoo3 {
    pub fn registers(&self) -> Registers {
        Registers {
            chip: self.chip.registers(),
            crtc: self.crtc,
        }
    }

    pub fn set_registers(&mut self, registers: &Registers) {
        self.chip.set_registers(&registers.chip);
        self.crtc = registers.crtc;
    }

    pub fn show_vga(&mut self) {
        self.chip.show_vga();
        self.crtc = [0; 8];
    }

    fn has(&self, bit: u32) -> bool {
        self.chip.vga_init()[0] & bit != 0
    }
}

impl Vga {
    /// The chip of a Voodoo3 while it makes the picture
    fn v3_picture(&self) -> Option<&Voodoo3> {
        let v3 = self.v3.as_deref()?;
        v3.chip.resolution().map(|_| v3)
    }

    pub(super) fn v3_resolution(&self) -> Option<(usize, usize)> {
        self.v3.as_ref()?.chip.resolution()
    }

    /// Start of the desktop in dwords
    pub(super) fn v3_start(&self) -> Option<u32> {
        Some(self.v3_picture()?.chip.desktop().0 / 4)
    }

    /// Units of eight bytes from a line to the next
    pub(super) fn v3_line_offset(&self) -> Option<u32> {
        Some(self.v3_picture()?.chip.desktop().1 / 8)
    }

    /// Add bit 10 of a vertical number, which is at `bit` in its register
    pub(super) fn v3_vertical(&self, v: u32, bit: u32) -> u32 {
        match &self.v3 {
            Some(v3) if v3.has(EXTENSIONS) => v | u32::from(v3.crtc[VERTICAL] >> bit & 1) << 10,
            _ => v,
        }
    }

    /// Duration of a line and of the shown part of it in ns
    pub(super) fn v3_line_ns(&self) -> Option<(u64, u64)> {
        let v3 = self.v3_picture()?;
        let high = match v3.has(EXTENSIONS) {
            true => u64::from(v3.crtc[HORIZONTAL]),
            false => 0,
        };
        let total = (u64::from(self.crtc[0]) | (high & 1) << 8) + 5;
        let shown = (u64::from(self.crtc[1]) | (high & 4) << 6) + 1;
        let (hz, is_double) = v3.chip.pixel_clock();
        let hz = match self.misc >> 2 & 3 {
            0 => 25_175_000,
            1 => 28_322_000,
            _ => hz.max(1_000_000),
        };
        let lines = u64::from(self.vertical_total());
        // With two pixels per clock of the CRT controller, the specification does not
        // say whether the generator runs at the rate of the pixels. A monitor shows at
        // least 45 pictures per second.
        let pixels = match is_double && hz >= total * 16 * lines * 45 {
            true => 16,
            false => 8,
        };
        let ns = |characters: u64| (characters * pixels * 1_000_000_000 / hz).max(1);
        Some((ns(total), ns(shown)))
    }

    /// The vertical retrace begins.
    pub(super) fn v3_retrace(&mut self) {
        if let Some(v3) = &mut self.v3 {
            v3.chip.retrace();
        }
    }

    /// Draw a row of the picture of the chip; false in the modes of the VGA
    pub(super) fn draw_v3(&self, y: usize, out: &mut [u32]) -> bool {
        let Some(v3) = self.v3_picture() else {
            return false;
        };
        v3.chip.draw_line(y, out);
        true
    }

    pub(super) fn v3_has_wide_palette(&self) -> bool {
        self.v3.as_ref().is_some_and(|v3| v3.has(WIDE_PALETTE))
    }

    /// The VGA has changed a color.
    pub(super) fn v3_color_changed(&mut self, index: u8) {
        let color = self.dac_color(index) & 0xFF_FFFF;
        if let Some(v3) = &mut self.v3 {
            v3.chip.set_color(index, color);
        }
    }

    fn beam(&self) -> Beam {
        let (line_ns, shown_ns) = self.line_ns();
        let line = (self.frame_ns / line_ns) as u32;
        let width = self.resolution().0 as u64;
        Beam {
            line,
            column: (self.frame_ns % line_ns * width / shown_ns) as u32,
            in_retrace: self.is_in_vretrace(line),
        }
    }

    /// Which of the first registers a port of the VGA is, for programs in real mode
    fn v3_bios_port(&self, port: u16) -> Option<u32> {
        self.v3.as_ref()?;
        let offset = u32::from(port.wrapping_sub(BIOS_PORTS));
        (offset < chip::PORTS).then_some(offset)
    }

    /// Which register of the CRT controller that a VGA does not have is at `port`
    fn v3_crtc_register(&self, port: u16) -> Option<usize> {
        self.v3.as_ref()?;
        let register = usize::from(self.crtc_index.checked_sub(FIRST_CRTC)?);
        (port == self.io_base() + 5).then_some(register)
    }

    /// Read a register that the VGA does not have
    pub(super) fn v3_read(&self, port: u16) -> Option<u8> {
        if let Some(offset) = self.v3_bios_port(port) {
            return Some(self.v3_register_read(offset));
        }
        let register = self.v3_crtc_register(port)?;
        let v3 = self.v3.as_ref()?;
        let extensions = v3.chip.vga_init()[0];
        // Bits 6, 7 and 10 off: the register is an index in the configuration space.
        if self.crtc_index == CONFIG_INDEX && extensions & 0x4C0 == 0 {
            let index = usize::from(v3.crtc[register]);
            return Some(v3.config.get(index).copied().unwrap_or(0));
        }
        Some(match self.crtc_index {
            0x22 => self.latch.get()[usize::from(self.gc[4] & 3)],
            0x24 => u8::from(self.attr_flip_flop.get()) << 7,
            0x26 => self.attr_index,
            _ => v3.crtc.get(register).copied().unwrap_or(0xFF),
        })
    }

    pub(super) fn v3_write(&mut self, port: u16, value: u8) -> bool {
        if let Some(offset) = self.v3_bios_port(port) {
            self.v3_register_write(offset, value);
            return true;
        }
        let Some(register) = self.v3_crtc_register(port) else {
            return false;
        };
        let v3 = self.v3.as_mut();
        if let Some(byte) = v3.and_then(|v3| v3.crtc.get_mut(register)) {
            *byte = value;
        }
        true
    }

    /// Let the Voodoo3 or the GeForce 3 draw with the graphics card of the computer when it is
    /// faster than the processor. To be called for each picture
    #[cfg(feature = "gpu")]
    pub fn offer_gpu(&mut self, gpu: Option<std::sync::Arc<emu_gpu::Gpu>>) {
        if let Some(v3) = &mut self.v3 {
            v3.chip.offer_gpu(gpu);
        } else {
            self.offer_nv_gpu(gpu);
        }
    }

    /// The graphics card of the computer that draws for the Voodoo3 or the GeForce 3
    #[cfg(feature = "gpu")]
    pub fn gpu(&self) -> Option<std::sync::Arc<emu_gpu::Gpu>> {
        let v3 = self.v3.as_ref().and_then(|v3| v3.chip.gpu());
        v3.or_else(|| self.nv_gpu())
    }

    /// Read the first region of the card, or its ports, which are the start of it.
    pub fn v3_register_read(&self, offset: u32) -> u8 {
        if VGA_PORTS.contains(&offset) {
            return self.io_read(0x300 + offset as u16);
        }
        let Some(v3) = &self.v3 else {
            return 0xFF;
        };
        v3.chip.read_register(offset, self.beam())
    }

    pub fn v3_register_write(&mut self, offset: u32, value: u8) {
        if VGA_PORTS.contains(&offset) {
            return self.io_write(0x300 + offset as u16, value);
        }
        let Some(v3) = &mut self.v3 else {
            return;
        };
        v3.chip.write_register(offset, value);
        if DAC_DATA.contains(&offset) {
            self.take_v3_colors();
        }
    }

    /// The chip may have changed a color of the palette.
    fn take_v3_colors(&mut self) {
        let shift = if self.v3_has_wide_palette() { 0 } else { 2 };
        let Some(v3) = &self.v3 else {
            return;
        };
        for (index, entry) in (0..=0xFF).zip(self.dac.as_chunks_mut::<3>().0) {
            let [_, r, g, b] = v3.chip.color(index).to_be_bytes();
            *entry = [r >> shift, g >> shift, b >> shift];
        }
    }

    /// Offsets in the memory for reading and writing at an address in the window of the
    /// VGA, if the chip has banks there
    pub(super) fn v3_window(&self, address: u32) -> Option<(u32, u32)> {
        let v3 = self.v3.as_ref()?;
        let [picture, banks] = v3.chip.vga_init();
        if picture & EXTENDED_PICTURE == 0 {
            return None;
        }
        let offset = self.window_offset(address)?;
        let bank = |shift: u32| (banks >> shift & 0x3FF) << 15;
        Some((bank(10) + offset, bank(0) + offset))
    }

    pub(super) fn v3_window_read(&self, address: u32) -> Option<u8> {
        let (offset, _) = self.v3_window(address)?;
        Some(self.v3_memory_read(offset))
    }

    pub(super) fn v3_window_write(&mut self, address: u32, value: u8) -> bool {
        let Some((_, offset)) = self.v3_window(address) else {
            return false;
        };
        self.v3_memory_write(offset, value);
        true
    }

    /// Read the second region of the card
    pub fn v3_memory_read(&self, offset: u32) -> u8 {
        let v3 = self.v3.as_ref();
        v3.map_or(0xFF, |v3| v3.chip.read_memory(offset))
    }

    pub fn v3_memory_write(&mut self, offset: u32, value: u8) {
        if let Some(v3) = &mut self.v3 {
            v3.chip.write_memory(offset, value);
        }
    }

    /// Fill the start of the memory of a Voodoo3 with zeros
    pub fn v3_clear(&mut self, bytes: usize) {
        if let Some(v3) = &mut self.v3 {
            v3.chip.clear_memory(bytes);
        }
    }
}

/// The card on the PCI bus. Only a Voodoo3 answers.
impl PciDevice for Vga {
    fn configured(&mut self, function: &Function) {
        if let Some(v3) = &mut self.v3 {
            v3.config = (0..=0xFF).map(|register| function.read(register)).collect();
        }
    }

    fn refresh(&self, function: &mut Function) {
        if let Some(v3) = &self.v3 {
            let status = v3.chip.status(self.beam());
            function.set(crate::voodoo::CONFIG_STATUS, &status.to_le_bytes());
        }
    }

    fn read_ports(&mut self, _region: usize, offset: u32, data: &mut [u8]) {
        for (offset, byte) in (offset..).zip(data) {
            *byte = self.v3_register_read(offset);
        }
    }

    fn write_ports(&mut self, _region: usize, offset: u32, data: &[u8], _memory: Master) {
        for (offset, byte) in (offset..).zip(data) {
            self.v3_register_write(offset, *byte);
        }
    }

    fn read_region(&self, region: usize, offset: u32, data: &mut [u8]) {
        for (offset, byte) in (offset..).zip(data) {
            *byte = match region {
                MEMORY => self.v3_memory_read(offset),
                _ => self.v3_register_read(offset),
            };
        }
    }

    fn write_region(&mut self, region: usize, offset: u32, data: &[u8], _memory: Master) {
        for (offset, byte) in (offset..).zip(data) {
            match region {
                MEMORY => self.v3_memory_write(offset, *byte),
                _ => self.v3_register_write(offset, *byte),
            }
        }
    }

    fn interrupts(&self) -> u8 {
        let v3 = self.v3.as_ref();
        u8::from(v3.is_some_and(|v3| v3.chip.interrupt()))
    }
}

#[cfg(test)]
mod tests {
    use super::super::Model;
    use super::*;

    fn write(vga: &mut Vga, register: u16, value: u32) {
        for (offset, byte) in (u32::from(register)..).zip(value.to_le_bytes()) {
            vga.v3_register_write(offset, byte);
        }
    }

    fn read(vga: &Vga, register: u16) -> u32 {
        let offset = u32::from(register);
        u32::from_le_bytes([0, 1, 2, 3].map(|i| vga.v3_register_read(offset + i)))
    }

    fn crtc(vga: &mut Vga, index: u8, value: u8) {
        vga.io_write(0x3D4, index);
        vga.io_write(0x3D5, value);
    }

    /// 1600x1200 with 16 bits at 60 Hz
    fn large_picture() -> Vga {
        let mut vga = Vga::with_model(Model::Avenger);
        vga.io_write(0x3C2, 0x2F);
        write(
            &mut vga,
            VGA_INIT0,
            EXTENDED_PICTURE | EXTENSIONS | WAKE_UP | WIDE_PALETTE,
        );
        write(&mut vga, PLL0, pll_for(162_000_000));
        write(&mut vga, SCREEN_SIZE, 1200 << 12 | 1600);
        write(&mut vga, DESKTOP_STRIDE, 3200);
        write(&mut vga, VIDEO_CONFIG, 1 | 1 << 7 | 1 << 10 | 1 << 18);
        // 270 characters and 1250 lines
        let registers = [
            (0x00, 9),
            (0x01, 199),
            (0x06, 0xE0),
            (0x07, 0x00),
            (0x10, 0xB1),
            (0x11, 0x04),
            (0x12, 0xAF),
            (0x1A, 1),
            (0x1B, 1 | 1 << 2 | 1 << 6),
        ];
        for (index, value) in registers {
            crtc(&mut vga, index, value);
        }
        vga
    }

    #[test]
    fn the_extended_bits_give_large_pictures_with_the_clock_of_the_chip() {
        let vga = large_picture();
        assert_eq!(vga.resolution(), (1600, 1200));
        assert_eq!(vga.vertical_total(), 1250);
        assert_eq!(vga.vertical_display(), 1200);
        let picture_ns = vga.line_ns().0 * 1250;
        assert!(
            (16_500_000..16_800_000).contains(&picture_ns),
            "{picture_ns}"
        );
        assert_eq!(vga.line_offset() * 8, 3200);
    }

    #[test]
    fn the_window_has_one_bank_for_writing_and_one_for_reading() {
        let mut vga = large_picture();
        vga.gc[6] = 0x05;
        write(&mut vga, VGA_INIT1, 3);
        assert!(vga.mem_write(0xA_8002, 0x5A));
        assert_eq!(vga.v3_memory_read(4 * 0x8000 + 2), 0x5A);
        assert_eq!(vga.mem_read(0xA_8002), Some(0));
        write(&mut vga, VGA_INIT1, 4 << 10);
        assert_eq!(vga.mem_read(0xA_0002), Some(0x5A));
        // Blocks go the same way.
        vga.mem_write_block(0xA_0000, &[1, 2, 3]);
        assert_eq!(vga.v3_memory_read(2), 3);
    }

    #[test]
    fn the_vga_and_the_chip_share_the_palette_and_the_ports() {
        let mut vga = Vga::with_model(Model::Avenger);
        vga.io_write(0x3C8, 5);
        for v in [0x3F, 0x20, 0] {
            vga.io_write(0x3C9, v);
        }
        write(&mut vga, 0x50, 5);
        assert_eq!(read(&vga, 0x54), 0xFF_8200);
        write(&mut vga, 0x50, 6);
        write(&mut vga, 0x54, 0x40_80FC);
        assert_eq!(vga.dac_entry(6), (0x10, 0x20, 0x3F));
        // Port 3C8h among those of the chip
        vga.v3_register_write(0xC8, 7);
        assert_eq!(vga.io_read(0x3C8), 7);
        assert_eq!(vga.io_read(BIOS_PORTS + 0xC8), 7);
    }

    #[test]
    fn the_configuration_space_is_behind_the_crt_controller() {
        let mut vga = Vga::with_model(Model::Avenger);
        vga.configured(&pci_function());
        write(&mut vga, VGA_INIT0, WAKE_UP);
        vga.io_write(0x3D4, 0x1C);
        vga.io_write(0x3D5, 0x02);
        assert_eq!(vga.io_read(0x3D5), 0x05);
        write(&mut vga, VGA_INIT0, WAKE_UP | EXTENSIONS);
        assert_eq!(vga.io_read(0x3D5), 0x02);
    }

    #[test]
    fn the_retrace_raises_the_interrupt_that_software_asked_for() {
        let mut vga = large_picture();
        assert_eq!(vga.interrupts(), 0);
        // PCI interrupts on, and the interrupt when the retrace begins
        let init = read(&vga, 0x04);
        write(&mut vga, 0x04, init | 1 << 18);
        for (offset, byte) in (0x10_0004..).zip((1u32 << 2).to_le_bytes()) {
            vga.v3_register_write(offset, byte);
        }
        vga.advance(16_800_000);
        assert_eq!(vga.interrupts(), 1);
    }

    #[test]
    fn a_mode_of_the_vga_ends_the_picture_of_the_chip() {
        let mut vga = large_picture();
        let before = vga.registers();
        vga.load_registers(0x67, &[0; 5], &[0; 25], &[0; 21], &[0; 9]);
        assert!(vga.v3_resolution().is_none());
        vga.set_registers(&before);
        assert_eq!(vga.resolution(), (1600, 1200));
    }
}

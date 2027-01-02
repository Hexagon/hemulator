//! What the ARM9 (ARM946E-S) sees, and its system control coprocessor (CP15).

use crate::gpu2d::{Engine2d, Sources};
use crate::gpu3d::Gpu3d;
use crate::io::{self, Io, Shared, ARM9, DMA_ARM9};
use emu_core::cpu_arm7tdmi::{Arm7Tdmi, MemoryArm7};

/// Status of the 3D engine's geometry part, from $04000000
pub(crate) const GXSTAT: u32 = 0x600;

pub(crate) const ITCM_SIZE: usize = 32 * 1024;
pub(crate) const DTCM_SIZE: usize = 16 * 1024;
/// Size of the ARM9's I/O area that is kept, up to engine B's registers
const IO_SIZE: usize = 0x2000;
const PALETTE_SIZE: usize = 2 * 1024;
const OAM_SIZE: usize = 2 * 1024;

/// CP15 control register bits
mod control {
    pub const HIGH_VECTORS: u32 = 1 << 13;
    pub const DTCM_ENABLE: u32 = 1 << 16;
    pub const ITCM_ENABLE: u32 = 1 << 18;
}

/// The ARM9's memory: ITCM and DTCM inside the CPU, main RAM at $02000000
/// and shared work RAM at $03000000 (both mirrored), I/O at $04000000,
/// palettes at $05000000, VRAM from $06000000, OAM at $07000000, and at
/// $FFFF0000 a BIOS that only has the exception vectors.
#[derive(Debug, serde::Serialize, serde::Deserialize)]
pub struct Arm9Bus {
    /// Main RAM and the IPC registers while the ARM9 runs; the ARM7
    /// borrows them in between
    pub(crate) shared: Shared,
    pub(crate) io: Io,
    /// Engine A and B
    pub(crate) gpu2d: [Engine2d; 2],
    pub(crate) gpu3d: Gpu3d,
    #[serde(with = "emu_core::serde_state::blob")]
    pub(crate) palette: Vec<u8>,
    #[serde(with = "emu_core::serde_state::blob")]
    pub(crate) oam: Vec<u8>,
    #[serde(skip)]
    bios: Vec<u8>,
    #[serde(with = "emu_core::serde_state::blob")]
    itcm: Vec<u8>,
    #[serde(with = "emu_core::serde_state::blob")]
    dtcm: Vec<u8>,
    control: u32,
    /// CP15 register 9,1,0: DTCM base and size
    dtcm_region: u32,
    /// CP15 register 9,1,1: ITCM size (its base is always 0)
    itcm_region: u32,
    /// Where the TCMs are now, worked out from the registers above
    #[serde(skip)]
    tcm: Tcm,
    pub(crate) halt_request: bool,
    /// The program has written to something else than RAM, see [`MemoryArm7::take_changed`].
    /// The CPU consumes this optimization flag on entry to every run_until;
    /// it is not a hardware latch and may differ when single-stepping.
    #[serde(skip)]
    changed: bool,
}

/// Where the TCMs are. Every access to the memory looks here first.
#[derive(Debug, Default)]
struct Tcm {
    /// ITCM starts at 0. No bytes if it is off.
    itcm_size: u32,
    dtcm_base: u32,
    dtcm_size: u32,
}

/// Size of a TCM region register's area: 512 bytes shifted by bits 1-5
fn region_size(region: u32) -> u32 {
    512u32.checked_shl((region >> 1) & 0x1F).unwrap_or(0)
}

impl Arm9Bus {
    pub(crate) fn new(shared: Shared) -> Self {
        Self {
            shared,
            io: Io::new(ARM9, IO_SIZE),
            gpu2d: [Engine2d::new(false), Engine2d::new(true)],
            gpu3d: Gpu3d::default(),
            palette: vec![0; PALETTE_SIZE],
            oam: vec![0; OAM_SIZE],
            bios: io::bios_stub(true),
            itcm: vec![0; ITCM_SIZE],
            dtcm: vec![0; DTCM_SIZE],
            control: 0x0000_0078,
            dtcm_region: 0,
            itcm_region: 0,
            tcm: Tcm::default(),
            halt_request: false,
            changed: false,
        }
    }

    /// Rebuild the BIOS and derived TCM address mapping after decoding.
    pub(crate) fn prepare_state(&mut self) -> bool {
        self.bios = io::bios_stub(true);
        self.place_tcm();
        self.palette.len() == PALETTE_SIZE
            && self.oam.len() == OAM_SIZE
            && self.itcm.len() == ITCM_SIZE
            && self.dtcm.len() == DTCM_SIZE
            && self.io.is_valid(ARM9, IO_SIZE)
            && self.shared.prepare_state()
            && self.gpu2d[0].is_valid(false)
            && self.gpu2d[1].is_valid(true)
            && self.gpu3d.is_valid()
    }

    /// The state the BIOS leaves: high vectors, ITCM at 0 (32 MB mirrored),
    /// DTCM at $03000000, both on; both screens and 2D engines on, engine A
    /// on the upper screen; all shared work RAM the ARM7's
    pub(crate) fn boot_setup(&mut self) {
        self.shared.wramcnt = 3;
        self.control =
            0x0000_0078 | control::HIGH_VECTORS | control::DTCM_ENABLE | control::ITCM_ENABLE;
        self.dtcm_region = 0x0300_000A;
        self.itcm_region = 0x0000_0020;
        self.place_tcm();
        self.io.set_reg32(0x304, 0x820F);
    }

    /// Follow the CP15 registers of the TCMs.
    fn place_tcm(&mut self) {
        let size = |enable, region| {
            if self.control & enable != 0 {
                region_size(region)
            } else {
                0
            }
        };
        self.tcm = Tcm {
            itcm_size: size(control::ITCM_ENABLE, self.itcm_region),
            dtcm_base: self.dtcm_region & 0xFFFF_F000,
            dtcm_size: size(control::DTCM_ENABLE, self.dtcm_region),
        };
    }

    /// The CP15 control register
    pub fn control(&self) -> u32 {
        self.control
    }

    /// The DTCM base and size register
    pub fn dtcm_region(&self) -> u32 {
        self.dtcm_region
    }

    /// Main RAM, from $02000000
    pub fn main_ram(&self) -> &[u8] {
        &self.shared.main_ram
    }

    /// Draw a line of both engines' pictures. Lines below the picture only matter for the
    /// windows.
    pub(crate) fn draw_line(&mut self, line: u16) {
        if line < crate::io::VISIBLE_LINES {
            self.gpu3d.finish();
        }
        let io = &self.io.regs;
        let from = Sources {
            io,
            palette: &self.palette,
            oam: &self.oam,
            vram: &self.shared.vram,
            three_d: &self.gpu3d.picture,
        };
        for engine in &mut self.gpu2d {
            if line == 0 {
                engine.place(0, io);
                engine.place(1, io);
            }
            engine.follow_windows(line, io);
            if line < io::VISIBLE_LINES {
                engine.draw_line(line.into(), &from);
            }
        }
    }

    /// Run the DMA channels that wait for `when`
    pub(crate) fn dma_event(&mut self, when: u32) {
        for ch in 0..4 {
            self.run_dma(ch, when);
        }
    }

    /// Run DMA channel `ch` if it waits for `when`; returns whether it ran
    fn run_dma(&mut self, ch: usize, when: u32) -> bool {
        io::run_dma(self, |bus| &mut bus.io, DMA_ARM9, ch, when)
    }

    /// Let the DMA channels that wait for the cartridge take its data
    fn card_dma(&mut self) {
        while self.shared.card.data_ready() {
            // Every channel gets its turn
            let mut ran = false;
            for ch in 0..4 {
                ran |= self.shared.card.data_ready() && self.run_dma(ch, io::timing::CARD_ARM9);
            }
            if !ran {
                break;
            }
        }
    }

    /// Divider and square root results, from their registers
    fn update_math(&mut self) {
        let io = &mut self.io;
        let reg64 = |io: &Io, at: u32| u64::from(io.reg32(at)) | u64::from(io.reg32(at + 4)) << 32;
        let control = io.reg16(0x280);
        let (numer, denom) = (reg64(io, 0x290) as i64, reg64(io, 0x298) as i64);
        let (n, d) = match control & 3 {
            0 => (i64::from(numer as i32), i64::from(denom as i32)),
            1 => (numer, i64::from(denom as i32)),
            _ => (numer, denom),
        };
        let (quotient, remainder) = if d == 0 {
            (if n >= 0 { -1 } else { 1 }, n)
        } else {
            (n.wrapping_div(d), n.wrapping_rem(d))
        };
        let by_zero = if denom == 0 { 0x40 } else { 0 };
        io.regs[0x281] = io.regs[0x281] & 0x3F | by_zero;
        for (at, v) in [(0x2A0, quotient), (0x2A8, remainder)] {
            io.set_reg32(at, v as u32);
            io.set_reg32(at + 4, (v >> 32) as u32);
        }
        let param = reg64(io, 0x2B8);
        let param = if io.reg16(0x2B0) & 1 != 0 {
            param
        } else {
            param & 0xFFFF_FFFF
        };
        io.set_reg32(0x2B4, param.isqrt() as u32);
    }

    fn write_io(&mut self, offset: u32, bytes: &[u8]) {
        if (0x400..0x700).contains(&offset) {
            if bytes.len() == 4 {
                self.gpu3d
                    .write(offset, u32::from_le_bytes(bytes.try_into().unwrap()));
            } else if offset & !3 == GXSTAT {
                let mut word = self.io.reg32(GXSTAT).to_le_bytes();
                word[(offset & 3) as usize..][..bytes.len()].copy_from_slice(bytes);
                self.gpu3d.write(GXSTAT, u32::from_le_bytes(word));
            }
        }
        self.io.write(offset, bytes, &mut self.shared);
        let len = bytes.len() as u32;
        // Where affine backgrounds begin: BG2X to BG2Y and BG3X to BG3Y
        if offset & 0xFE8 == 0x28 {
            let engine = &mut self.gpu2d[(offset >> 12 & 1) as usize];
            engine.place((offset >> 4 & 1) as usize, &self.io.regs);
        }
        for (i, at) in (offset..offset + len).enumerate() {
            let bank = match at {
                0x240..=0x246 => at - 0x240,
                0x248 | 0x249 => at - 0x241,
                _ => continue,
            };
            self.shared.vram.set_control(bank as usize, bytes[i]);
        }
        if offset < 0x2C0 && offset + len > 0x280 {
            self.update_math();
        }
        for ch in self.io.take_dma_started() {
            // The 3D engine takes commands as fast as they come, so a
            // transfer to its FIFO goes at once as well
            self.run_dma(ch, io::timing::IMMEDIATE);
            self.run_dma(ch, io::timing::GXFIFO);
        }
        if (offset..offset + len).contains(&(io::reg::ROMCTRL + 3)) {
            self.card_dma();
        }
    }

    #[inline(always)]
    fn in_itcm(&self, addr: u32) -> bool {
        addr < self.tcm.itcm_size
    }

    #[inline(always)]
    fn in_dtcm(&self, addr: u32) -> bool {
        addr.wrapping_sub(self.tcm.dtcm_base) < self.tcm.dtcm_size
    }

    /// The memory at an address, besides main RAM and the TCMs
    fn memory(&self, addr: u32) -> Option<(&[u8], usize)> {
        let ram: &[u8] = match addr >> 24 {
            0x03 => {
                let at = self.shared.wram_offset(ARM9, addr)?;
                return Some((&self.shared.wram, at));
            }
            0x05 => &self.palette,
            0x07 => &self.oam,
            0xFF if addr >= 0xFFFF_0000 => {
                let at = addr as usize & 0x7FFF;
                return (at < self.bios.len()).then_some((&self.bios[..], at));
            }
            _ => return None,
        };
        let mask = ram.len().checked_sub(1)?;
        Some((ram, addr as usize & mask))
    }

    fn memory_mut(&mut self, addr: u32) -> Option<(&mut [u8], usize)> {
        let ram = match addr >> 24 {
            0x03 => {
                let at = self.shared.wram_offset(ARM9, addr)?;
                return Some((&mut self.shared.wram, at));
            }
            0x05 => &mut self.palette,
            0x07 => &mut self.oam,
            _ => return None,
        };
        let mask = ram.len().checked_sub(1)?;
        Some((ram, addr as usize & mask))
    }

    #[inline(always)]
    fn read<const N: usize>(&self, addr: u32) -> [u8; N] {
        let addr = addr & !(N as u32 - 1);
        // Where nearly all accesses go
        let ram: &[u8] = if self.in_itcm(addr) {
            &self.itcm
        } else if self.in_dtcm(addr) {
            &self.dtcm
        } else if addr >> 24 == 0x02 {
            &self.shared.main_ram
        } else {
            return self.read_rest(addr);
        };
        io::read_ram(ram, addr)
    }

    #[inline(never)]
    fn read_rest<const N: usize>(&self, addr: u32) -> [u8; N] {
        match addr >> 24 {
            0x04 => {
                let offset = addr & 0xFF_FFFF;
                if let Some(mut word) = self.gpu3d.read(offset & !3) {
                    if offset & !3 == GXSTAT {
                        // When the FIFO interrupts, as the program chose it
                        word |= self.io.reg32(GXSTAT) & 0xC000_0000;
                    }
                    let word = word.to_le_bytes();
                    let at = (offset & 3) as usize;
                    return std::array::from_fn(|i| word[(at + i) % 4]);
                }
                return self.io.read(offset, &self.shared);
            }
            0x06 => return std::array::from_fn(|i| self.shared.vram.read(addr + i as u32)),
            _ => {}
        }
        let mut bytes = [0; N];
        if let Some((ram, offset)) = self.memory(addr) {
            bytes.copy_from_slice(&ram[offset..offset + N]);
        }
        bytes
    }

    #[inline(always)]
    fn write<const N: usize>(&mut self, addr: u32, bytes: [u8; N]) {
        let addr = addr & !(N as u32 - 1);
        let ram: &mut [u8] = if self.in_itcm(addr) {
            &mut self.itcm
        } else if self.in_dtcm(addr) {
            &mut self.dtcm
        } else if addr >> 24 == 0x02 {
            &mut self.shared.main_ram
        } else {
            return self.write_rest(addr, bytes);
        };
        io::write_ram(ram, addr, bytes);
    }

    #[inline(never)]
    fn write_rest<const N: usize>(&mut self, addr: u32, bytes: [u8; N]) {
        self.changed = true;
        match addr >> 24 {
            0x04 => return self.write_io(addr & 0xFF_FFFF, &bytes),
            0x06 => {
                for (i, &b) in bytes.iter().enumerate() {
                    self.shared.vram.write(addr + i as u32, b);
                }
                return;
            }
            _ => {}
        }
        if let Some((ram, offset)) = self.memory_mut(addr) {
            ram[offset..offset + N].copy_from_slice(&bytes);
        }
    }
}

impl Arm9Bus {
    /// A byte for the debugger, without side effects
    pub(crate) fn peek(&self, addr: u32) -> u8 {
        if addr >> 24 == 0x04 && !self.in_itcm(addr) && !self.in_dtcm(addr) {
            return self.io.peek(addr & 0xFF_FFFF, &self.shared);
        }
        self.read::<1>(addr)[0]
    }

    /// Where the BIOS's IntrWait looks for the interrupts that the game's
    /// handler has seen
    fn bios_irq_flags(&self) -> u32 {
        (self.dtcm_region & 0xFFFF_F000) + 0x3FF8
    }
}

impl MemoryArm7 for Arm9Bus {
    const ARMV5: bool = true;

    // There is no DS BIOS yet
    fn software_interrupt(cpu: &mut Arm7Tdmi<Self>, number: u32) -> bool {
        io::bios_call(cpu, number)
    }

    fn take_awaited_interrupts(&mut self, flags: u16) -> bool {
        io::take_interrupts(self, self.bios_irq_flags(), flags)
    }

    #[inline]
    fn take_changed(&mut self) -> bool {
        std::mem::take(&mut self.changed)
    }

    #[inline]
    fn irq_pending(&self) -> bool {
        self.io.irq_pending()
    }

    #[inline]
    fn halt_irq_pending(&self) -> bool {
        self.io.halt_irq_pending()
    }

    fn coprocessor_read(&mut self, cp: u32, op1: u32, crn: u32, crm: u32, op2: u32) -> Option<u32> {
        if cp != 15 || op1 != 0 {
            return None;
        }
        Some(match (crn, crm, op2) {
            (0, 0, 0) => 0x4105_9461, // ARM946E-S, revision 1
            (0, 0, 1) => 0x0F0D_2112, // 8 KB instruction and 4 KB data cache
            (0, 0, 2) => 0x0014_0180, // 32 KB ITCM, 16 KB DTCM
            (1, 0, 0) => self.control,
            (9, 1, 0) => self.dtcm_region,
            (9, 1, 1) => self.itcm_region,
            // Caches, write buffer and protection unit: not emulated
            _ => 0,
        })
    }

    fn coprocessor_write(
        &mut self,
        cp: u32,
        op1: u32,
        crn: u32,
        crm: u32,
        op2: u32,
        val: u32,
    ) -> bool {
        if cp != 15 || op1 != 0 {
            return false;
        }
        match (crn, crm, op2) {
            // Bits 3-6 always read as 1
            (1, 0, 0) => self.control = val | 0x78,
            (9, 1, 0) => self.dtcm_region = val,
            (9, 1, 1) => self.itcm_region = val & 0x3E,
            // Wait for interrupt
            (7, 0, 4) | (7, 8, 2) => {
                self.halt_request = true;
                self.changed = true;
            }
            // Caches, write buffer and protection unit: not emulated
            _ => {}
        }
        if matches!(crn, 1 | 9) {
            self.place_tcm();
        }
        true
    }

    fn vector_base(&self) -> u32 {
        if self.control & control::HIGH_VECTORS != 0 {
            0xFFFF_0000
        } else {
            0
        }
    }

    fn take_halt_request(&mut self) -> bool {
        std::mem::take(&mut self.halt_request)
    }

    fn read_byte(&self, addr: u32) -> u8 {
        self.read::<1>(addr)[0]
    }

    fn read_halfword(&self, addr: u32) -> u16 {
        u16::from_le_bytes(self.read(addr))
    }

    fn read_word(&self, addr: u32) -> u32 {
        u32::from_le_bytes(self.read(addr))
    }

    fn write_byte(&mut self, addr: u32, val: u8) {
        self.write(addr, [val]);
    }

    fn write_halfword(&mut self, addr: u32, val: u16) {
        self.write(addr, val.to_le_bytes());
    }

    fn write_word(&mut self, addr: u32, val: u32) {
        self.write(addr, val.to_le_bytes());
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tcm_covers_memory_where_cp15_puts_it() {
        let mut bus = Arm9Bus::new(Shared::new(4 * 1024 * 1024));
        bus.write_word(0x0300_0000, 0x1234_5678);
        assert_eq!(bus.shared.wram[..4], 0x1234_5678u32.to_le_bytes());
        bus.boot_setup();
        // Now DTCM covers $03000000-$03003FFF, and the shared work RAM is
        // the ARM7's
        bus.write_word(0x0300_0000, 0xAABB_CCDD);
        assert_eq!(bus.dtcm[..4], 0xAABB_CCDDu32.to_le_bytes());
        assert_eq!(bus.read_word(0x0300_4000), 0);
        bus.write_byte(0x0400_0247, 0);
        assert_eq!(bus.read_word(0x0300_8000), 0x1234_5678, "mirrored");
        // ITCM is at 0, mirrored up to 32 MB
        bus.write_word(0x0000_8004, 7);
        assert_eq!(bus.read_word(0x0000_0004), 7);
        assert_eq!(bus.vector_base(), 0xFFFF_0000);
        // The interrupt vector branches to the handler caller
        assert_eq!(bus.read_word(0xFFFF_0018), 0xEA00_0038);
        // Moving the DTCM
        assert!(bus.coprocessor_write(15, 0, 9, 1, 0, 0x027C_000A));
        assert_eq!(bus.read_word(0x027C_0000), 0xAABB_CCDD);
        assert_eq!(bus.bios_irq_flags(), 0x027C_3FF8);
        assert_eq!(bus.coprocessor_read(15, 0, 0, 0, 0), Some(0x4105_9461));
    }

    #[test]
    fn divider_and_square_root() {
        let mut bus = Arm9Bus::new(Shared::new(16));
        bus.write_word(0x0400_0290, (-7i32) as u32);
        bus.write_word(0x0400_0298, 2);
        assert_eq!(bus.read_word(0x0400_02A0) as i32, -3);
        assert_eq!(bus.read_word(0x0400_02A8) as i32, -1);
        bus.write_word(0x0400_0298, 0);
        assert_ne!(bus.read_halfword(0x0400_0280) & 0x4000, 0);
        bus.write_word(0x0400_02B8, 1_000_000);
        assert_eq!(bus.read_word(0x0400_02B4), 1000);
    }

    #[test]
    fn dma_copies_to_vram_at_once() {
        let mut bus = Arm9Bus::new(Shared::new(4 * 1024 * 1024));
        bus.write_byte(0x0400_0240, 0x80); // bank A: LCDC
        for i in 0..4 {
            bus.write_word(0x0200_0000 + 4 * i, 0x1111_1111 * (i + 1));
        }
        bus.write_word(0x0400_00B0, 0x0200_0000);
        bus.write_word(0x0400_00B4, 0x0680_0000);
        bus.write_word(0x0400_00B8, 0x8400_0004); // on, 32-bit, 4 words
        assert_eq!(bus.read_word(0x0680_000C), 0x4444_4444);
        assert_eq!(bus.read_word(0x0400_00B8) >> 31, 0);
    }

    #[test]
    fn dma_reads_and_writes_io_registers() {
        let mut bus = Arm9Bus::new(Shared::new(4 * 1024 * 1024));
        // Games clear the display registers with a DMA from an I/O register
        bus.write_word(0x0400_0010, 0x0012_0034);
        bus.write_word(0x0400_00E0, 0x0055_0066); // DMA fill data
        bus.write_word(0x0400_00B0, 0x0400_00E0);
        bus.write_word(0x0400_00B4, 0x0400_0004);
        bus.write_word(0x0400_00B8, 0x8500_0004); // on, 32-bit, source fixed
        assert_eq!(bus.io.reg32(0x10), 0x0055_0066);
        assert_eq!(bus.read_word(0x0400_00B8) >> 31, 0);
        // A copy over the DMA's own registers ends
        bus.write_word(0x0200_0000, 0x8400_0001);
        bus.write_word(0x0400_00B0, 0x0200_0000);
        bus.write_word(0x0400_00B4, 0x0400_00B8);
        bus.write_word(0x0400_00B8, 0x8400_0001);
        assert_eq!(bus.read_word(0x0400_00B8), 0x0400_0001);
    }
}

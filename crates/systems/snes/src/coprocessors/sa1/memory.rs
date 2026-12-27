//! The memory maps of the two CPUs, and the registers of the SA-1

use emu_core::cpu_65c816::Memory65c816;
use emu_core::logging::{log, LogCategory, LogLevel};
use serde::{Deserialize, Serialize};
use std::cell::Cell;

/// Master clock cycles in a line of the timer when it follows the picture
const CLOCKS_PER_LINE: u32 = 1364;
/// Master clock cycles in a line, and lines, when the timer is an 18-bit counter
const LINEAR_CLOCKS_PER_LINE: u32 = 2048;
const LINEAR_LINES: u32 = 512;

const SUM_MASK: u64 = (1 << 40) - 1;

/// Interrupts of the SA-1's CPU. Their vectors are in registers, not in ROM.
#[derive(Clone, Copy, PartialEq)]
pub enum Interrupt {
    Reset,
    Nmi,
    Irq,
}

/// Bits in $2200, $220A, $220B and $2301
mod sa1_flag {
    pub const IRQ: u8 = 0x80;
    pub const TIMER: u8 = 0x40;
    pub const DMA: u8 = 0x20;
    pub const NMI: u8 = 0x10;
}

/// Bits in $2201, $2202, $2209 and $2300
mod snes_flag {
    pub const IRQ: u8 = 0x80;
    pub const CHARACTER_DMA: u8 = 0x20;
}

#[derive(Serialize, Deserialize)]
pub struct Sa1Memory {
    /// Not part of a save state
    #[serde(skip)]
    rom: Vec<u8>,
    #[serde(with = "emu_core::serde_state::blob")]
    pub(super) iram: Vec<u8>,
    /// Battery RAM. The size is a power of two.
    #[serde(with = "emu_core::serde_state::blob")]
    pub(super) bw_ram: Vec<u8>,
    lines_per_frame: u32,

    /// $2200: control of the SA-1, and a message to it
    ccnt: u8,
    /// $2209: vectors of the SNES CPU, and a message to it
    scnt: u8,
    /// $2201: interrupts that reach the SNES CPU
    snes_irq_enable: u8,
    /// $2300: interrupts asked for, until $2202 clears them
    pub(super) snes_irq_flags: u8,
    /// $220A: interrupts that reach the SA-1
    sa1_irq_enable: u8,
    /// $2301: interrupts asked for, until $220B clears them
    pub(super) sa1_irq_flags: u8,
    /// An NMI is taken once for each request
    nmi_pending: bool,
    /// $2203-$2208: vectors of the SA-1
    reset_vector: u16,
    nmi_vector: u16,
    irq_vector: u16,
    /// $220C-$220F: vectors that the SNES CPU can use in place of those in ROM
    snes_nmi_vector: u16,
    snes_irq_vector: u16,

    /// $2210: timer mode
    tmc: u8,
    hcnt: u16,
    vcnt: u16,
    /// Position of the timer in master clock cycles
    timer: u32,
    timer_latch: Cell<u32>,

    /// $2220-$2223: 1 MB blocks of the ROM
    rom_banks: [u8; 4],
    /// $2224, $2225: the part of the BW-RAM at $6000-$7FFF for each CPU
    snes_window: u8,
    sa1_window: u8,
    /// $2226, $2227: each CPU's permission to write in the protected BW-RAM
    snes_write_enable: u8,
    sa1_write_enable: u8,
    /// $2228: size of the protected BW-RAM
    protected_area: u8,
    /// $2229, $222A: blocks of 256 bytes in I-RAM that each CPU may write
    snes_iram_enable: u8,
    sa1_iram_enable: u8,

    /// $2230: DMA control
    pub(super) dcnt: u8,
    /// $2231: format of the character conversion
    pub(super) cdma: u8,
    pub(super) dma_source: u32,
    pub(super) dma_destination: u32,
    pub(super) dma_count: u16,
    /// The SNES CPU reads converted tiles from the BW-RAM
    pub(super) converts_for_snes: bool,
    /// Line of the tile that the SA-1 converts next
    pub(super) conversion_line: u8,
    /// $223F: two bits per pixel in the bitmap view, not four
    bitmap_format: u8,
    /// $2240-$224F: pixels to convert
    pub(super) bitmap_registers: [u8; 16],

    /// $2250-$2254: arithmetic unit
    math_control: u8,
    math_a: u16,
    math_b: u16,
    math_result: u64,
    math_overflow: bool,

    /// $2258-$225B: reader of bit streams
    bits_control: u8,
    /// Address in bits: 24 bits and a bit number
    bits_position: Cell<u32>,

    /// Extra cycles of the SA-1 for slow memory and DMA
    pub(super) wait_cycles: Cell<u32>,
    /// The SNES CPU used the ROM in its last instruction, so the SA-1 waits for it
    snes_uses_rom: bool,
    /// Accesses of the SNES CPU to I-RAM and BW-RAM in its last instruction. Each can
    /// hold up the SA-1 once.
    /// Not in states of version 0.0.47 and older.
    #[serde(default)]
    snes_uses_iram: Cell<u8>,
    #[serde(default)]
    snes_uses_bw_ram: Cell<u8>,
    #[serde(skip)]
    vector: Option<u16>,
}

fn set_low(word: &mut u16, value: u8) {
    *word = *word & 0xFF00 | u16::from(value);
}

fn set_high(word: &mut u16, value: u8) {
    *word = *word & 0x00FF | u16::from(value) << 8;
}

fn set_byte(word: &mut u32, byte: u16, value: u8) {
    let shift = byte * 8;
    *word = *word & !(0xFF << shift) | u32::from(value) << shift;
}

/// Banks $00-$3F and $80-$BF
fn is_system_bank(addr: u32) -> bool {
    addr & 0x40_0000 == 0
}

pub fn is_mapped_for_snes(addr: u32) -> bool {
    match (is_system_bank(addr), addr & 0xFFFF) {
        // $230E is said to hold a version, but reads as open bus
        (true, 0x230E) => false,
        (true, 0x2200..=0x23FF | 0x3000..=0x37FF | 0x6000..=0xFFFF) => true,
        (true, _) => false,
        // $7E and $7F, the work RAM, never get here
        (false, _) => true,
    }
}

impl Sa1Memory {
    pub fn new(rom: Vec<u8>, bw_ram_size: usize, lines_per_frame: u32) -> Self {
        assert!(bw_ram_size.is_power_of_two());
        Self {
            rom,
            iram: vec![0; 0x800],
            bw_ram: vec![0; bw_ram_size],
            lines_per_frame,
            ccnt: 0x20,
            scnt: 0,
            snes_irq_enable: 0,
            snes_irq_flags: 0,
            sa1_irq_enable: 0,
            sa1_irq_flags: 0,
            nmi_pending: false,
            reset_vector: 0,
            nmi_vector: 0,
            irq_vector: 0,
            snes_nmi_vector: 0,
            snes_irq_vector: 0,
            tmc: 0,
            hcnt: 0,
            vcnt: 0,
            timer: 0,
            timer_latch: Cell::new(0),
            rom_banks: [0, 1, 2, 3],
            snes_window: 0,
            sa1_window: 0,
            snes_write_enable: 0,
            sa1_write_enable: 0,
            protected_area: 0x0F,
            snes_iram_enable: 0,
            sa1_iram_enable: 0,
            dcnt: 0,
            cdma: 0,
            dma_source: 0,
            dma_destination: 0,
            dma_count: 0,
            converts_for_snes: false,
            conversion_line: 0,
            bitmap_format: 0,
            bitmap_registers: [0; 16],
            math_control: 0,
            math_a: 0,
            math_b: 0,
            math_result: 0,
            math_overflow: false,
            bits_control: 0,
            bits_position: Cell::new(0),
            wait_cycles: Cell::new(0),
            snes_uses_rom: false,
            snes_uses_iram: Cell::new(0),
            snes_uses_bw_ram: Cell::new(0),
            vector: None,
        }
    }

    /// The state after a reset, with the memories as they are
    pub fn reset(&mut self) {
        let rom = std::mem::take(&mut self.rom);
        let mut new = Self::new(rom, self.bw_ram.len(), self.lines_per_frame);
        std::mem::swap(&mut new.iram, &mut self.iram);
        std::mem::swap(&mut new.bw_ram, &mut self.bw_ram);
        *self = new;
    }

    /// Continue from a save state. Nothing changes on an error.
    pub fn restore(&mut self, mut state: Self) -> Result<(), String> {
        if state.iram.len() != self.iram.len()
            || state.bw_ram.len() != self.bw_ram.len()
            || state.lines_per_frame != self.lines_per_frame
        {
            return Err("SA-1 state does not match this cartridge".to_string());
        }
        state.rom = std::mem::take(&mut self.rom);
        *self = state;
        Ok(())
    }

    pub fn bw_ram(&self) -> &[u8] {
        &self.bw_ram
    }

    pub fn bw_ram_mut(&mut self) -> &mut [u8] {
        &mut self.bw_ram
    }

    // === Interrupts and control ===

    pub fn in_reset(&self) -> bool {
        self.ccnt & 0x20 != 0
    }

    /// Held in reset, or told to wait
    pub fn is_halted(&self) -> bool {
        self.ccnt & 0x60 != 0
    }

    pub fn snes_irq(&self) -> bool {
        self.snes_irq_flags & self.snes_irq_enable != 0
    }

    /// The interrupt that the SA-1's CPU sees now
    pub fn take_interrupt(&mut self) -> Option<Interrupt> {
        if std::mem::take(&mut self.nmi_pending) {
            return Some(Interrupt::Nmi);
        }
        let lines = sa1_flag::IRQ | sa1_flag::TIMER | sa1_flag::DMA;
        (self.sa1_irq_flags & self.sa1_irq_enable & lines != 0).then_some(Interrupt::Irq)
    }

    /// Until [`Self::end_vector`], everything the SA-1 reads is this vector
    pub fn begin_vector(&mut self, interrupt: Interrupt) {
        self.vector = Some(match interrupt {
            Interrupt::Reset => self.reset_vector,
            Interrupt::Nmi => self.nmi_vector,
            Interrupt::Irq => self.irq_vector,
        });
    }

    pub fn end_vector(&mut self) {
        self.vector = None;
    }

    pub fn take_wait_cycles(&mut self) -> u32 {
        self.wait_cycles.take()
    }

    pub fn snes_instruction_done(&mut self) {
        self.snes_uses_rom = false;
        self.snes_uses_iram.set(0);
        self.snes_uses_bw_ram.set(0);
    }

    /// The SNES CPU reads or writes a memory that both have.
    fn note_snes_access(&self, addr: u32) {
        let uses = match (is_system_bank(addr), addr & 0xFFFF) {
            (true, 0x3000..=0x37FF) => &self.snes_uses_iram,
            (true, 0x6000..=0x7FFF) => &self.snes_uses_bw_ram,
            (false, _) if addr & 0xF0_0000 == 0x40_0000 => &self.snes_uses_bw_ram,
            _ => return,
        };
        uses.set(uses.get().saturating_add(1));
    }

    /// The SA-1 uses BW-RAM: that takes two cycles, and two more while the SNES CPU has it.
    fn wait_for_bw_ram(&self) {
        self.wait(1);
        self.wait_for_snes(&self.snes_uses_bw_ram);
    }

    fn wait_for_snes(&self, uses: &Cell<u8>) {
        if let Some(left) = uses.get().checked_sub(1) {
            uses.set(left);
            self.wait(2);
        }
    }

    // === Timer ===

    /// Clocks in a line, and lines
    fn timer_size(&self) -> (u32, u32) {
        if self.tmc & 0x80 != 0 {
            (LINEAR_CLOCKS_PER_LINE, LINEAR_LINES)
        } else {
            (CLOCKS_PER_LINE, self.lines_per_frame)
        }
    }

    pub fn advance_timer(&mut self, clocks: u32) {
        let (line, lines) = self.timer_size();
        let frame = line * lines;
        let start = self.timer;
        let end = start + clocks;
        self.timer = end % frame;

        let dot = u32::from(self.hcnt) * 4;
        let (target, period) = match self.tmc & 3 {
            0 => return,
            1 => (dot, line),
            2 => (u32::from(self.vcnt) * line, frame),
            _ => (u32::from(self.vcnt) * line + dot, frame),
        };
        if self.tmc & 1 != 0 && dot >= line || target >= frame {
            return;
        }
        // How many times the target is passed up to and including a position
        let passed = |position: u32| (position + period - target) / period;
        if passed(end) != passed(start) {
            self.sa1_irq_flags |= sa1_flag::TIMER;
        }
    }

    // === Memories ===

    /// ROM as both CPUs see it. `None` where it is not mapped.
    fn rom_offset(&self, addr: u32) -> Option<usize> {
        let (block, offset, fixed) = if addr & 0x40_8000 == 0x00_8000 {
            // $00-$1F, $20-$3F, $80-$9F and $A0-$BF: 32 KB in each bank
            let block = (addr >> 22 & 2 | addr >> 21 & 1) as usize;
            let offset = (addr & 0x1F_0000) >> 1 | addr & 0x7FFF;
            // Bit 7 says if this area follows the register too
            (block, offset, self.rom_banks[block] & 0x80 == 0)
        } else if addr & 0xC0_0000 == 0xC0_0000 {
            ((addr >> 20 & 3) as usize, addr & 0x0F_FFFF, false)
        } else {
            return None;
        };
        let bank = if fixed {
            block
        } else {
            usize::from(self.rom_banks[block] & 7)
        };
        Some(bank << 20 | offset as usize)
    }

    fn read_rom(&self, addr: u32) -> Option<u8> {
        let offset = self.rom_offset(addr)?;
        Some(self.rom[offset % self.rom.len()])
    }

    pub(super) fn read_bw_ram(&self, offset: u32) -> u8 {
        self.bw_ram[offset as usize & (self.bw_ram.len() - 1)]
    }

    /// Whether the protection lets a CPU write here. Either CPU opens it for both.
    fn may_write_bw_ram(&self, offset: u32) -> bool {
        let offset = offset as usize & (self.bw_ram.len() - 1);
        (self.snes_write_enable | self.sa1_write_enable) & 0x80 != 0
            || offset >= 0x100 << (self.protected_area & 0x0F).min(0x0A)
    }

    fn write_bw_ram(&mut self, offset: u32, value: u8) {
        if self.may_write_bw_ram(offset) {
            let mask = self.bw_ram.len() - 1;
            self.bw_ram[offset as usize & mask] = value;
        }
    }

    /// Byte, shift and mask of a pixel when each has an address of its own
    fn bitmap_pixel(&self, pixel: u32) -> (u32, u32, u8) {
        if self.bitmap_format & 0x80 != 0 {
            (pixel >> 2, (pixel & 3) * 2, 0x03)
        } else {
            (pixel >> 1, (pixel & 1) * 4, 0x0F)
        }
    }

    fn read_bitmap(&self, pixel: u32) -> u8 {
        let (offset, shift, mask) = self.bitmap_pixel(pixel);
        self.read_bw_ram(offset) >> shift & mask
    }

    fn write_bitmap(&mut self, pixel: u32, value: u8) {
        let (offset, shift, mask) = self.bitmap_pixel(pixel);
        let others = self.read_bw_ram(offset) & !(mask << shift);
        self.write_bw_ram(offset, others | (value & mask) << shift);
    }

    /// Any memory for the DMA and the bit reader: banks $40-$4F are BW-RAM, and
    /// in the system banks $6000-$7FFF is the SA-1's window
    fn read_memory(&self, addr: u32) -> u8 {
        if let Some(value) = self.read_rom(addr) {
            return value;
        }
        match (is_system_bank(addr), addr & 0xFFFF) {
            (true, 0x0000..=0x07FF | 0x3000..=0x37FF) => self.iram[addr as usize & 0x7FF],
            (true, 0x6000..=0x7FFF) => {
                self.read_bw_ram(u32::from(self.sa1_window & 0x1F) << 13 | addr & 0x1FFF)
            }
            (false, _) if addr & 0xF0_0000 == 0x40_0000 => self.read_bw_ram(addr & 0x0F_FFFF),
            _ => 0,
        }
    }

    pub(super) fn read_rom_for_dma(&self, addr: u32) -> u8 {
        self.read_rom(addr).unwrap_or(0)
    }

    // === The SNES CPU's side ===

    pub fn snes_read(&mut self, addr: u32) -> u8 {
        // Vectors of the SNES CPU that the SA-1 has replaced
        match addr {
            0xFFEA if self.scnt & 0x10 != 0 => return self.snes_nmi_vector as u8,
            0xFFEB if self.scnt & 0x10 != 0 => return (self.snes_nmi_vector >> 8) as u8,
            0xFFEE if self.scnt & 0x40 != 0 => return self.snes_irq_vector as u8,
            0xFFEF if self.scnt & 0x40 != 0 => return (self.snes_irq_vector >> 8) as u8,
            _ => {}
        }
        if let Some(value) = self.read_rom(addr) {
            self.snes_uses_rom = true;
            return value;
        }
        self.note_snes_access(addr);
        match (is_system_bank(addr), addr & 0xFFFF) {
            (true, 0x2300) => self.snes_irq_flags & 0xA0 | self.scnt & 0x5F,
            (true, 0x3000..=0x37FF) => self.iram[addr as usize & 0x7FF],
            (true, 0x6000..=0x7FFF) => {
                let window = u32::from(self.snes_window & 0x1F) << 13;
                self.snes_read_bw_ram(window | addr & 0x1FFF)
            }
            (false, _) if addr & 0xF0_0000 == 0x40_0000 => self.snes_read_bw_ram(addr & 0x0F_FFFF),
            _ => 0,
        }
    }

    fn snes_read_bw_ram(&mut self, offset: u32) -> u8 {
        if self.converts_for_snes {
            self.read_converted(offset)
        } else {
            self.read_bw_ram(offset)
        }
    }

    pub fn snes_write(&mut self, addr: u32, value: u8) {
        self.note_snes_access(addr);
        match (is_system_bank(addr), addr & 0xFFFF) {
            (true, register @ 0x2200..=0x23FF) => self.snes_write_register(register as u16, value),
            (true, 0x3000..=0x37FF) => {
                if self.snes_iram_enable >> (addr >> 8 & 7) & 1 != 0 {
                    self.iram[addr as usize & 0x7FF] = value;
                }
            }
            (true, 0x6000..=0x7FFF) => {
                let window = u32::from(self.snes_window & 0x1F) << 13;
                self.write_bw_ram(window | addr & 0x1FFF, value);
            }
            (false, _) if addr & 0xF0_0000 == 0x40_0000 => {
                self.write_bw_ram(addr & 0x0F_FFFF, value)
            }
            _ => {}
        }
    }

    fn snes_write_register(&mut self, register: u16, value: u8) {
        log(LogCategory::Bus, LogLevel::Trace, || {
            format!("SA-1: SNES writes ${register:04X} = ${value:02X}")
        });
        match register {
            0x2200 => {
                self.ccnt = value;
                self.sa1_irq_flags |= value & (sa1_flag::IRQ | sa1_flag::NMI);
                if value & self.sa1_irq_enable & sa1_flag::NMI != 0 {
                    self.nmi_pending = true;
                }
            }
            0x2201 => self.snes_irq_enable = value & 0xA0,
            0x2202 => self.snes_irq_flags &= !value,
            0x2203 => set_low(&mut self.reset_vector, value),
            0x2204 => set_high(&mut self.reset_vector, value),
            0x2205 => set_low(&mut self.nmi_vector, value),
            0x2206 => set_high(&mut self.nmi_vector, value),
            0x2207 => set_low(&mut self.irq_vector, value),
            0x2208 => set_high(&mut self.irq_vector, value),
            0x2220..=0x2223 => self.rom_banks[usize::from(register & 3)] = value,
            0x2224 => self.snes_window = value,
            0x2226 => self.snes_write_enable = value,
            0x2228 => self.protected_area = value,
            0x2229 => self.snes_iram_enable = value,
            0x2231..=0x2237 => self.write_dma_register(register, value),
            _ => {}
        }
    }

    // === The SA-1's side ===

    fn sa1_read_register(&self, register: u16) -> u8 {
        let result = |byte: u32| (self.math_result >> (byte * 8)) as u8;
        let line = self.timer_size().0;
        let latch = self.timer_latch.get();
        match register {
            0x2301 => self.sa1_irq_flags & 0xF0 | self.ccnt & 0x0F,
            0x2302 => {
                self.timer_latch.set(self.timer);
                (self.timer % line / 4) as u8
            }
            0x2303 => ((latch % line / 4) >> 8) as u8,
            0x2304 => (latch / line) as u8,
            0x2305 => ((latch / line) >> 8) as u8,
            0x2306..=0x230A => result(u32::from(register - 0x2306)),
            0x230B => u8::from(self.math_overflow) << 7,
            0x230C => self.peek_bits() as u8,
            0x230D => {
                let value = self.peek_bits() >> 8;
                if self.bits_control & 0x80 != 0 {
                    self.skip_bits();
                }
                value as u8
            }
            _ => 0,
        }
    }

    fn sa1_write_register(&mut self, register: u16, value: u8) {
        log(LogCategory::Bus, LogLevel::Trace, || {
            format!("SA-1: writes ${register:04X} = ${value:02X}")
        });
        match register {
            0x2209 => {
                self.scnt = value;
                self.snes_irq_flags |= value & snes_flag::IRQ;
            }
            0x220A => {
                let enabled = value & !self.sa1_irq_enable;
                if enabled & self.sa1_irq_flags & sa1_flag::NMI != 0 {
                    self.nmi_pending = true;
                }
                self.sa1_irq_enable = value;
            }
            0x220B => {
                self.sa1_irq_flags &= !value;
                self.nmi_pending &= value & sa1_flag::NMI == 0;
            }
            0x220C => set_low(&mut self.snes_nmi_vector, value),
            0x220D => set_high(&mut self.snes_nmi_vector, value),
            0x220E => set_low(&mut self.snes_irq_vector, value),
            0x220F => set_high(&mut self.snes_irq_vector, value),
            0x2210 => {
                // The counters keep their values when the length of a line changes
                let old = self.timer_size().0;
                self.tmc = value;
                let (line, lines) = self.timer_size();
                let (h, v) = (self.timer % old, self.timer / old);
                self.timer = v % lines * line + h % line;
            }
            0x2211 => self.timer = 0,
            0x2212 => set_low(&mut self.hcnt, value),
            0x2213 => set_high(&mut self.hcnt, value & 1),
            0x2214 => set_low(&mut self.vcnt, value),
            0x2215 => set_high(&mut self.vcnt, value & 1),
            0x2225 => self.sa1_window = value,
            0x2227 => self.sa1_write_enable = value,
            0x222A => self.sa1_iram_enable = value,
            0x2230..=0x2239 | 0x2240..=0x224F => self.write_dma_register(register, value),
            0x223F => self.bitmap_format = value,
            0x2250 => {
                self.math_control = value;
                if value & 2 != 0 {
                    self.math_result = 0;
                }
            }
            0x2251 => set_low(&mut self.math_a, value),
            0x2252 => set_high(&mut self.math_a, value),
            0x2253 => set_low(&mut self.math_b, value),
            0x2254 => {
                set_high(&mut self.math_b, value);
                self.calculate();
            }
            0x2258 => {
                self.bits_control = value;
                if value & 0x80 == 0 {
                    self.skip_bits();
                }
            }
            0x2259..=0x225B => {
                let mut addr = self.bits_position.get() >> 3;
                set_byte(&mut addr, register - 0x2259, value);
                self.bits_position.set(addr << 3);
            }
            _ => {}
        }
    }

    fn write_dma_register(&mut self, register: u16, value: u8) {
        match register {
            0x2230 => self.dcnt = value,
            0x2231 => self.cdma = value,
            0x2232..=0x2234 => set_byte(&mut self.dma_source, register - 0x2232, value),
            0x2235..=0x2237 => set_byte(&mut self.dma_destination, register - 0x2235, value),
            0x2238 => set_low(&mut self.dma_count, value),
            0x2239 => set_high(&mut self.dma_count, value),
            _ => self.bitmap_registers[usize::from(register & 15)] = value,
        }
        self.dma_register_written(register);
    }

    /// The DMA has ended
    pub(super) fn raise_dma_irq(&mut self) {
        self.sa1_irq_flags |= sa1_flag::DMA;
    }

    /// The first converted tile is ready for the SNES CPU
    pub(super) fn raise_character_irq(&mut self) {
        self.snes_irq_flags |= snes_flag::CHARACTER_DMA;
    }

    fn calculate(&mut self) {
        let a = self.math_a as i16;
        if self.math_control & 2 != 0 {
            let product = i64::from(a) * i64::from(self.math_b as i16);
            let sum = self.math_result.wrapping_add(product as u64);
            // Set by the carry out of 40 bits, also from adding a negative product
            self.math_overflow = sum > SUM_MASK;
            self.math_result = sum & SUM_MASK;
        } else if self.math_control & 1 != 0 {
            // Signed dividend, unsigned divisor and a remainder that is never negative
            let (dividend, divisor) = (i32::from(a), i32::from(self.math_b));
            let (quotient, remainder) = if divisor == 0 {
                (if a < 0 { 1 } else { -1 }, dividend.abs())
            } else {
                (dividend.div_euclid(divisor), dividend.rem_euclid(divisor))
            };
            self.math_result = u64::from(remainder as u16) << 16 | u64::from(quotient as u16);
            self.math_a = 0;
        } else {
            let product = i32::from(a) * i32::from(self.math_b as i16);
            self.math_result = u64::from(product as u32);
        }
        self.math_b = 0;
    }

    /// The next 16 bits of the bit stream
    fn peek_bits(&self) -> u16 {
        let position = self.bits_position.get();
        let byte = |n: u32| u32::from(self.read_memory(((position >> 3) + n) & 0xFF_FFFF));
        ((byte(0) | byte(1) << 8 | byte(2) << 16) >> (position & 7)) as u16
    }

    fn skip_bits(&self) {
        let count = match self.bits_control & 0x0F {
            0 => 16,
            count => u32::from(count),
        };
        let position = self.bits_position.get() + count;
        self.bits_position.set(position & 0x7FF_FFFF);
    }

    fn wait(&self, cycles: u32) {
        self.wait_cycles.set(self.wait_cycles.get() + cycles);
    }
}

/// The SA-1's CPU
impl Memory65c816 for Sa1Memory {
    fn read(&self, addr: u32) -> u8 {
        if let Some(vector) = self.vector {
            return vector.to_le_bytes()[addr as usize & 1];
        }
        if let Some(value) = self.read_rom(addr) {
            if self.snes_uses_rom {
                self.wait(1);
            }
            return value;
        }
        match (is_system_bank(addr), addr & 0xFFFF) {
            (true, register @ 0x2200..=0x23FF) => self.sa1_read_register(register as u16),
            (true, 0x6000..=0x7FFF) if self.sa1_window & 0x80 != 0 => {
                self.wait_for_bw_ram();
                self.read_bitmap(u32::from(self.sa1_window & 0x7F) << 13 | addr & 0x1FFF)
            }
            (false, _) if addr & 0xF0_0000 == 0x60_0000 => {
                self.wait_for_bw_ram();
                self.read_bitmap(addr & 0x0F_FFFF)
            }
            (system, offset) => {
                if !system || offset >= 0x6000 {
                    self.wait_for_bw_ram();
                } else if matches!(offset, 0x0000..=0x07FF | 0x3000..=0x37FF) {
                    self.wait_for_snes(&self.snes_uses_iram);
                }
                self.read_memory(addr)
            }
        }
    }

    fn write(&mut self, addr: u32, value: u8) {
        match (is_system_bank(addr), addr & 0xFFFF) {
            (true, register @ 0x2200..=0x23FF) => self.sa1_write_register(register as u16, value),
            (true, 0x0000..=0x07FF | 0x3000..=0x37FF) => {
                self.wait_for_snes(&self.snes_uses_iram);
                if self.sa1_iram_enable >> (addr >> 8 & 7) & 1 != 0 {
                    self.iram[addr as usize & 0x7FF] = value;
                }
            }
            (true, 0x6000..=0x7FFF) => {
                self.wait_for_bw_ram();
                let offset = addr & 0x1FFF;
                if self.sa1_window & 0x80 != 0 {
                    self.write_bitmap(u32::from(self.sa1_window & 0x7F) << 13 | offset, value);
                } else {
                    self.write_bw_ram(u32::from(self.sa1_window & 0x1F) << 13 | offset, value);
                }
            }
            (false, _) => match addr & 0xF0_0000 {
                0x40_0000 => {
                    self.wait_for_bw_ram();
                    self.write_bw_ram(addr & 0x0F_FFFF, value);
                }
                0x60_0000 => {
                    self.wait_for_bw_ram();
                    self.write_bitmap(addr & 0x0F_FFFF, value);
                }
                _ => {}
            },
            _ => {}
        }
    }
}

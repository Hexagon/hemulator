//! The registers in the memory range of a GeForce 3
//!
//! Registers have 32 bits and are at multiples of four. The processor's accesses come
//! byte by byte, in the order of their addresses: a register is written with its last
//! byte. The ports of the VGA, the instance memory and the ROM have bytes.

use super::fifo::USER;
use super::*;
use crate::vga::Vga;

const PMC_BOOT: u32 = 0x00_0000;
const PMC_INTERRUPT: u32 = 0x00_0100;
const PMC_INTERRUPT_ENABLE: u32 = 0x00_0140;
const PMC_ENABLE: u32 = 0x00_0200;
/// Type of the memory, in bits 8 and 9: DDR
const PBUS_MEMORY_TYPE: u32 = 0x00_1218;
/// The configuration space of the PCI function
const PBUS_CONFIG: u32 = 0x00_1800;
const PTIMER_INTERRUPT: u32 = 0x00_9100;
const PTIMER_ENABLE: u32 = 0x00_9140;
const PTIMER_NUMERATOR: u32 = 0x00_9200;
const PTIMER_DENOMINATOR: u32 = 0x00_9210;
const PTIMER_LOW: u32 = 0x00_9400;
const PTIMER_HIGH: u32 = 0x00_9410;
const PTIMER_ALARM: u32 = 0x00_9420;
const PFB_CONFIG_0: u32 = 0x10_0200;
const PFB_CONFIG_1: u32 = 0x10_0204;
const PFB_SIZE: u32 = 0x10_020C;
const PEXTDEV_STRAPS: u32 = 0x10_1000;
const PROM: u32 = 0x30_0000;
const PCRTC_INTERRUPT: u32 = 0x60_0100;
const PCRTC_ENABLE: u32 = 0x60_0140;
const PCRTC_START: u32 = 0x60_0800;
pub(super) const PCRTC_CONFIG: u32 = 0x60_0804;
pub(super) const PCRTC_CURSOR_ADDRESS: u32 = 0x60_080C;
const PCRTC_CURSOR: u32 = 0x60_0810;
const PRAMDAC_CURSOR: u32 = 0x68_0300;
const PRAMDAC_NVPLL: u32 = 0x68_0500;
const PRAMDAC_MPLL: u32 = 0x68_0504;
const PRAMDAC_VPLL: u32 = 0x68_0508;
const PRAMDAC_SELECT: u32 = 0x68_050C;
const PRAMDAC_GENERAL: u32 = 0x68_0600;
const PRAMIN: u32 = 0x70_0000;

// Of PMC_INTERRUPT
const FROM_FIFO: u32 = 1 << 8;
const FROM_GRAPH: u32 = 1 << 12;
const FROM_TIMER: u32 = 1 << 20;
const FROM_CRTC: u32 = 1 << 24;
const FROM_SOFTWARE: u32 = 1 << 31;

/// What an address stands for
enum Place {
    /// A port of the VGA
    Port(u16),
    Instance(usize),
    Rom(usize),
    Register,
}

fn place(offset: u32) -> Place {
    match offset {
        // The ports are repeated for the sequencer and the graphics controller,
        // the CRT and attribute controllers, and the DAC.
        0x0C_03C2..=0x0C_03C5 | 0x0C_03CC..=0x0C_03CF => Place::Port(offset as u16 & 0xFFF),
        // Not the four ports that lead back to the registers
        0x60_13B4..=0x60_13B5 | 0x60_13BA | 0x60_13C0..=0x60_13C2 => {
            Place::Port(offset as u16 & 0xFFF)
        }
        0x60_13D4..=0x60_13D5 | 0x60_13DA => Place::Port(offset as u16 & 0xFFF),
        0x68_13C6..=0x68_13C9 => Place::Port(offset as u16 & 0xFFF),
        PRAMIN..0x80_0000 => Place::Instance((offset - PRAMIN) as usize),
        PROM..0x32_0000 => Place::Rom((offset - PROM) as usize),
        _ => Place::Register,
    }
}

impl Vga {
    /// Display and command engine state for diagnosing a blank screen.
    /// Reads only the emulated state; does not change indexes or interrupt flags.
    pub fn nv20_debug_summary(&self) -> Option<String> {
        use std::fmt::Write as _;

        let nv = self.nv.as_ref()?;
        let (width, height) = self.resolution();
        let mut summary = format!(
            "GeForce 3 (NV20)\n\
             Resolution: {width}x{height}\n\
             Packed pixel depth: {}\n\
             VGA sequencer SR01: {:#04X}\n\
             VGA attribute index: {:#04X}\n\
             VGA CRTC CR13: {:#04X}\n\
             NV CRTC CR19: {:#04X}\n\
             NV CRTC CR28: {:#04X}\n\
             Scanout start (dwords in packed mode): {:#010X}\n\
             Latched start (dwords in packed mode): {:#010X}\n\
             Line offset (8-byte units in packed mode): {}\n\
             Interrupt line: {}\n",
            nv.regs.depth(),
            self.seq[1],
            self.attr_index,
            self.crtc[0x13],
            nv.regs.crtc[CR_OFFSET],
            nv.regs.crtc[CR_PIXEL],
            self.start_address(),
            self.latched.0,
            self.line_offset(),
            self.nv_interrupt(),
        );
        for (name, register) in [
            ("PCI command/status", PBUS_CONFIG + 4),
            ("PCI BAR0", PBUS_CONFIG + 0x10),
            ("PCI BAR1", PBUS_CONFIG + 0x14),
            ("PCI expansion ROM", PBUS_CONFIG + 0x30),
            ("PMC_INTERRUPT", PMC_INTERRUPT),
            ("PMC_INTERRUPT_ENABLE", PMC_INTERRUPT_ENABLE),
            ("PFIFO_INTERRUPT", 0x00_2100),
            ("PFIFO_DMA_STATE", 0x00_3228),
            ("PFIFO_DMA_PUT", 0x00_3240),
            ("PFIFO_DMA_GET", 0x00_3244),
            ("PGRAPH_INTERRUPT", 0x40_0100),
            ("PCRTC_INTERRUPT", PCRTC_INTERRUPT),
            ("PCRTC_ENABLE", PCRTC_ENABLE),
            ("PCRTC_START", PCRTC_START),
            ("PCRTC_CURSOR", PCRTC_CURSOR),
            ("PRAMDAC_VPLL", PRAMDAC_VPLL),
            ("PRAMDAC_SELECT", PRAMDAC_SELECT),
            ("PRAMDAC_GENERAL", PRAMDAC_GENERAL),
        ] {
            let value =
                u32::from_le_bytes([0, 1, 2, 3].map(|i| self.nv_register_read(register + i)));
            writeln!(summary, "{name}: {value:#010X}").expect("writing to a String cannot fail");
        }
        Some(summary)
    }

    /// Read a byte of the registers of a GeForce 3
    pub fn nv_register_read(&self, offset: u32) -> u8 {
        let Some(nv) = &self.nv else {
            return 0xFF;
        };
        let offset = offset & (REGISTERS_SIZE - 1);
        match place(offset) {
            Place::Port(port) => self.io_read(port),
            Place::Instance(at) => self.memory[instance_address(self.memory.len(), at)],
            Place::Rom(at) => self.nv_rom_read(at).unwrap_or(0xFF),
            Place::Register => {
                let v = nv.read(offset & !3, &self.memory);
                v.to_le_bytes()[offset as usize & 3]
            }
        }
    }

    /// Write a byte of the registers of a GeForce 3
    pub fn nv_register_write(&mut self, offset: u32, v: u8) {
        let offset = offset & (REGISTERS_SIZE - 1);
        match place(offset) {
            Place::Port(port) => self.io_write(port, v),
            Place::Rom(_) => {}
            Place::Instance(at) => {
                if self.nv.is_some() {
                    let at = instance_address(self.memory.len(), at);
                    self.memory[at] = v;
                }
            }
            Place::Register => {
                let Some(nv) = &mut self.nv else {
                    return;
                };
                let shift = (offset & 3) * 8;
                nv.write_latch = nv.write_latch & !(0xFF << shift) | (v as u32) << shift;
                if offset & 3 == 3 {
                    nv.write(offset & !3, nv.write_latch, &mut self.memory);
                }
            }
        }
    }

    /// Read a byte of the same ROM through the PCI expansion ROM or PROM registers.
    pub fn nv_rom_read(&self, offset: usize) -> Option<u8> {
        self.nv.as_ref()?.rom.get(offset).copied()
    }

    /// Read a byte of the memory of a GeForce 3
    #[inline]
    pub fn nv_memory_read(&self, offset: u32) -> u8 {
        match (offset as usize) < self.memory.len() {
            true => self.nv_byte(offset as usize),
            false => 0xFF,
        }
    }

    #[inline]
    pub fn nv_memory_write(&mut self, offset: u32, v: u8) {
        let at = offset as usize;
        if at < self.memory.len() {
            self.nv_will_change(at..at + 1);
            self.memory[at] = v;
        }
    }
}

impl Nv20 {
    /// Which parts of the card ask for an interrupt
    fn interrupt_sources(&self) -> u32 {
        let mut sources = 0;
        let mut source = |is_active: bool, bit: u32| {
            if is_active {
                sources |= bit;
            }
        };
        source(self.fifo.interrupt(), FROM_FIFO);
        source(self.graph.interrupt(), FROM_GRAPH);
        source(self.timer.interrupt & self.timer.enable != 0, FROM_TIMER);
        source(self.vblank & self.vblank_enable != 0, FROM_CRTC);
        source(self.software_interrupt, FROM_SOFTWARE);
        sources
    }

    pub(super) fn interrupt(&self) -> bool {
        let sources = self.interrupt_sources();
        // Bit 0 lets out those of the parts, bit 1 that of the software
        self.interrupts & 1 != 0 && sources & !FROM_SOFTWARE != 0
            || self.interrupts & 2 != 0 && sources & FROM_SOFTWARE != 0
    }

    fn read(&self, register: u32, memory: &[u8]) -> u32 {
        match register {
            PMC_BOOT => 0x0200_0000 | REVISION as u32,
            PMC_INTERRUPT => self.interrupt_sources(),
            PMC_INTERRUPT_ENABLE => self.interrupts,
            0x00_2000..0x00_4000 => self.fifo.read(register),
            0x40_0000..0x40_2000 => self.graph.read(register),
            USER.. => self.fifo.read_user(register, memory),
            PTIMER_INTERRUPT => self.timer.interrupt,
            PTIMER_ENABLE => self.timer.enable,
            PTIMER_LOW => self.timer.ns as u32 & !31,
            PTIMER_HIGH => (self.timer.ns >> 32) as u32 & 0x1FFF_FFFF,
            PTIMER_ALARM => self.timer.alarm,
            PCRTC_INTERRUPT => self.vblank,
            PCRTC_ENABLE => self.vblank_enable,
            PCRTC_START => self.regs.start,
            PCRTC_CURSOR => self.regs.cursor_config,
            PRAMDAC_CURSOR => self.regs.cursor_position,
            PRAMDAC_VPLL => self.regs.vpll,
            PRAMDAC_SELECT => self.regs.pll_select,
            PRAMDAC_GENERAL => self.regs.general_control,
            _ => match self.plain.get(&register) {
                Some(v) => *v,
                None => match register {
                    PMC_ENABLE => 0xFFFF_FFFF,
                    PBUS_MEMORY_TYPE => 0x100,
                    PTIMER_NUMERATOR | PTIMER_DENOMINATOR => 1,
                    PFB_CONFIG_0 => 0x0300_1103,
                    PFB_CONFIG_1 => 0x1113_3331,
                    PFB_SIZE => MEMORY_SIZE as u32,
                    // The frequency of the crystal
                    PEXTDEV_STRAPS => 0x40,
                    // 200 and 230 MHz
                    PRAMDAC_NVPLL => pll_for(200_000_000),
                    PRAMDAC_MPLL => pll_for(230_000_000),
                    _ => 0,
                },
            },
        }
    }

    fn write(&mut self, register: u32, v: u32, memory: &mut [u8]) {
        match register {
            PMC_BOOT | PFB_SIZE | PBUS_MEMORY_TYPE => {}
            PMC_INTERRUPT => self.software_interrupt = v & FROM_SOFTWARE != 0,
            PMC_INTERRUPT_ENABLE => self.interrupts = v & 3,
            PMC_ENABLE => {
                // Parts that are turned off lose their state.
                if v & FROM_FIFO == 0 {
                    self.fifo = fifo::Fifo::default();
                }
                if v & FROM_GRAPH == 0 {
                    self.graph.reset();
                }
                self.plain.insert(register, v);
            }
            0x00_2000..0x00_4000 => {
                self.fifo.write(register, v, memory);
                self.active = true;
            }
            0x40_0000..0x40_2000 => {
                self.graph.write(register, v, memory);
                self.active = true;
            }
            USER.. => {
                self.fifo.write_user(register, v, memory);
                self.active = true;
            }
            PTIMER_INTERRUPT => self.timer.interrupt &= !v,
            PTIMER_ENABLE => self.timer.enable = v & 1,
            PTIMER_LOW => self.timer.ns = self.timer.ns & !0xFFFF_FFFF | v as u64 & !31,
            PTIMER_HIGH => {
                self.timer.ns = self.timer.ns & 0xFFFF_FFFF | (v as u64 & 0x1FFF_FFFF) << 32;
            }
            PTIMER_ALARM => self.timer.alarm = v,
            PCRTC_INTERRUPT => self.vblank &= !v,
            PCRTC_ENABLE => self.vblank_enable = v & 1,
            PCRTC_START => {
                self.regs.start = v & (MEMORY_SIZE as u32 - 1) & !3;
                #[cfg(feature = "gpu")]
                self.graphics.will_show(self.regs.start as usize);
            }
            PCRTC_CURSOR => self.regs.cursor_config = v,
            PRAMDAC_CURSOR => self.regs.cursor_position = v,
            PRAMDAC_VPLL => self.regs.vpll = v,
            PRAMDAC_SELECT => self.regs.pll_select = v,
            PRAMDAC_GENERAL => self.regs.general_control = v,
            // Parts of the card that exist; writes to nowhere are not kept
            0x00_0000..0x00_2000
            | 0x00_8000..0x00_A000
            | 0x10_0000..0x10_2000
            | 0x60_0000..0x60_1000
            | 0x68_0000..0x68_1000 => {
                self.plain.insert(register, v);
            }
            _ => {}
        }
    }

    /// The configuration space as programs see it in the registers
    pub(super) fn set_config(&mut self, config: &[u32]) {
        for (register, v) in (PBUS_CONFIG..).step_by(4).zip(config) {
            self.plain.insert(register, *v);
        }
    }

    /// Carry out what is in the FIFO, until there is no more or it has to wait
    pub(super) fn run(&mut self, memory: &mut [u8], system: &mut dyn DeviceMemory) {
        let mut memory = memory::Memory::new(memory, system);
        #[cfg(feature = "gpu")]
        {
            memory.graphics = Some(&mut self.graphics);
        }
        self.graph.time = self.timer.ns;
        self.active = self.fifo.run(&mut self.graph, &mut memory);
        // Nothing waits when the processor goes on.
        memory.draw();
    }
}

impl Vga {
    /// Show programs the PCI configuration space in the registers of a GeForce 3
    pub fn set_nv_config(&mut self, config: &[u32]) {
        if let Some(nv) = &mut self.nv {
            nv.set_config(config);
        }
    }
}

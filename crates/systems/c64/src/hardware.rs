//! Everything but the CPU: memory, chips and how they share the bus
//!
//! Every access of the CPU core is one clock cycle, and the hardware runs all
//! chips for it. While the VIC-II holds the BA line low the CPU's reads wait,
//! so it is delayed exactly where the real one is.

use emu_core::apu::mos_6581::{self, Sid};
use emu_core::commodore::drive_1541::Drive1541;
use emu_core::commodore::serial_bus::Lines as SerialLines;
use emu_core::cpu_6502::Memory6502;
use emu_core::interrupts_6502::{InterruptBus, InterruptInputs};
use emu_core::mos_6526::{self, Mos6526};
use emu_core::mos_8726::DmaHost;
use emu_core::serde_state::blob;
use serde::{Deserialize, Serialize};
use std::cell::RefCell;

use crate::cartridge::Cartridge;
use crate::datasette::Datasette;
use crate::expansion::{Expansion, ExpansionKind};
use crate::keyboard::Inputs;
use crate::memory::{Lines, Region};
use crate::vic::{BusState, Chip, Vic, VicMemory};

/// Cycles until the unconnected bits of the processor port fade away
const PORT_FADE: u64 = 350_000;

/// Chips of a machine
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct Parts {
    pub vic: Chip,
    pub sid: mos_6581::Model,
    pub cia: mos_6526::Revision,
    /// Mains frequency, for the clocks in the CIAs
    pub mains_hz: u32,
}

impl Parts {
    /// Clock of the CPU and all chips in Hz
    pub fn clock(&self) -> u32 {
        if self.vic.is_pal() {
            985_248
        } else {
            1_022_727
        }
    }
}

/// ROM images, which are not part of save states
#[derive(Debug, Clone, Default)]
pub struct Roms {
    pub basic: Vec<u8>,
    pub kernal: Vec<u8>,
    pub characters: Vec<u8>,
}

/// Processor port at $0000/$0001
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
struct ProcessorPort {
    direction: u8,
    data: u8,
    /// Levels on the pins, as far as the port drives them
    driven: u8,
    /// Bits 6 and 7 have no pins but keep their charge for a while
    charge: u8,
    charged_until: [u64; 2],
}

impl ProcessorPort {
    fn write(&mut self, addr: u16, val: u8, now: u64) {
        let (old_direction, old_data) = (self.direction, self.data);
        if addr == 0 {
            self.direction = val;
        } else {
            self.data = val;
        }
        self.driven = self.driven & !self.direction | self.data & self.direction;
        for (i, bit) in [0x40, 0x80].into_iter().enumerate() {
            // The charge is refreshed for as long as the bit is an output
            if (old_direction | self.direction) & bit != 0 {
                let level = if self.direction & bit != 0 {
                    self.data
                } else {
                    old_data
                };
                self.charge = self.charge & !bit | level & bit;
                self.charged_until[i] = now + PORT_FADE;
            }
        }
    }

    /// Bits 0 to 2 have pull-up resistors, so inputs are high.
    fn lines(&self) -> u8 {
        self.data | !self.direction
    }

    fn read(&self, now: u64, cassette_sense: bool) -> u8 {
        let mut inputs = 0x07 | (cassette_sense as u8) << 4 | self.driven & 0x08;
        for (i, bit) in [0x40, 0x80].into_iter().enumerate() {
            if now < self.charged_until[i] {
                inputs |= self.charge & bit;
            }
        }
        self.data & self.direction | inputs & !self.direction
    }
}

/// Everything but the CPU
#[derive(Debug, Serialize, Deserialize)]
pub struct Hardware {
    parts: Parts,
    #[serde(with = "blob")]
    pub ram: Vec<u8>,
    #[serde(with = "blob")]
    pub color_ram: Vec<u8>,
    #[serde(skip)]
    pub roms: Roms,
    port: ProcessorPort,
    #[serde(skip)]
    map: [Region; 16],
    #[serde(skip)]
    ultimax: bool,

    pub vic: Vic,
    pub sid: Sid,
    pub cia1: Mos6526,
    pub cia2: Mos6526,
    pub cartridge: Option<Cartridge>,
    expansion: Option<Expansion>,
    pub datasette: Datasette,
    /// Disk drive on the serial bus, with device number 8
    pub drive: Option<Box<Drive1541>>,
    #[serde(skip)]
    pub inputs: Inputs,

    /// Bank that the VIC sees, from CIA 2
    vic_bank: u16,
    /// Last byte the VIC read, which open addresses return
    vic_data: u8,
    /// Fraction of a mains cycle
    mains: u32,
    pub cycles: u64,

    interrupts: InterruptInputs,
    /// The last read had to wait for the VIC
    delayed: bool,

    /// Value written to $D7FF, when test programs report there
    #[serde(skip)]
    pub debug_register: Option<Option<u8>>,
}

/// The VIC's view of the memory
struct VicBus<'a> {
    ram: &'a [u8],
    color_ram: &'a [u8],
    characters: &'a [u8],
    bank: u16,
    ultimax: bool,
    cartridge: Option<&'a Cartridge>,
    open_bus: u8,
}

impl VicMemory for VicBus<'_> {
    #[inline]
    fn read(&self, addr: u16) -> u8 {
        if self.ultimax {
            // The upper quarter of every bank is the cartridge's
            if addr & 0x3000 == 0x3000 {
                if let Some(cartridge) = self.cartridge {
                    return cartridge.high(addr).unwrap_or(0xFF);
                }
            }
        } else if self.is_character_rom(addr) {
            return self.characters[addr as usize & 0xFFF];
        }
        self.ram[(self.bank | addr) as usize]
    }

    #[inline]
    fn is_character_rom(&self, addr: u16) -> bool {
        !self.ultimax && addr & 0x3000 == 0x1000 && self.bank & 0x4000 == 0
    }

    fn color(&self, index: u16) -> u8 {
        self.color_ram[index as usize & 0x3FF]
    }

    fn open_bus(&self) -> u8 {
        self.open_bus
    }
}

impl Hardware {
    pub fn new(parts: Parts, roms: Roms) -> Self {
        let mut hardware = Self {
            parts,
            ram: Vec::new(),
            color_ram: Vec::new(),
            roms,
            port: ProcessorPort::default(),
            map: Default::default(),
            ultimax: false,
            vic: Vic::new(parts.vic),
            sid: Sid::new(parts.sid, parts.clock()),
            cia1: Mos6526::new(parts.cia),
            cia2: Mos6526::new(parts.cia),
            cartridge: None,
            expansion: None,
            datasette: Datasette::new(parts.clock()),
            drive: None,
            inputs: Inputs::default(),
            vic_bank: 0,
            vic_data: 0xFF,
            mains: 0,
            cycles: 0,
            interrupts: InterruptInputs::default(),
            delayed: false,
            debug_register: None,
        };
        hardware.power_on();
        hardware
    }

    pub fn parts(&self) -> Parts {
        self.parts
    }

    /// Fill the RAM as after switching on, and reset.
    pub fn power_on(&mut self) {
        // The pattern of most C64C boards: 00 00 FF FF FF FF 00 00, inverted
        // in every other 16 KB. Some programs depend on such patterns.
        self.ram = (0..0x1_0000)
            .map(|addr: usize| {
                let set = (addr + 2) >> 2 & 1 != addr >> 14 & 1;
                if set {
                    0xFF
                } else {
                    0x00
                }
            })
            .collect();
        self.color_ram = vec![0; 0x400];
        self.vic = Vic::new(self.parts.vic);
        self.sid = Sid::new(self.parts.sid, self.parts.clock());
        self.reset();
    }

    /// The reset line. The VIC and the RAM are not connected to it.
    pub fn reset(&mut self) {
        self.port = ProcessorPort::default();
        self.sid.reset();
        self.cia1.reset();
        self.cia2.reset();
        if let Some(cartridge) = &mut self.cartridge {
            cartridge.reset(self.cycles);
        }
        if let Some(expansion) = &mut self.expansion {
            expansion.reset();
        }
        self.datasette.reset();
        if let Some(drive) = &mut self.drive {
            drive.reset(self.cycles);
        }
        self.interrupts = InterruptInputs::default();
        self.update_map();
        self.update_bank();
        self.update_inputs();
    }

    /// Take over what save states leave out.
    pub fn restore_media(&mut self, old: &mut Hardware) {
        self.roms = std::mem::take(&mut old.roms);
        self.inputs = old.inputs.clone();
        self.debug_register = old.debug_register;
        self.datasette.take_tape(&mut old.datasette);
        match (&mut self.drive, &mut old.drive) {
            (Some(drive), Some(old)) => drive.restore_rom(old),
            (drive, old) => *drive = old.take(),
        }
        if let Some(drive) = &mut self.drive {
            drive.set_host_clock(self.parts.clock());
        }
        self.vic.restore();
        self.sid.restore();
        self.update_map();
        self.update_inputs();
    }

    pub fn expansion(&self) -> ExpansionKind {
        self.expansion
            .as_ref()
            .map_or(ExpansionKind::None, Expansion::kind)
    }

    pub fn set_expansion(&mut self, kind: ExpansionKind) {
        self.expansion = Expansion::new(kind);
    }

    fn update_map(&mut self) {
        let port = self.port.lines();
        let (game, exrom) = match &self.cartridge {
            Some(cartridge) => (cartridge.mapping().game, cartridge.mapping().exrom),
            None => (true, true),
        };
        let lines = Lines {
            loram: port & 1 != 0,
            hiram: port & 2 != 0,
            charen: port & 4 != 0,
            game,
            exrom,
        };
        self.map = lines.map();
        self.ultimax = lines.is_ultimax();
    }

    fn update_bank(&mut self) {
        self.vic_bank = (!self.cia2.port_a() as u16 & 3) << 14;
    }

    /// Connect the keyboard and the control ports to the chips.
    pub fn update_inputs(&mut self) {
        let (a, b) = self.inputs.levels(self.cia1.port_a(), self.cia1.port_b());
        self.cia1.set_port_a(a);
        self.cia1.set_port_b(b);
        self.vic.set_light_pen(b & 0x10 == 0);
        let pots = self.inputs.pots(self.cia1.port_a());
        for (n, pot) in pots.into_iter().enumerate() {
            self.sid.set_pot(n, pot);
        }
    }

    // --- Bus ---

    /// Run clock cycles until the CPU gets the bus for its access.
    #[inline]
    fn cpu_cycle(&mut self, addr: u16, write: Option<u8>) -> u8 {
        self.delayed = false;
        loop {
            let bus = self.run_chips(addr);
            let waiting = bus.ba_low;
            let mut nmi = self.cia2.irq_line() || self.inputs.restore;
            let mut irq = self.cia1.irq_line() || self.vic.irq_line();
            if let Some(cartridge) = &mut self.cartridge {
                nmi |= cartridge.nmi_line();
            }
            let mut dma = false;
            if let Some(expansion) = &self.expansion {
                irq |= expansion.irq_line();
                dma = expansion.is_dma_active() && self.run_dma(waiting && !bus.ba_late);
            }
            if dma && write.is_some() {
                // The CPU does not notice that it has lost the bus
                self.interrupts.cycle(nmi, irq);
                return 0;
            }
            // Only reads can be stopped
            if dma || waiting && write.is_none() {
                self.delayed = true;
                self.interrupts.stalled_cycle(nmi, irq);
                continue;
            }
            self.interrupts.cycle(nmi, irq);
            if let Some(cartridge) = &mut self.cartridge {
                let before = cartridge.mapping();
                cartridge.watch(write.is_some());
                if cartridge.mapping() != before {
                    self.update_map();
                }
            }
            return match write {
                Some(val) => {
                    self.access_write(addr, val);
                    val
                }
                None => self.access_read(addr),
            };
        }
    }

    /// One cycle of everything but the CPU. Returns what the VIC does.
    #[inline]
    fn run_chips(&mut self, addr: u16) -> BusState {
        self.cycles += 1;
        let bus = VicBus {
            ram: &self.ram,
            color_ram: &self.color_ram,
            characters: &self.roms.characters,
            bank: self.vic_bank,
            ultimax: self.ultimax
                && self
                    .cartridge
                    .as_ref()
                    .is_some_and(Cartridge::is_seen_by_vic),
            cartridge: self.cartridge.as_ref(),
            open_bus: self.ram[addr as usize],
        };
        let state = self.vic.cycle(&bus);
        self.vic_data = state.data;
        self.cia1.tick();
        self.cia2.tick();
        self.sid.tick();
        self.mains += self.parts.mains_hz;
        if self.mains >= self.parts.clock() {
            self.mains -= self.parts.clock();
            self.cia1.tod_pulse();
            self.cia2.tod_pulse();
        }
        if self.datasette.is_running() && self.datasette.tick() {
            self.cia1.set_flag(false);
            self.cia1.set_flag(true);
        }
        if let Some(cartridge) = &mut self.cartridge {
            if cartridge.needs_ticks() {
                let before = cartridge.mapping();
                cartridge.tick(self.cycles);
                if cartridge.mapping() != before {
                    self.update_map();
                }
            }
        }
        state
    }

    /// One cycle of a transfer by the memory expansion. Returns whether it
    /// was used.
    fn run_dma(&mut self, waiting: bool) -> bool {
        // The controller does not answer at its own addresses meanwhile
        let mut expansion = self.expansion.take();
        let used = match &mut expansion {
            Some(Expansion::Reu(unit)) => unit.cycle(waiting, self),
            _ => false,
        };
        self.expansion = expansion;
        used
    }

    /// Something the cartridge can react to, by changing the memory map
    #[inline]
    fn notify_cartridge<T: Default>(&mut self, event: impl FnOnce(&mut Cartridge, u64) -> T) -> T {
        let Some(cartridge) = &mut self.cartridge else {
            return T::default();
        };
        let before = cartridge.mapping();
        let result = event(cartridge, self.cycles);
        if cartridge.mapping() != before {
            self.update_map();
        }
        result
    }

    fn rom(rom: &[u8], addr: u16) -> u8 {
        rom.get(addr as usize & (rom.len().wrapping_sub(1)))
            .copied()
            .unwrap_or(0xFF)
    }

    #[inline]
    fn access_read(&mut self, addr: u16) -> u8 {
        match self.map[addr as usize >> 12] {
            Region::Io => self.io_read(addr),
            Region::RomLow => {
                let val = self.peek(addr);
                self.notify_cartridge(|cartridge, now| cartridge.low_accessed(addr, now));
                val
            }
            Region::RomHigh => {
                let val = self.peek(addr);
                self.notify_cartridge(|cartridge, now| cartridge.high_accessed(addr, now));
                val
            }
            Region::Ram if addr == 1 => {
                self.datasette.read_button(self.cycles);
                self.peek(addr)
            }
            _ => self.peek(addr),
        }
    }

    /// Read without side effects or time passing.
    #[inline]
    pub fn peek(&self, addr: u16) -> u8 {
        match self.map[addr as usize >> 12] {
            Region::Ram if addr < 2 => match addr {
                0 => self.port.direction,
                _ => self
                    .port
                    .read(self.cycles, !self.datasette.is_button_down()),
            },
            Region::Ram => self.ram[addr as usize],
            Region::Basic => Self::rom(&self.roms.basic, addr),
            Region::Kernal => Self::rom(&self.roms.kernal, addr),
            Region::Characters => Self::rom(&self.roms.characters, addr),
            Region::Io => self.io_peek(addr),
            Region::RomLow => {
                let Some(cartridge) = &self.cartridge else {
                    return self.vic_data;
                };
                let val = cartridge.low(addr).unwrap_or(self.vic_data);
                if cartridge.conflicts_with_ram() {
                    val | self.ram[addr as usize]
                } else {
                    val
                }
            }
            Region::RomHigh => {
                let cartridge = self.cartridge.as_ref();
                cartridge
                    .and_then(|c| c.high(addr))
                    .unwrap_or(self.vic_data)
            }
            Region::Open => self.vic_data,
        }
    }

    fn io_read(&mut self, addr: u16) -> u8 {
        match addr >> 8 & 0x0F {
            0x0..=0x3 => self.vic.read(addr as u8),
            0x4..=0x7 => self.sid.read(addr as u8),
            0xC => {
                self.update_inputs();
                self.cia1.read(addr as u8)
            }
            0xD => {
                if addr & 0x0F == 0 {
                    self.update_serial_bus();
                }
                self.cia2.read(addr as u8)
            }
            0xE | 0xF => {
                let val = self.io_peek(addr);
                let open_bus = self.vic_data;
                self.notify_cartridge(|c, now| c.io_accessed(addr, open_bus, now));
                if let Some(expansion) = &mut self.expansion {
                    expansion.io_accessed(addr);
                }
                val
            }
            _ => self.io_peek(addr),
        }
    }

    fn io_peek(&self, addr: u16) -> u8 {
        match addr >> 8 & 0x0F {
            0x0..=0x3 => self.vic.peek(addr as u8),
            0x4..=0x7 => self.sid.peek(addr as u8),
            0x8..=0xB => self.color_ram[addr as usize & 0x3FF] | self.vic_data & 0xF0,
            0xC => self.cia1.peek(addr as u8),
            0xD => self.cia2.peek(addr as u8),
            _ => {
                let expansion = self.expansion.as_ref();
                let cartridge = self.cartridge.as_ref();
                expansion
                    .and_then(|e| e.io_peek(addr))
                    .or_else(|| cartridge.and_then(|c| c.io_peek(addr)))
                    .unwrap_or(self.vic_data)
            }
        }
    }

    #[inline]
    fn access_write(&mut self, addr: u16, val: u8) {
        match self.map[addr as usize >> 12] {
            Region::Io => self.io_write(addr, val),
            Region::Open => {}
            _ if addr < 2 => {
                // The RAM below the port receives what the VIC left on the bus
                self.ram[addr as usize] = self.vic_data;
                self.port.write(addr, val, self.cycles);
                let lines = self.port.lines();
                self.datasette
                    .set_lines(lines & 0x20 == 0, lines & 0x08 != 0, self.cycles);
                self.update_map();
            }
            region @ (Region::RomLow | Region::RomHigh) => {
                let taken = self.notify_cartridge(|c, now| match region {
                    Region::RomLow => c.low_write(addr, val, now),
                    _ => c.high_write(addr, val, now),
                });
                // In Ultimax mode only the cartridge can receive it
                if !taken && !self.ultimax {
                    self.ram[addr as usize] = val;
                }
            }
            _ => {
                self.ram[addr as usize] = val;
                if (0x8000..0xC000).contains(&addr) {
                    self.notify_cartridge(|c, now| {
                        if c.sees_all_writes() {
                            if addr < 0xA000 {
                                c.low_write(addr, val, now);
                            } else {
                                c.high_write(addr, val, now);
                            }
                        }
                    });
                }
            }
        }
        if addr == 0xFF00 {
            if let Some(Expansion::Reu(unit)) = &mut self.expansion {
                unit.ff00_written();
            }
        }
    }

    fn io_write(&mut self, addr: u16, val: u8) {
        match addr >> 8 & 0x0F {
            0x0..=0x3 => self.vic.write(addr as u8, val),
            0x4..=0x7 => {
                self.sid.write(addr as u8, val);
                if addr == 0xD7FF {
                    if let Some(register) = &mut self.debug_register {
                        register.get_or_insert(val);
                    }
                }
            }
            0x8..=0xB => self.color_ram[addr as usize & 0x3FF] = val & 0x0F,
            0xC => {
                self.cia1.write(addr as u8, val);
                self.update_inputs();
            }
            0xD => {
                self.cia2.write(addr as u8, val);
                if matches!(addr & 0x0F, 0 | 2) {
                    self.update_bank();
                    self.update_serial_bus();
                }
            }
            _ => {
                self.notify_cartridge(|cartridge, now| cartridge.io_write(addr, val, now));
                if let Some(expansion) = &mut self.expansion {
                    expansion.io_write(addr, val);
                }
            }
        }
    }

    /// Connect the serial bus to CIA 2. All lines are open collector.
    fn update_serial_bus(&mut self) {
        let out = self.cia2.port_a();
        let mut lines = SerialLines {
            attention: out & 0x08 == 0,
            clock: out & 0x10 == 0,
            data: out & 0x20 == 0,
        };
        if let Some(drive) = &mut self.drive {
            drive.run_until(self.cycles);
            drive.set_bus(lines);
            lines = lines.and(drive.output());
        }
        self.cia2
            .set_port_a(0x3F | (lines.clock as u8) << 6 | (lines.data as u8) << 7);
    }

    /// Let everything catch up that does not run in every cycle.
    pub fn synchronize(&mut self) {
        if let Some(drive) = &mut self.drive {
            drive.run_until(self.cycles);
        }
    }
}

/// Accesses by the memory expansion. They go through the CPU's memory map,
/// but not to its port.
impl DmaHost for Hardware {
    fn dma_read(&mut self, addr: u16) -> u8 {
        if addr < 2 {
            self.ram[addr as usize]
        } else {
            self.access_read(addr)
        }
    }

    fn dma_write(&mut self, addr: u16, val: u8) {
        if addr < 2 {
            self.ram[addr as usize] = val;
        } else {
            self.access_write(addr, val);
        }
    }
}

/// The CPU's view of the machine
#[derive(Debug)]
pub struct C64Bus {
    hardware: RefCell<Hardware>,
}

impl C64Bus {
    pub fn new(hardware: Hardware) -> Self {
        Self {
            hardware: RefCell::new(hardware),
        }
    }

    pub fn hardware(&self) -> std::cell::Ref<'_, Hardware> {
        self.hardware.borrow()
    }

    pub fn hardware_mut(&mut self) -> &mut Hardware {
        self.hardware.get_mut()
    }
}

impl Memory6502 for C64Bus {
    const DUMMY_READS: bool = true;
    const DUMMY_WRITES: bool = true;
    const CYCLE_EXACT: bool = true;
    const DECIMAL_MODE: bool = true;
    const JAM: bool = true;
    const ANE_MAGIC: u8 = 0xEF;
    const LXA_MAGIC: u8 = 0xEE;

    #[inline]
    fn read(&self, addr: u16) -> u8 {
        let mut hardware = self.hardware.borrow_mut();
        let addr = if addr >= 0xFFFE {
            hardware.interrupts.vector_address(addr)
        } else {
            addr
        };
        hardware.cpu_cycle(addr, None)
    }

    #[inline]
    fn write(&mut self, addr: u16, val: u8) {
        self.hardware.get_mut().cpu_cycle(addr, Some(val));
    }

    fn read_was_delayed(&self) -> bool {
        self.hardware.borrow().delayed
    }

    #[inline]
    fn peek(&self, addr: u16) -> u8 {
        self.hardware.borrow().peek(addr)
    }
}

impl InterruptBus for C64Bus {
    fn interrupt_inputs(&mut self) -> &mut InterruptInputs {
        &mut self.hardware.get_mut().interrupts
    }
}

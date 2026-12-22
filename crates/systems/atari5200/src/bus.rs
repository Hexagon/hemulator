//! Atari 5200 bus: memory map, DMA, interrupts and cycle timing.
//!
//! Every access of the CPU core is one machine cycle, and the bus runs ANTIC,
//! GTIA and POKEY for it. Before the access gets the bus, all cycles that
//! ANTIC takes for DMA or blocks through WSYNC pass by, so the CPU is delayed
//! exactly where the real one is.
//!
//! ```text
//! $0000-$3FFF  16 KB RAM
//! $4000-$BFFF  Cartridge
//! $C000-$CFFF  GTIA (32 registers, mirrored)
//! $D400-$D4FF  ANTIC (16 registers, mirrored)
//! $E800-$EFFF  POKEY (16 registers, mirrored)
//! $F000-$FFFF  BIOS (2 KB, mirrored)
//! ```

use emu_core::apu::pokey::KeyMatrix;
use emu_core::apu::Pokey;
use emu_core::cpu_6502::Memory6502;
use serde::{Deserialize, Serialize};
use std::cell::RefCell;

use crate::antic::{Antic, Dma, WSYNC_CLEAR_CYCLE};
use crate::cartridge::Cartridge;
use crate::controller::Controller;
use crate::gtia::{CycleInput, Gtia};

const RAM_SIZE: usize = 0x4000;
pub const BIOS_SIZE: usize = 0x800;

/// Built-in OS: Altirra's 5200 OS ROM replacement (see `assets/README.md`)
const BUILT_IN_BIOS: &[u8; BIOS_SIZE] = include_bytes!("../assets/altirra_5200_os.rom");

/// Pot count with the controllers unpowered (CONSOL bit 2 off)
const POT_UNPOWERED: u8 = 228;

const WSYNC: u16 = 0x0A;

/// Everything but the CPU
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Hardware {
    pub antic: Antic,
    pub gtia: Gtia,
    pub pokey: Pokey,
    pub cartridge: Option<Cartridge>,
    #[serde(with = "emu_core::serde_state::blob")]
    pub ram: Vec<u8>,
    #[serde(skip)]
    bios: Vec<u8>,
    #[serde(skip)]
    pub controllers: [Controller; 4],

    /// Total machine cycles
    pub cycles: u64,
    /// Last value on the data bus
    data_bus: u8,
    /// WSYNC latch, and the ready line that follows it one cycle later
    wsync: bool,
    wsync_line: bool,
    /// The CPU is stopped by WSYNC
    halted: bool,

    /// An NMI edge waits for the CPU
    nmi_pending: bool,
    /// Interrupt lines at the end of the last CPU cycles, newest in bit 0
    nmi_history: u8,
    irq_history: u8,
    /// Cycle within a BRK or interrupt sequence
    sequence: Option<u8>,
    /// An NMI took over the current sequence
    hijacked: bool,
}

impl Hardware {
    fn new() -> Self {
        Self {
            antic: Antic::new(),
            gtia: Gtia::new(),
            pokey: Pokey::default(),
            cartridge: None,
            ram: vec![0; RAM_SIZE],
            bios: BUILT_IN_BIOS.to_vec(),
            controllers: Default::default(),
            cycles: 0,
            data_bus: 0xFF,
            halted: false,
            wsync: false,
            wsync_line: false,
            nmi_pending: false,
            nmi_history: 0,
            irq_history: 0,
            sequence: None,
            hijacked: false,
        }
    }

    /// Power cycle: the only reset the console has.
    fn reset(&mut self) {
        self.ram.fill(0);
        self.antic.reset();
        self.gtia.reset();
        self.pokey.reset();
        if let Some(cartridge) = &mut self.cartridge {
            cartridge.reset();
        }
        self.cycles = 0;
        self.data_bus = 0xFF;
        self.halted = false;
        self.wsync = false;
        self.wsync_line = false;
        self.nmi_pending = false;
        self.nmi_history = 0;
        self.irq_history = 0;
        self.sequence = None;
        self.hijacked = false;
        self.update_inputs();
    }

    /// Connect the controllers to the chips. CONSOL selects the controller
    /// whose keypad and top button POKEY sees, and powers the sticks.
    fn update_inputs(&mut self) {
        let output = self.gtia.console_output();
        let powered = output & 0x04 != 0;
        for (i, c) in self.controllers.iter().enumerate() {
            self.gtia.set_trigger(i, c.fire);
            let (x, y) = if powered {
                (c.x, c.y)
            } else {
                (POT_UNPOWERED, POT_UNPOWERED)
            };
            self.pokey.set_pot(2 * i, x);
            self.pokey.set_pot(2 * i + 1, y);
        }
        let selected = &self.controllers[output as usize & 3];
        let top = selected.top_fire;
        self.pokey.set_keys(KeyMatrix {
            keys: selected.key_matrix(),
            control: top,
            shift: top,
            brk: top,
        });
    }

    /// Read without side effects or time passing.
    pub fn peek(&self, addr: u16) -> u8 {
        match addr {
            0x0000..=0x3FFF => self.ram[addr as usize],
            0x4000..=0xBFFF => self
                .cartridge
                .as_ref()
                .and_then(|c| c.read(addr))
                .unwrap_or(0xFF),
            0xC000..=0xCFFF => self.gtia.read(addr),
            0xD400..=0xD4FF => self.antic.read(addr),
            0xE800..=0xEFFF => self.pokey.read(addr as u8),
            0xF000..=0xFFFF => self.bios[addr as usize & (BIOS_SIZE - 1)],
            _ => 0xFF,
        }
    }

    fn access_read(&mut self, addr: u16) -> u8 {
        // Banks switch at the end of the access
        let val = self.peek(addr);
        if let (0x4000..=0xBFFF, Some(cartridge)) = (addr, &mut self.cartridge) {
            cartridge.access(addr);
        }
        val
    }

    fn access_write(&mut self, addr: u16, val: u8) {
        match addr {
            0x0000..=0x3FFF => self.ram[addr as usize] = val,
            0x4000..=0xBFFF => {
                if let Some(cartridge) = &mut self.cartridge {
                    cartridge.access(addr);
                }
            }
            0xC000..=0xCFFF => {
                self.gtia.write(addr, val);
                if addr & 0x1F == 0x1F {
                    self.update_inputs();
                }
            }
            0xD400..=0xD4FF if addr & 0x0F == WSYNC => self.wsync = true,
            0xD400..=0xD4FF => self.antic.write(addr, val),
            0xE800..=0xEFFF => self.pokey.write(addr as u8, val),
            _ => {}
        }
    }

    /// Run machine cycles until the CPU gets the bus for its access.
    fn cpu_cycle(&mut self, addr: u16, write: Option<u8>) -> u8 {
        loop {
            if self.antic.cycle() == WSYNC_CLEAR_CYCLE {
                self.wsync = false;
            }
            // One more cycle runs after the write
            self.halted = self.wsync_line;
            self.wsync_line = self.wsync;

            let dma = self.antic.begin_cycle();
            // Only reads can be stopped by WSYNC
            let granted = dma == Dma::None && !(self.halted && write.is_none());
            match dma {
                Dma::Fetch(dma_addr) => self.data_bus = self.peek(dma_addr),
                Dma::Refresh => self.data_bus = 0xFF,
                Dma::None => match write {
                    Some(val) => {
                        self.data_bus = val;
                        self.access_write(addr, val);
                    }
                    None if granted => self.data_bus = self.access_read(addr),
                    None => self.data_bus = self.peek(addr),
                },
            }
            // An interrupt request reaches the CPU one cycle after it shows in
            // IRQST, an NMI from ANTIC in the same cycle
            let irq = self.pokey.irq_line() as u8;
            self.end_cycle(dma != Dma::None);

            if granted {
                self.nmi_history = self.nmi_history << 1 | self.nmi_pending as u8;
                self.irq_history = self.irq_history << 1 | irq;
                if let Some(n) = &mut self.sequence {
                    *n += 1;
                }
                return self.data_bus;
            } else if dma == Dma::None {
                // A stopped CPU keeps sampling the interrupt lines
                self.nmi_history |= self.nmi_pending as u8;
                self.irq_history = self.irq_history & !1 | irq;
            }
        }
    }

    /// Run the chips for the cycle in which `data_bus` was transferred.
    fn end_cycle(&mut self, dma: bool) {
        let mut input = CycleInput {
            codes: [0; 2],
            color_clock: self.antic.color_clock(),
            line: self.antic.scanline(),
            cycle: self.antic.cycle(),
            vblank: self.antic.in_vblank(),
            hires: self.antic.is_hires(),
            halted: dma,
            data: self.data_bus,
        };
        input.codes = self.antic.end_cycle(self.data_bus);
        self.gtia.tick(&input);
        self.pokey.tick();
        self.cycles += 1;

        // ANTIC's NMI pulse is so short that the CPU misses it in the middle
        // of an interrupt sequence.
        if self.antic.take_nmi() && self.sequence != Some(4) {
            self.nmi_pending = true;
        }
    }

    /// Fetch of an interrupt vector. A pending NMI takes over a BRK or IRQ
    /// sequence that has not got this far.
    fn vector_address(&mut self, addr: u16) -> u16 {
        if addr == 0xFFFE && self.sequence == Some(5) && self.nmi_pending {
            self.nmi_pending = false;
            self.hijacked = true;
        }
        if self.hijacked && self.sequence.is_some() && addr >= 0xFFFE {
            addr - 4
        } else {
            addr
        }
    }

    /// The CPU starts a BRK, IRQ or NMI sequence.
    pub fn begin_sequence(&mut self) {
        self.sequence = Some(0);
        self.hijacked = false;
    }

    pub fn end_sequence(&mut self) {
        self.sequence = None;
        self.hijacked = false;
        // The first instruction of the handler always runs
        self.irq_history = 0;
        self.nmi_history = 0;
    }

    /// Interrupt lines as the CPU sampled them `cycles_ago` cycles before the
    /// end of the instruction, as (NMI, IRQ).
    pub fn sampled_interrupts(&self, cycles_ago: u8) -> (bool, bool) {
        (
            self.nmi_history >> cycles_ago & 1 != 0,
            self.irq_history >> cycles_ago & 1 != 0,
        )
    }

    pub fn acknowledge_nmi(&mut self) {
        self.nmi_pending = false;
    }

    pub fn set_controller(&mut self, port: usize, controller: Controller) {
        if let Some(slot) = self.controllers.get_mut(port) {
            if *slot != controller {
                *slot = controller;
                self.update_inputs();
            }
        }
    }

    /// Use a BIOS image, or the built-in one.
    pub fn set_bios(&mut self, image: Option<&[u8]>) {
        self.bios = image.unwrap_or(BUILT_IN_BIOS).to_vec();
    }

    /// Take over the contents that are not part of save states.
    fn restore_media(&mut self, old: &mut Hardware) {
        self.bios = std::mem::take(&mut old.bios);
        self.controllers = old.controllers.clone();
        if let (Some(new), Some(old)) = (&mut self.cartridge, &mut old.cartridge) {
            new.restore_rom(old);
        }
        self.update_inputs();
    }
}

/// The CPU's view of the console
#[derive(Debug)]
pub struct Atari5200Bus {
    hardware: RefCell<Hardware>,
}

impl Atari5200Bus {
    pub fn new() -> Self {
        Self {
            hardware: RefCell::new(Hardware::new()),
        }
    }

    pub fn hardware(&self) -> std::cell::Ref<'_, Hardware> {
        self.hardware.borrow()
    }

    pub fn hardware_mut(&mut self) -> &mut Hardware {
        self.hardware.get_mut()
    }

    pub fn reset(&mut self) {
        self.hardware_mut().reset();
    }

    /// Continue from a saved state, keeping the mounted media.
    pub fn restore(&mut self, mut state: Hardware) {
        let current = self.hardware.get_mut();
        state.restore_media(current);
        *current = state;
    }
}

impl Memory6502 for Atari5200Bus {
    const DUMMY_READS: bool = true;
    const DUMMY_WRITES: bool = true;
    const CYCLE_EXACT: bool = true;
    const DECIMAL_MODE: bool = true;

    fn read(&self, addr: u16) -> u8 {
        let mut hardware = self.hardware.borrow_mut();
        let addr = if addr >= 0xFFFE {
            hardware.vector_address(addr)
        } else {
            addr
        };
        hardware.cpu_cycle(addr, None)
    }

    fn write(&mut self, addr: u16, val: u8) {
        self.hardware.get_mut().cpu_cycle(addr, Some(val));
    }

    fn peek(&self, addr: u16) -> u8 {
        self.hardware.borrow().peek(addr)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn bus() -> Atari5200Bus {
        Atari5200Bus::new()
    }

    #[test]
    fn memory_map() {
        let mut b = bus();
        b.write(0x3FFF, 0x12);
        assert_eq!(b.read(0x3FFF), 0x12);
        assert_eq!(b.read(0x8000), 0xFF); // no cartridge
        b.write(0xF900, 0x00);
        assert_eq!(b.read(0xF900), BUILT_IN_BIOS[0x100]);
        assert_eq!(b.read(0xF100), BUILT_IN_BIOS[0x100]);
        // Mirrors
        b.write(0xCFFF, 0x05);
        assert_eq!(b.read(0xC01F), 0x0A);
        assert_eq!(b.read(0xD4FB), b.peek(0xD40B));
        b.write(0xD402, 0x34);
        assert_eq!(b.hardware().antic.display_list(), 0x34);
    }

    #[test]
    fn refresh_steals_nine_cycles_per_line() {
        let b = bus();
        for _ in 0..262 * (114 - 9) {
            b.read(0);
        }
        let h = b.hardware();
        assert_eq!((h.antic.scanline(), h.antic.cycle()), (0, 0));
        assert_eq!(h.cycles, 262 * 114);
    }

    #[test]
    fn wsync_stops_reads_until_cycle_105() {
        let mut b = bus();
        b.write(0xD40A, 0);
        b.read(0); // one more cycle runs
        assert_eq!(b.hardware().antic.cycle(), 2);
        b.read(0);
        assert_eq!(b.hardware().antic.cycle(), 106);
        assert_eq!(b.hardware().antic.scanline(), 0);
        // Too late for this line
        b.write(0xD40A, 0);
        b.read(0);
        b.read(0);
        assert_eq!(b.hardware().antic.cycle(), 106);
        assert_eq!(b.hardware().antic.scanline(), 1);
    }

    #[test]
    fn consol_selects_controller_and_powers_sticks() {
        let mut b = bus();
        let run_scan = |b: &mut Atari5200Bus| {
            b.write(0xE80F, 0x03);
            b.write(0xE80B, 0);
            for _ in 0..262 * 105 {
                b.read(0);
            }
        };
        let mut c = Controller::default();
        c.set_stick(-1.0, 1.0);
        c.fire = true;
        b.hardware_mut().set_controller(1, c);
        run_scan(&mut b);
        assert_eq!(b.read(0xE802), POT_UNPOWERED);
        b.write(0xC01F, 0x04);
        run_scan(&mut b);
        assert!(b.read(0xE802) < 20);
        assert!(b.read(0xE803) > 200);
        assert_eq!(b.read(0xC010), 1);
        assert_eq!(b.read(0xC011), 0);
    }
}

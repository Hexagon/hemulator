//! Bus timing: DMA, WSYNC and interrupts.
//!
//! Every access of the CPU core is one machine cycle, and the machine runs
//! ANTIC, GTIA and POKEY for it. Before the access gets the bus, all cycles that
//! ANTIC takes for DMA or blocks through WSYNC pass by, so the CPU is delayed
//! exactly where the real one is.

use serde::{Deserialize, Serialize};
use std::cell::{Ref, RefCell};

use super::antic::{Antic, Dma, WSYNC_CLEAR_CYCLE};
use super::gtia::{CycleInput, Gtia};
use crate::apu::Pokey;
use crate::breakpoints::BreakpointManager;
use crate::cpu_6502::{Cpu6502, Memory6502};
use crate::debug::{CpuRegister, CpuState};
use crate::watched_call;

const WSYNC: u16 = 0x0A;

/// The three large chips
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Chips {
    pub antic: Antic,
    pub gtia: Gtia,
    pub pokey: Pokey,
    /// WSYNC latch
    wsync: bool,
}

impl Chips {
    pub fn new(pokey: Pokey) -> Self {
        Self {
            antic: Antic::new(),
            gtia: Gtia::new(),
            pokey,
            wsync: false,
        }
    }

    /// Write a register of ANTIC, WSYNC included.
    #[inline]
    pub fn write_antic(&mut self, addr: u16, val: u8) {
        if addr & 0x0F == WSYNC {
            self.wsync = true;
        } else {
            self.antic.write(addr, val);
        }
    }
}

/// Memory map of a machine, and what is connected to its chips
pub trait Board {
    /// Read without side effects or time passing.
    fn peek(&self, chips: &Chips, addr: u16) -> u8;

    /// A read by the CPU
    #[inline]
    fn read(&mut self, chips: &mut Chips, addr: u16) -> u8 {
        self.peek(chips, addr)
    }

    /// A write by the CPU
    fn write(&mut self, chips: &mut Chips, addr: u16, val: u8);

    /// A read by ANTIC, which can see other memory than the CPU
    #[inline]
    fn read_dma(&self, chips: &Chips, addr: u16) -> u8 {
        self.peek(chips, addr)
    }

    /// Level of the interrupt request of other chips than POKEY
    #[inline]
    fn irq_line(&self) -> bool {
        false
    }

    /// Run what else there is for one machine cycle.
    #[inline]
    fn tick(&mut self, _chips: &mut Chips) {}
}

/// Everything but the CPU
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Hardware<B> {
    #[serde(flatten)]
    pub chips: Chips,
    #[serde(flatten)]
    pub board: B,

    /// Total machine cycles
    pub cycles: u64,
    /// Last value on the data bus
    data_bus: u8,
    /// Ready line, which follows the WSYNC latch one cycle later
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

impl<B: Board> Hardware<B> {
    pub fn new(chips: Chips, board: B) -> Self {
        Self {
            chips,
            board,
            cycles: 0,
            data_bus: 0xFF,
            wsync_line: false,
            halted: false,
            nmi_pending: false,
            nmi_history: 0,
            irq_history: 0,
            sequence: None,
            hijacked: false,
        }
    }

    /// Power-on state of the chips and the bus. The board is left alone.
    pub fn power_on(&mut self) {
        self.chips.antic.reset();
        self.chips.gtia.reset();
        self.chips.pokey.reset();
        self.cycles = 0;
        self.data_bus = 0xFF;
        self.reset_bus();
    }

    /// The reset line, which goes to the CPU and ANTIC: GTIA and POKEY do not
    /// have one.
    pub fn reset_line(&mut self) {
        self.chips.antic.reset_line();
        self.reset_bus();
    }

    fn reset_bus(&mut self) {
        self.chips.wsync = false;
        self.wsync_line = false;
        self.halted = false;
        self.nmi_pending = false;
        self.nmi_history = 0;
        self.irq_history = 0;
        self.sequence = None;
        self.hijacked = false;
    }

    /// Read without side effects or time passing.
    pub fn peek(&self, addr: u16) -> u8 {
        self.board.peek(&self.chips, addr)
    }

    /// Memory as the CPU sees it, for a debugger
    pub fn read_memory(&self, address: u32, length: usize) -> Option<Vec<u8>> {
        let start = u16::try_from(address).ok()? as usize;
        let end = (start + length).min(0x10000);
        Some((start..end).map(|a| self.peek(a as u16)).collect())
    }

    /// Run machine cycles until the CPU gets the bus for its access.
    fn cpu_cycle(&mut self, addr: u16, write: Option<u8>) -> u8 {
        loop {
            if self.chips.antic.cycle() == WSYNC_CLEAR_CYCLE {
                self.chips.wsync = false;
            }
            // One more cycle runs after the write
            self.halted = self.wsync_line;
            self.wsync_line = self.chips.wsync;

            let dma = self.chips.antic.begin_cycle();
            // Only reads can be stopped by WSYNC
            let granted = dma == Dma::None && !(self.halted && write.is_none());
            match dma {
                Dma::Fetch(dma_addr) => {
                    self.data_bus = self.board.read_dma(&self.chips, dma_addr);
                }
                Dma::Refresh => self.data_bus = 0xFF,
                Dma::None => match write {
                    Some(val) => {
                        self.data_bus = val;
                        self.board.write(&mut self.chips, addr, val);
                    }
                    None if granted => self.data_bus = self.board.read(&mut self.chips, addr),
                    None => self.data_bus = self.board.peek(&self.chips, addr),
                },
            }
            // An interrupt request reaches the CPU one cycle after it shows in
            // IRQST, an NMI from ANTIC in the same cycle
            let irq = (self.chips.pokey.irq_line() || self.board.irq_line()) as u8;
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
        let Chips {
            antic, gtia, pokey, ..
        } = &mut self.chips;
        let mut input = CycleInput {
            codes: [0; 2],
            color_clock: antic.color_clock(),
            line: antic.scanline(),
            cycle: antic.cycle(),
            vblank: antic.in_vblank(),
            hires: antic.is_hires(),
            halted: dma,
            data: self.data_bus,
        };
        input.codes = antic.end_cycle(self.data_bus);
        gtia.tick(&input);
        pokey.tick();
        // ANTIC's NMI pulse is so short that the CPU misses it in the middle
        // of an interrupt sequence.
        if antic.take_nmi() && self.sequence != Some(4) {
            self.nmi_pending = true;
        }
        self.board.tick(&mut self.chips);
        self.cycles += 1;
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
    fn begin_sequence(&mut self) {
        self.sequence = Some(0);
        self.hijacked = false;
    }

    fn end_sequence(&mut self) {
        self.sequence = None;
        self.hijacked = false;
        // The first instruction of the handler always runs
        self.irq_history = 0;
        self.nmi_history = 0;
    }

    /// Interrupt lines as the CPU sampled them `cycles_ago` cycles before the
    /// end of the instruction, as (NMI, IRQ).
    fn sampled_interrupts(&self, cycles_ago: u8) -> (bool, bool) {
        (
            self.nmi_history >> cycles_ago & 1 != 0,
            self.irq_history >> cycles_ago & 1 != 0,
        )
    }
}

/// The CPU's view of the machine
#[derive(Debug)]
pub struct Bus<B> {
    hardware: RefCell<Hardware<B>>,
}

impl<B: Board> Bus<B> {
    pub fn new(hardware: Hardware<B>) -> Self {
        Self {
            hardware: RefCell::new(hardware),
        }
    }

    pub fn hardware(&self) -> Ref<'_, Hardware<B>> {
        self.hardware.borrow()
    }

    pub fn hardware_mut(&mut self) -> &mut Hardware<B> {
        self.hardware.get_mut()
    }
}

impl<B: Board> Memory6502 for Bus<B> {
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

/// Execute one instruction and the interrupt sequence that follows it, if any.
/// Breakpoints on data are noted for the next [`BreakpointManager::stops_at`].
pub fn step_cpu<B: Board>(cpu: &mut Cpu6502<Bus<B>>, breakpoints: &mut BreakpointManager) {
    const BRK: u8 = 0x00;
    const CLI: u8 = 0x58;
    const SEI: u8 = 0x78;
    const PLP: u8 = 0x28;
    const IRQ_DISABLE: u8 = 0x04;

    let op = cpu.memory.peek(cpu.pc);
    let status_before = cpu.status;
    if op == BRK {
        cpu.memory.hardware_mut().begin_sequence();
        watched_call!(*breakpoints, cpu.step());
        cpu.memory.hardware_mut().end_sequence();
        return;
    }
    let cycles = watched_call!(*breakpoints, cpu.step());

    // The interrupt lines are sampled in the next to last cycle, but a taken
    // branch within a page has already done it one cycle earlier.
    let taken_branch = op & 0x1F == 0x10 && cycles == 3;
    // These change the I flag only after it has been looked at
    let status = if matches!(op, CLI | SEI | PLP) {
        status_before
    } else {
        cpu.status
    };
    let hardware = cpu.memory.hardware_mut();
    let (nmi, irq) = hardware.sampled_interrupts(1 + taken_branch as u8);
    if nmi {
        hardware.nmi_pending = false;
        hardware.begin_sequence();
        watched_call!(*breakpoints, cpu.trigger_nmi());
        cpu.memory.hardware_mut().end_sequence();
    } else if irq && status & IRQ_DISABLE == 0 {
        hardware.begin_sequence();
        watched_call!(*breakpoints, cpu.trigger_irq_unmasked());
        cpu.memory.hardware_mut().end_sequence();
    }
}

/// Registers and flags for a debugger
pub fn cpu_state<B: Board>(cpu: &Cpu6502<Bus<B>>) -> CpuState {
    let mut state = CpuState::new(cpu.pc as u32);
    state.add_register(CpuRegister::new_16bit("PC", cpu.pc));
    for (name, value) in [("A", cpu.a), ("X", cpu.x), ("Y", cpu.y), ("SP", cpu.sp)] {
        state.add_register(CpuRegister::new_8bit(name, value));
    }
    for (name, bit) in [
        ("N", 7),
        ("V", 6),
        ("B", 4),
        ("D", 3),
        ("I", 2),
        ("Z", 1),
        ("C", 0),
    ] {
        state.add_flag(name, cpu.status >> bit & 1 != 0);
    }
    state
}

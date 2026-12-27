//! Hitachi SH-2 (SH7604)
//!
//! An interpreter of the SH-2 instruction set, with the peripherals that are on
//! the same chip as the CPU: divider, two DMA channels, free-running timer,
//! watchdog timer and interrupt controller.
//!
//! The CPU does not own its bus, so that several of them can share one: pass it
//! to [`Sh2::run`].
//!
//! # Not modelled
//! - Contents of the cache. It has tags, for the time that memory takes, but reads
//!   always see what is in memory. The data array can be used as RAM.
//! - Stalls of the pipeline, such as the use of a value right after its load.
//! - The serial interface and the user break controller, whose registers only
//!   keep what is written.
//! - Address errors: the low bits of a misaligned address are ignored.
//!
//! # References
//! - SH-1/SH-2 Software Manual (Renesas, REJ09B0171)
//! - SH7604 Hardware Manual (Renesas, REJ09B0098)

use crate::data_watch::Watched;
use crate::serde_state::big_array;
use serde::{Deserialize, Serialize};

/// The outside of the chip. Addresses have 27 bits.
pub trait Sh2Bus {
    fn read8(&mut self, addr: u32) -> u8;
    /// `addr` is even
    fn read16(&mut self, addr: u32) -> u16;
    /// `addr` is a multiple of 4
    fn read32(&mut self, addr: u32) -> u32;
    fn write8(&mut self, addr: u32, val: u8);
    fn write16(&mut self, addr: u32, val: u16);
    fn write32(&mut self, addr: u32, val: u32);

    /// Read an instruction
    fn fetch(&mut self, addr: u32) -> u16 {
        self.read16(addr)
    }

    /// Clock cycles that the bus needs to read 1, 2, 4 or 16 bytes, where 16 are
    /// a line of the cache
    fn read_time(&self, _addr: u32, _bytes: u32) -> u32 {
        0
    }

    /// Clock cycles that the bus needs to write 1, 2 or 4 bytes. The CPU goes on
    /// meanwhile, but has to wait with its next access.
    fn write_time(&self, _addr: u32, _bytes: u32) -> u32 {
        0
    }

    /// Clock cycles for a unit of 1, 2 or 4 bytes that the DMA controller moves
    fn dma_time(&self, source: u32, destination: u32, bytes: u32) -> u32 {
        self.read_time(source, bytes) + self.write_time(destination, bytes)
    }

    /// An instruction that the CPU does not have. Return true if it was handled,
    /// and false for the exception of the CPU. Lets a system replace parts of its
    /// firmware.
    fn undefined_instruction(&mut self, _cpu: &mut Sh2, _opcode: u16) -> bool {
        false
    }

    /// Level on the interrupt lines of a CPU, 0 to 15. Call
    /// [`Sh2::check_interrupts`] when it has changed.
    fn interrupt_level(&mut self, _is_slave: bool) -> u8 {
        0
    }

    /// The CPU accepts the interrupt on its interrupt lines. Returns the vector,
    /// or `None` for the one that belongs to the level.
    fn acknowledge_interrupt(&mut self, _is_slave: bool, _level: u8) -> Option<u8> {
        None
    }

    /// An instruction reads or writes `size` bytes of data at `addr`, the address that the
    /// program uses. The access itself is a call of its own. Only for
    /// breakpoints: see [`crate::data_watch`].
    #[inline(always)]
    fn on_access(&self, _addr: u32, _size: u32, _is_write: bool) {}
}

/// Run a CPU with this in place of the bus to look at the breakpoints on data.
impl<B: Sh2Bus + ?Sized> Sh2Bus for Watched<'_, B> {
    fn read8(&mut self, addr: u32) -> u8 {
        self.memory.read8(addr)
    }

    fn read16(&mut self, addr: u32) -> u16 {
        self.memory.read16(addr)
    }

    fn read32(&mut self, addr: u32) -> u32 {
        self.memory.read32(addr)
    }

    fn write8(&mut self, addr: u32, val: u8) {
        self.memory.write8(addr, val);
    }

    fn write16(&mut self, addr: u32, val: u16) {
        self.memory.write16(addr, val);
    }

    fn write32(&mut self, addr: u32, val: u32) {
        self.memory.write32(addr, val);
    }

    fn fetch(&mut self, addr: u32) -> u16 {
        self.memory.fetch(addr)
    }

    fn read_time(&self, addr: u32, bytes: u32) -> u32 {
        self.memory.read_time(addr, bytes)
    }

    fn write_time(&self, addr: u32, bytes: u32) -> u32 {
        self.memory.write_time(addr, bytes)
    }

    fn dma_time(&self, source: u32, destination: u32, bytes: u32) -> u32 {
        self.memory.dma_time(source, destination, bytes)
    }

    fn undefined_instruction(&mut self, cpu: &mut Sh2, opcode: u16) -> bool {
        self.memory.undefined_instruction(cpu, opcode)
    }

    fn interrupt_level(&mut self, is_slave: bool) -> u8 {
        self.memory.interrupt_level(is_slave)
    }

    fn acknowledge_interrupt(&mut self, is_slave: bool, level: u8) -> Option<u8> {
        self.memory.acknowledge_interrupt(is_slave, level)
    }

    fn on_access(&self, addr: u32, size: u32, is_write: bool) {
        // The same memory, with and without the cache
        let mask = if addr >> 29 <= 1 {
            0x07FF_FFFF
        } else {
            u32::MAX
        };
        self.compare(addr & !(size - 1), size, mask, is_write);
    }
}

pub const SR_T: u32 = 0x001;
pub const SR_S: u32 = 0x002;
pub const SR_I: u32 = 0x0F0;
pub const SR_Q: u32 = 0x100;
pub const SR_M: u32 = 0x200;
const SR_MASK: u32 = 0x3F3;

mod vector {
    pub const ILLEGAL: u32 = 4;
    pub const NMI: u32 = 11;
    /// First vector of the interrupt lines
    pub const IRL: u32 = 64;
}

/// Bits of the timer status register FTCSR
mod frt {
    pub const CAPTURE: u8 = 0x80;
    pub const MATCH_A: u8 = 0x08;
    pub const MATCH_B: u8 = 0x04;
    pub const OVERFLOW: u8 = 0x02;
    pub const CLEAR_ON_MATCH_A: u8 = 0x01;
}

/// Free-running timer
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
struct FreeRunningTimer {
    /// Clock cycles that have not made a step yet
    prescaler: u32,
    counter: u16,
    capture: u16,
    compare: [u16; 2],
    enable: u8,
    status: u8,
    control: u8,
    output: u8,
    /// High byte of a 16-bit register between two byte accesses
    temp: u8,
}

impl FreeRunningTimer {
    fn divider(&self) -> Option<u32> {
        match self.control & 3 {
            0 => Some(8),
            1 => Some(32),
            2 => Some(128),
            _ => None, // external clock
        }
    }

    fn advance(&mut self, clocks: u32) {
        let Some(divider) = self.divider() else {
            return;
        };
        self.prescaler += clocks;
        let mut steps = self.prescaler / divider;
        self.prescaler %= divider;
        while steps > 0 {
            // Go to the next interesting value at once
            let clear = self.status & frt::CLEAR_ON_MATCH_A != 0;
            let to = |target: u16| (target.wrapping_sub(self.counter).wrapping_sub(1) as u32) + 1;
            let next = to(self.compare[0]).min(to(self.compare[1])).min(to(0));
            let count = steps.min(next);
            steps -= count;
            self.counter = self.counter.wrapping_add(count as u16);
            if count < next {
                break;
            }
            if self.counter == 0 {
                self.status |= frt::OVERFLOW;
            }
            if self.counter == self.compare[1] {
                self.status |= frt::MATCH_B;
            }
            if self.counter == self.compare[0] {
                self.status |= frt::MATCH_A;
                if clear {
                    self.counter = 0;
                }
            }
        }
    }
}

/// Watchdog timer, usually an interval timer
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
struct Watchdog {
    prescaler: u32,
    counter: u8,
    control: u8,
    reset: u8,
}

impl Watchdog {
    fn advance(&mut self, clocks: u32) {
        if self.control & 0x20 == 0 {
            return;
        }
        let divider = [2, 64, 128, 256, 512, 1024, 4096, 8192][self.control as usize & 7];
        self.prescaler += clocks;
        let steps = self.prescaler / divider;
        self.prescaler %= divider;
        let sum = self.counter as u32 + steps;
        self.counter = sum as u8;
        if sum > 0xFF {
            if self.control & 0x40 == 0 {
                self.control |= 0x80;
            } else {
                self.reset |= 0x80;
            }
        }
    }
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
struct Divider {
    divisor: u32,
    control: u32,
    vector: u32,
    high: u32,
    low: u32,
}

impl Divider {
    fn divide_32(&mut self, dividend: u32) {
        self.high = ((dividend as i32) >> 31) as u32;
        self.low = dividend;
        self.divide_64();
    }

    fn divide_64(&mut self) {
        let dividend = ((self.high as u64) << 32 | self.low as u64) as i64;
        let divisor = self.divisor as i32 as i64;
        let quotient = dividend.checked_div(divisor);
        match quotient.and_then(|q| i32::try_from(q).ok()) {
            Some(quotient) => {
                self.high = (dividend % divisor) as u32;
                self.low = quotient as u32;
            }
            None => {
                self.control |= 1;
                // The result is limited, unless the overflow interrupt is on
                if self.control & 2 == 0 {
                    let negative = (dividend < 0) != (divisor < 0);
                    self.low = if negative { 0x8000_0000 } else { 0x7FFF_FFFF };
                }
            }
        }
    }
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
struct DmaChannel {
    source: u32,
    destination: u32,
    count: u32,
    control: u32,
    vector: u32,
    request: u8,
    /// Clock at which a transfer ends. Its data has been moved before.
    end: Option<u64>,
}

impl DmaChannel {
    fn finish(&mut self) {
        if self.end.take().is_some() {
            self.count = 0;
            self.control |= 2;
        }
    }
}

/// An interrupt of a peripheral on the chip
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
struct InternalInterrupt {
    level: u8,
    vector: u8,
}

/// Bits of the cache control register CCR
mod ccr {
    pub const ENABLE: u8 = 0x01;
    pub const NO_INSTRUCTION_FILL: u8 = 0x02;
    pub const NO_DATA_FILL: u8 = 0x04;
    pub const TWO_WAYS: u8 = 0x08;
    pub const PURGE: u8 = 0x10;
}

/// Clock cycles for registers of the timers and the interrupt controller
const PERIPHERAL_TIME: u64 = 10;

const NO_LINE: u32 = u32::MAX;

/// Which lines of memory are in the cache: 64 sets of four, with 16 bytes each
#[derive(Debug, Clone, Serialize, Deserialize)]
struct CacheTags {
    control: u8,
    /// Addresses of the lines, or [`NO_LINE`]
    #[serde(with = "big_array")]
    lines: [u32; 256],
    /// Ways of each set from the last to the first used, with 2 bits each
    #[serde(with = "big_array")]
    order: [u8; 64],
    /// Line of the last instruction
    last: u32,
}

impl CacheTags {
    fn new() -> Self {
        Self {
            control: 0,
            lines: [NO_LINE; 256],
            order: [0b11_10_01_00; 64],
            last: NO_LINE,
        }
    }

    fn purge(&mut self) {
        self.lines = [NO_LINE; 256];
        self.order = [0b11_10_01_00; 64];
        self.last = NO_LINE;
    }

    fn purge_line(&mut self, addr: u32) {
        let line = addr & 0x1FFF_FFF0;
        let set = (addr >> 4 & 63) as usize * 4;
        for tag in &mut self.lines[set..set + 4] {
            if *tag == line {
                *tag = NO_LINE;
            }
        }
        self.last = NO_LINE;
    }

    /// Write to the address array: the tag of a way.
    fn write_tag(&mut self, addr: u32) {
        let valid = addr & 4 != 0;
        let way = (self.control >> 6) as usize;
        self.lines[(addr >> 4 & 63) as usize * 4 + way] =
            if valid { addr & 0x1FFF_FFF0 } else { NO_LINE };
        self.last = NO_LINE;
    }

    /// Look for the line of an address, and take it in. Returns true when it was
    /// there.
    #[inline]
    fn access(&mut self, addr: u32, no_fill: u8) -> bool {
        let line = addr & 0x1FFF_FFF0;
        let set = (addr >> 4 & 63) as usize;
        let tags: &mut [u32; 4] = (&mut self.lines[set * 4..set * 4 + 4])
            .try_into()
            .expect("four ways");
        let two_ways = self.control & ccr::TWO_WAYS != 0;
        let order = self.order[set];
        let found = (0..4).find(|&way| tags[way] == line && (way >= 2 || !two_ways));
        let way = match found {
            Some(way) => way,
            None if self.control & no_fill != 0 => return false,
            None => {
                // The one that has not been used for the longest time
                let way = (0..4)
                    .rev()
                    .map(|i| (order >> (i * 2) & 3) as usize)
                    .find(|&way| way >= 2 || !two_ways)
                    .unwrap_or(3);
                if tags[way] == self.last {
                    self.last = NO_LINE;
                }
                tags[way] = line;
                way
            }
        };
        // Move it to the front
        let mut position = 0;
        while order >> position & 3 != way as u8 {
            position += 2;
        }
        let before = order & ((1 << position) - 1);
        let after = (order as u16 >> (position + 2) << (position + 2)) as u8;
        self.order[set] = after | before << 2 | way as u8;
        found.is_some()
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Sh2 {
    pub r: [u32; 16],
    pub sr: u32,
    pub gbr: u32,
    pub vbr: u32,
    pub mach: u32,
    pub macl: u32,
    pub pr: u32,
    pub pc: u32,
    /// Second CPU of a pair (shown by the MASTER pin)
    pub is_slave: bool,
    /// SLEEP waits for an interrupt
    pub sleeping: bool,
    /// Clock cycles since the start
    pub cycles: u64,
    /// Time up to which the timers have run
    timer_cycles: u64,

    /// Interrupts wait for one instruction after some accesses to registers
    hold_interrupts: bool,
    /// Something may be waiting for the CPU
    interrupts_changed: bool,
    nmi: bool,
    internal: Option<InternalInterrupt>,

    timer: FreeRunningTimer,
    watchdog: Watchdog,
    divider: Divider,
    dma: [DmaChannel; 2],
    dma_operation: u32,
    /// Interrupt priorities IPRA and IPRB
    priority: [u16; 2],
    /// Vectors VCRA to VCRD
    vectors: [u16; 4],
    vector_watchdog: u16,
    interrupt_control: u16,
    cache: CacheTags,
    /// Clock at which the last write ends
    bus_free: u64,
    /// Registers of the bus controller and others without a function here
    #[serde(with = "big_array")]
    other: [u8; 0x200],
    /// Data array of the cache
    #[serde(with = "crate::serde_state::blob")]
    data_array: Vec<u8>,
}

impl Sh2 {
    pub fn new(is_slave: bool) -> Self {
        Self {
            r: [0; 16],
            sr: SR_I,
            gbr: 0,
            vbr: 0,
            mach: 0,
            macl: 0,
            pr: 0,
            pc: 0,
            is_slave,
            sleeping: false,
            cycles: 0,
            timer_cycles: 0,
            hold_interrupts: false,
            interrupts_changed: false,
            nmi: false,
            internal: None,
            timer: FreeRunningTimer {
                enable: 1,
                compare: [0xFFFF; 2],
                output: 0xE0,
                ..Default::default()
            },
            watchdog: Watchdog::default(),
            divider: Divider::default(),
            dma: Default::default(),
            dma_operation: 0,
            priority: [0; 2],
            vectors: [0; 4],
            vector_watchdog: 0,
            interrupt_control: 0,
            cache: CacheTags::new(),
            bus_free: 0,
            other: [0; 0x200],
            data_array: vec![0; 0x1000],
        }
    }

    /// Power-on reset. The time goes on.
    pub fn reset<B: Sh2Bus>(&mut self, bus: &mut B) {
        let cycles = self.cycles;
        *self = Self::new(self.is_slave);
        self.cycles = cycles;
        self.timer_cycles = cycles;
        self.pc = bus.read32(0);
        self.r[15] = bus.read32(4);
    }

    /// The level on the interrupt lines has changed.
    pub fn check_interrupts(&mut self) {
        self.interrupts_changed = true;
    }

    /// Edge on the NMI pin
    pub fn trigger_nmi(&mut self) {
        self.nmi = true;
        self.interrupt_control |= 0x8000;
        self.interrupts_changed = true;
    }

    /// Edge on the input capture pin of the free-running timer
    pub fn trigger_input_capture(&mut self) {
        self.update_timers();
        self.timer.capture = self.timer.counter;
        self.timer.status |= frt::CAPTURE;
        self.update_internal_interrupt();
    }

    /// Run until `end`, a value of [`Self::cycles`].
    pub fn run<B: Sh2Bus>(&mut self, bus: &mut B, end: u64) {
        while self.cycles < end {
            if self.sleeping && !self.interrupts_changed {
                self.cycles = end;
                break;
            }
            self.step(bus);
        }
        self.update_timers();
    }

    /// Accept an interrupt or run an instruction, with its delay slot.
    #[inline]
    pub fn step<B: Sh2Bus>(&mut self, bus: &mut B) {
        if self.interrupts_changed && !self.hold_interrupts {
            self.accept_interrupt(bus);
            if self.sleeping {
                self.cycles += 1;
                return;
            }
        }
        self.hold_interrupts = false;
        let opcode = self.fetch(bus, self.pc);
        self.pc = self.pc.wrapping_add(2);
        self.execute(bus, opcode);
    }

    #[inline(always)]
    fn fetch<B: Sh2Bus>(&mut self, bus: &mut B, addr: u32) -> u16 {
        if addr & !15 != self.cache.last {
            if let Some(opcode) = self.fetch_line(bus, addr) {
                return opcode;
            }
        }
        bus.fetch(addr & 0x07FF_FFFE)
    }

    /// Fetch from another line than the last time, or without the cache.
    fn fetch_line<B: Sh2Bus>(&mut self, bus: &mut B, addr: u32) -> Option<u16> {
        match addr >> 29 {
            0 if self.cache.control & ccr::ENABLE != 0 => {
                if self.cache.access(addr, ccr::NO_INSTRUCTION_FILL) {
                    self.cache.last = addr & !15;
                } else if self.cache.control & ccr::NO_INSTRUCTION_FILL != 0 {
                    self.wait_for_read(bus, addr, 4);
                } else {
                    self.wait_for_read(bus, addr, 16);
                    self.cache.last = addr & !15;
                }
                None
            }
            4 | 6 => {
                let i = addr as usize & 0xFFE;
                Some(u16::from_be_bytes([
                    self.data_array[i],
                    self.data_array[i + 1],
                ]))
            }
            _ => {
                // Two instructions at a time
                if addr & 2 == 0 {
                    self.wait_for_read(bus, addr, 4);
                }
                None
            }
        }
    }

    #[inline(always)]
    fn wait_for_read<B: Sh2Bus>(&mut self, bus: &mut B, addr: u32, bytes: u32) {
        let time = bus.read_time(addr & 0x07FF_FFFF, bytes);
        self.cycles = self.cycles.max(self.bus_free) + time as u64;
    }

    /// The program reads data from outside of the chip.
    #[inline(always)]
    fn read_external<B: Sh2Bus>(&mut self, bus: &mut B, addr: u32, bytes: u32) {
        if addr >> 29 == 0 && self.cache.control & ccr::ENABLE != 0 {
            if self.cache.access(addr, ccr::NO_DATA_FILL) {
                return;
            }
            if self.cache.control & ccr::NO_DATA_FILL == 0 {
                return self.wait_for_read(bus, addr, 16);
            }
        }
        self.wait_for_read(bus, addr, bytes);
    }

    #[inline(always)]
    fn write_external<B: Sh2Bus>(&mut self, bus: &mut B, addr: u32, bytes: u32) {
        let time = bus.write_time(addr & 0x07FF_FFFF, bytes);
        self.cycles = self.cycles.max(self.bus_free);
        self.bus_free = self.cycles + time as u64;
    }

    // --- Exceptions ---

    fn accept_interrupt<B: Sh2Bus>(&mut self, bus: &mut B) {
        self.interrupts_changed = false;
        let mask = (self.sr & SR_I) >> 4;
        if self.nmi {
            self.nmi = false;
            self.exception(bus, vector::NMI, self.pc);
            self.sr |= SR_I;
            return;
        }
        let external = bus.interrupt_level(self.is_slave);
        let internal = self.internal.filter(|i| i.level > external);
        let level = internal.map_or(external, |i| i.level) as u32;
        if level <= mask {
            return;
        }
        let vector = match internal {
            Some(internal) => internal.vector as u32,
            None => match bus.acknowledge_interrupt(self.is_slave, external) {
                Some(vector) => vector as u32,
                None => vector::IRL + level / 2,
            },
        };
        self.exception(bus, vector, self.pc);
        self.sr = self.sr & !SR_I | level << 4;
        // Something else may be waiting when this one is done
        self.interrupts_changed = true;
    }

    fn exception<B: Sh2Bus>(&mut self, bus: &mut B, vector: u32, return_address: u32) {
        self.sleeping = false;
        self.push(bus, self.sr);
        self.push(bus, return_address);
        self.pc = self.load32(bus, self.vbr.wrapping_add(vector * 4));
        self.cycles += 11;
    }

    fn push<B: Sh2Bus>(&mut self, bus: &mut B, val: u32) {
        self.r[15] = self.r[15].wrapping_sub(4);
        self.store32(bus, self.r[15], val);
    }

    /// Set the status register, which may let an interrupt in.
    pub fn set_sr(&mut self, val: u32) {
        self.sr = val & SR_MASK;
        self.interrupts_changed = true;
    }

    // --- Memory ---

    /// Read like an instruction of the program
    #[inline(always)]
    pub fn load32<B: Sh2Bus>(&mut self, bus: &mut B, addr: u32) -> u32 {
        bus.on_access(addr, 4, false);
        if addr >> 29 <= 1 {
            self.read_external(bus, addr, 4);
            return bus.read32(addr & 0x07FF_FFFC);
        }
        match addr >> 29 {
            4 | 6 => {
                let i = addr as usize & 0xFFC;
                let bytes = &self.data_array[i..i + 4];
                bytes.iter().fold(0, |v, &b| v << 8 | b as u32)
            }
            7 => self.read_register32(addr & !3),
            _ => 0,
        }
    }

    #[inline(always)]
    pub fn load16<B: Sh2Bus>(&mut self, bus: &mut B, addr: u32) -> u16 {
        bus.on_access(addr, 2, false);
        if addr >> 29 <= 1 {
            self.read_external(bus, addr, 2);
            return bus.read16(addr & 0x07FF_FFFE);
        }
        match addr >> 29 {
            4 | 6 => {
                let i = addr as usize & 0xFFE;
                u16::from_be_bytes([self.data_array[i], self.data_array[i + 1]])
            }
            7 => self.read_register16(addr & !1),
            _ => 0,
        }
    }

    #[inline(always)]
    pub fn load8<B: Sh2Bus>(&mut self, bus: &mut B, addr: u32) -> u8 {
        bus.on_access(addr, 1, false);
        if addr >> 29 <= 1 {
            self.read_external(bus, addr, 1);
            return bus.read8(addr & 0x07FF_FFFF);
        }
        match addr >> 29 {
            4 | 6 => self.data_array[addr as usize & 0xFFF],
            7 => self.read_register8(addr),
            _ => 0,
        }
    }

    #[inline(always)]
    pub fn store32<B: Sh2Bus>(&mut self, bus: &mut B, addr: u32, val: u32) {
        bus.on_access(addr, 4, true);
        if addr >> 29 <= 1 {
            self.write_external(bus, addr, 4);
            return bus.write32(addr & 0x07FF_FFFC, val);
        }
        match addr >> 29 {
            4 | 6 => {
                let i = addr as usize & 0xFFC;
                self.data_array[i..i + 4].copy_from_slice(&val.to_be_bytes());
            }
            2 | 5 => self.cache.purge_line(addr),
            3 => self.cache.write_tag(addr),
            7 => self.write_register32(bus, addr & !3, val),
            _ => {}
        }
    }

    #[inline(always)]
    pub fn store16<B: Sh2Bus>(&mut self, bus: &mut B, addr: u32, val: u16) {
        bus.on_access(addr, 2, true);
        if addr >> 29 <= 1 {
            self.write_external(bus, addr, 2);
            return bus.write16(addr & 0x07FF_FFFE, val);
        }
        match addr >> 29 {
            4 | 6 => {
                let i = addr as usize & 0xFFE;
                self.data_array[i..i + 2].copy_from_slice(&val.to_be_bytes());
            }
            2 | 5 => self.cache.purge_line(addr),
            7 => self.write_register16(bus, addr & !1, val),
            _ => {}
        }
    }

    #[inline(always)]
    pub fn store8<B: Sh2Bus>(&mut self, bus: &mut B, addr: u32, val: u8) {
        bus.on_access(addr, 1, true);
        if addr >> 29 <= 1 {
            self.write_external(bus, addr, 1);
            return bus.write8(addr & 0x07FF_FFFF, val);
        }
        match addr >> 29 {
            4 | 6 => self.data_array[addr as usize & 0xFFF] = val,
            2 | 5 => self.cache.purge_line(addr),
            7 => self.write_register8(addr, val),
            _ => {}
        }
    }

    // --- Peripherals ---

    fn update_timers(&mut self) {
        let clocks = (self.cycles - self.timer_cycles) as u32;
        self.timer_cycles = self.cycles;
        let before = (self.timer.status, self.watchdog.control);
        self.timer.advance(clocks);
        self.watchdog.advance(clocks);
        let mut changed = before != (self.timer.status, self.watchdog.control);
        for channel in &mut self.dma {
            if channel.end.is_some_and(|end| end <= self.cycles) {
                channel.finish();
                changed = true;
            }
        }
        if changed {
            self.update_internal_interrupt();
        }
    }

    /// Find the most important interrupt of the peripherals.
    fn update_internal_interrupt(&mut self) {
        let mut best: Option<InternalInterrupt> = None;
        let mut offer = |active: bool, level: u16, vector: u16| {
            let level = level as u8 & 15;
            if active && level > best.map_or(0, |b| b.level) {
                let vector = vector as u8 & 0x7F;
                best = Some(InternalInterrupt { level, vector });
            }
        };
        let [ipra, iprb] = self.priority;
        offer(
            self.divider.control & 3 == 3,
            ipra >> 12,
            self.divider.vector as u16,
        );
        for channel in &self.dma {
            // Interrupt enable and transfer end
            offer(channel.control & 6 == 6, ipra >> 8, channel.vector as u16);
        }
        offer(
            self.watchdog.control & 0xC0 == 0x80,
            ipra >> 4,
            self.vector_watchdog >> 8,
        );
        let timer = self.timer.status & self.timer.enable;
        offer(timer & frt::CAPTURE != 0, iprb >> 8, self.vectors[2] >> 8);
        offer(
            timer & (frt::MATCH_A | frt::MATCH_B) != 0,
            iprb >> 8,
            self.vectors[2],
        );
        offer(timer & frt::OVERFLOW != 0, iprb >> 8, self.vectors[3] >> 8);
        self.internal = best;
        self.interrupts_changed = true;
    }

    fn read_register8(&mut self, addr: u32) -> u8 {
        if addr < 0xFFFF_FE00 {
            return 0;
        }
        if addr & 0x100 == 0 {
            // Behind a slower bus
            self.cycles += PERIPHERAL_TIME;
        }
        match addr & 0x1FF {
            0x010..=0x019 => {
                self.update_timers();
                let timer = &mut self.timer;
                let mut high = |val: u16| {
                    timer.temp = val as u8;
                    (val >> 8) as u8
                };
                match addr & 0xF {
                    0x0 => timer.enable,
                    0x1 => timer.status,
                    0x2 => high(timer.counter),
                    0x3 | 0x9 => timer.temp,
                    0x4 => (timer.compare[timer.output as usize >> 4 & 1] >> 8) as u8,
                    0x5 => timer.compare[timer.output as usize >> 4 & 1] as u8,
                    0x6 => timer.control,
                    0x7 => timer.output,
                    _ => high(timer.capture),
                }
            }
            0x071 | 0x072 => self.dma[(addr as usize & 3) - 1].request,
            0x080 => {
                self.update_timers();
                self.watchdog.control | 0x18
            }
            0x081 => {
                self.update_timers();
                self.watchdog.counter
            }
            0x083 => self.watchdog.reset | 0x1F,
            0x092 => self.cache.control,
            0x060..=0x069 | 0x0E0..=0x0E5 => {
                let word = self.read_register16(addr & !1);
                word.to_be_bytes()[addr as usize & 1]
            }
            0x100..=0x1FF => {
                let long = self.read_register32(addr & !3);
                long.to_be_bytes()[addr as usize & 3]
            }
            offset => self.other[offset as usize],
        }
    }

    fn write_register8(&mut self, addr: u32, val: u8) {
        if addr < 0xFFFF_FE00 {
            return;
        }
        match addr & 0x1FF {
            0x010..=0x019 => {
                self.update_timers();
                let timer = &mut self.timer;
                let compare = timer.output as usize >> 4 & 1;
                let word = u16::from_be_bytes([timer.temp, val]);
                match addr & 0xF {
                    0x0 => timer.enable = val & 0x8E | 1,
                    // Flags can only be cleared
                    0x1 => timer.status = timer.status & val & 0x8E | val & 1,
                    0x2 | 0x4 => timer.temp = val,
                    0x3 => timer.counter = word,
                    0x5 => timer.compare[compare] = word,
                    0x6 => timer.control = val & 0x83,
                    0x7 => timer.output = val | 0xE0,
                    _ => {}
                }
                self.update_internal_interrupt();
            }
            0x071 | 0x072 => self.dma[(addr as usize & 3) - 1].request = val & 3,
            0x092 => {
                self.cache.control = val & !ccr::PURGE & !0x20;
                if val & ccr::PURGE != 0 {
                    self.cache.purge();
                }
                self.cache.last = NO_LINE;
            }
            0x060..=0x069 | 0x0E0..=0x0E5 => {
                let mut bytes = self.read_register16(addr & !1).to_be_bytes();
                bytes[addr as usize & 1] = val;
                self.write_interrupt_register(addr & 0x1FE, u16::from_be_bytes(bytes));
            }
            offset => self.other[offset as usize] = val,
        }
    }

    fn read_register16(&mut self, addr: u32) -> u16 {
        if addr < 0xFFFF_FE00 {
            return 0;
        }
        match addr & 0x1FF {
            0x060 => self.priority[1],
            0x062..=0x068 => self.vectors[(addr as usize & 0xF) / 2 - 1],
            0x0E0 => self.interrupt_control,
            0x0E2 => self.priority[0],
            0x0E4 => self.vector_watchdog,
            0x100..=0x1FF => {
                let long = self.read_register32(addr & !3);
                if addr & 2 == 0 {
                    (long >> 16) as u16
                } else {
                    long as u16
                }
            }
            _ => u16::from_be_bytes([self.read_register8(addr), self.read_register8(addr + 1)]),
        }
    }

    fn write_interrupt_register(&mut self, offset: u32, val: u16) {
        match offset {
            0x060 => self.priority[1] = val & 0xFF00,
            0x062..=0x068 => self.vectors[(offset as usize & 0xF) / 2 - 1] = val & 0x7F7F,
            0x0E0 => {
                self.interrupt_control = self.interrupt_control & 0x8000 | val & 0x0101;
            }
            0x0E2 => self.priority[0] = val & 0xFFF0,
            _ => self.vector_watchdog = val & 0x7F7F,
        }
        self.update_internal_interrupt();
    }

    fn write_register16<B: Sh2Bus>(&mut self, bus: &mut B, addr: u32, val: u16) {
        if addr < 0xFFFF_FE00 {
            // Mode of the memory chips
            return;
        }
        match addr & 0x1FF {
            offset @ (0x060..=0x069 | 0x0E0..=0x0E5) => self.write_interrupt_register(offset, val),
            0x080 => {
                self.update_timers();
                match val >> 8 {
                    // The overflow flag can only be cleared
                    0xA5 => {
                        let flag = self.watchdog.control & val as u8 & 0x80;
                        self.watchdog.control = val as u8 & 0x7F | flag;
                        if val & 0x20 == 0 {
                            self.watchdog.counter = 0;
                        }
                    }
                    0x5A => self.watchdog.counter = val as u8,
                    _ => {}
                }
                self.update_internal_interrupt();
            }
            0x082 => match val >> 8 {
                0xA5 => self.watchdog.reset &= val as u8 | 0x7F,
                0x5A => self.watchdog.reset = self.watchdog.reset & 0x80 | val as u8 & 0x60,
                _ => {}
            },
            // Word writes to these get to the low half
            0x100..=0x1FF => self.write_register32(bus, addr & !3, val as u32),
            _ => {
                let [high, low] = val.to_be_bytes();
                self.write_register8(addr, high);
                self.write_register8(addr + 1, low);
            }
        }
    }

    fn read_register32(&mut self, addr: u32) -> u32 {
        if addr < 0xFFFF_FE00 {
            return 0;
        }
        if self.dma.iter().any(|channel| channel.end.is_some()) {
            self.update_timers();
        }
        let divider = &self.divider;
        match addr & 0x1FF {
            0x100 | 0x120 => divider.divisor,
            0x104 | 0x114 | 0x11C | 0x124 | 0x134 | 0x13C => divider.low,
            0x108 | 0x128 => divider.control,
            0x10C | 0x12C => divider.vector,
            0x110 | 0x118 | 0x130 | 0x138 => divider.high,
            offset @ 0x180..=0x19F => {
                let channel = &self.dma[offset as usize >> 4 & 1];
                match offset & 0xC {
                    0x0 => channel.source,
                    0x4 => channel.destination,
                    0x8 => channel.count,
                    _ => channel.control,
                }
            }
            0x1A0 => self.dma[0].vector,
            0x1A8 => self.dma[1].vector,
            0x1B0 => self.dma_operation,
            // The CPU knows by this bit of BCR1 that it is the slave
            0x1E0 => {
                let low = u16::from_be_bytes([self.other[0x1E2], self.other[0x1E3]]);
                low as u32 & 0x1FF7 | (self.is_slave as u32) << 15
            }
            offset @ 0x100.. => {
                let i = offset as usize;
                let bytes = &self.other[i..i + 4];
                bytes.iter().fold(0, |v, &b| v << 8 | b as u32)
            }
            _ => {
                let high = self.read_register16(addr) as u32;
                high << 16 | self.read_register16(addr + 2) as u32
            }
        }
    }

    fn write_register32<B: Sh2Bus>(&mut self, bus: &mut B, addr: u32, val: u32) {
        if addr < 0xFFFF_FE00 {
            return;
        }
        let divider = &mut self.divider;
        match addr & 0x1FF {
            0x100 | 0x120 => divider.divisor = val,
            0x104 | 0x124 => {
                divider.divide_32(val);
                self.cycles += 39;
                self.update_internal_interrupt();
            }
            0x108 | 0x128 => {
                divider.control = val & 3;
                self.update_internal_interrupt();
            }
            0x10C | 0x12C => {
                divider.vector = val & 0xFFFF;
                self.update_internal_interrupt();
            }
            0x110 | 0x130 => divider.high = val,
            0x114 | 0x134 => {
                divider.low = val;
                divider.divide_64();
                self.cycles += 39;
                self.update_internal_interrupt();
            }
            0x118 | 0x138 => divider.high = val,
            0x11C | 0x13C => divider.low = val,
            offset @ 0x180..=0x19F => {
                let channel = &mut self.dma[offset as usize >> 4 & 1];
                channel.finish();
                match offset & 0xC {
                    0x0 => channel.source = val,
                    0x4 => channel.destination = val,
                    0x8 => channel.count = val & 0xFF_FFFF,
                    // The end flag can only be cleared
                    _ => {
                        channel.control = val & 0xFFFD | channel.control & val & 2;
                        self.run_dma(bus);
                    }
                }
            }
            0x1A0 => self.dma[0].vector = val & 0xFFFF,
            0x1A8 => self.dma[1].vector = val & 0xFFFF,
            0x1B0 => {
                self.dma_operation = val & 9 | self.dma_operation & val & 6;
                self.run_dma(bus);
            }
            offset @ 0x100.. => {
                let i = offset as usize;
                self.other[i..i + 4].copy_from_slice(&val.to_be_bytes());
            }
            _ => {
                self.write_register16(bus, addr, (val >> 16) as u16);
                self.write_register16(bus, addr + 2, val as u16);
            }
        }
    }

    /// Run the channels that are enabled. A transfer happens at once, but its end
    /// is seen after the time that it takes.
    fn run_dma<B: Sh2Bus>(&mut self, bus: &mut B) {
        for i in 0..2 {
            let mut channel = self.dma[i];
            // Master enable without errors, channel enable without end flag
            if self.dma_operation & 7 != 1 || channel.control & 3 != 1 || channel.end.is_some() {
                continue;
            }
            // Only requests by the program itself
            if channel.control & 0x200 == 0 {
                continue;
            }
            let size = channel.control >> 10 & 3;
            let width = [1u32, 2, 4, 4][size as usize];
            let step = |mode: u32| match mode & 3 {
                1 => width,
                2 => width.wrapping_neg(),
                _ => 0,
            };
            // Sources of 16-byte units always count up
            let source_step = if size == 3 {
                4
            } else {
                step(channel.control >> 12)
            };
            let destination_step = step(channel.control >> 14);
            let mut count = if channel.count == 0 {
                0x100_0000
            } else {
                channel.count
            };
            if size == 3 {
                count = count.next_multiple_of(4);
            }
            let mut time = 0;
            for _ in 0..count {
                let (from, to) = (channel.source, channel.destination);
                let (source, destination) = (from & 0x07FF_FFFF, to & 0x07FF_FFFF);
                time += bus.dma_time(source, destination, width);
                match width {
                    // Not through the cache
                    1 => {
                        let val = bus.read8(source);
                        bus.write8(destination, val);
                    }
                    2 => {
                        let val = bus.read16(source & !1);
                        bus.write16(destination & !1, val);
                    }
                    _ => {
                        let val = bus.read32(source & !3);
                        bus.write32(destination & !3, val);
                    }
                }
                channel.source = from.wrapping_add(source_step);
                channel.destination = to.wrapping_add(destination_step);
            }
            // One after the other on the bus
            let start = self.dma[i ^ 1].end.unwrap_or(0).max(self.cycles);
            channel.end = Some(start + time as u64);
            self.dma[i] = channel;
        }
        self.update_internal_interrupt();
    }

    // --- Instructions ---

    #[inline(always)]
    fn set_t(&mut self, val: bool) {
        self.sr = self.sr & !SR_T | val as u32;
    }

    #[inline(always)]
    fn t(&self) -> u32 {
        self.sr & SR_T
    }

    /// Run the instruction in the delay slot and go on at `target`.
    #[inline(always)]
    fn branch_delayed<B: Sh2Bus>(&mut self, bus: &mut B, target: u32) {
        let opcode = self.fetch(bus, self.pc);
        // Addresses relative to the PC count from the target in a delay slot
        self.pc = target;
        self.execute_in_slot(bus, opcode);
    }

    // Keeps the recursion out of the way of the optimizer
    #[inline(never)]
    fn execute_in_slot<B: Sh2Bus>(&mut self, bus: &mut B, opcode: u16) {
        self.execute(bus, opcode);
    }

    #[inline]
    fn execute<B: Sh2Bus>(&mut self, bus: &mut B, op: u16) {
        let n = op as usize >> 8 & 15;
        let m = op as usize >> 4 & 15;
        let disp4 = op as u32 & 15;
        let imm = op as u32 & 0xFF;
        let simm = op as i8 as u32;
        self.cycles += 1;
        match op >> 12 {
            0x0 => self.execute_0(bus, op, n, m),
            0x1 => {
                let addr = self.r[n].wrapping_add(disp4 * 4);
                self.store32(bus, addr, self.r[m]);
            }
            0x2 => match op & 15 {
                0x0 => self.store8(bus, self.r[n], self.r[m] as u8),
                0x1 => self.store16(bus, self.r[n], self.r[m] as u16),
                0x2 => self.store32(bus, self.r[n], self.r[m]),
                0x4 => {
                    let val = self.r[m] as u8;
                    self.r[n] = self.r[n].wrapping_sub(1);
                    self.store8(bus, self.r[n], val);
                }
                0x5 => {
                    let val = self.r[m] as u16;
                    self.r[n] = self.r[n].wrapping_sub(2);
                    self.store16(bus, self.r[n], val);
                }
                0x6 => {
                    let val = self.r[m];
                    self.r[n] = self.r[n].wrapping_sub(4);
                    self.store32(bus, self.r[n], val);
                }
                0x7 => {
                    // DIV0S
                    let q = self.r[n] >> 31;
                    let m = self.r[m] >> 31;
                    self.sr = self.sr & !(SR_Q | SR_M | SR_T) | q << 8 | m << 9 | (q ^ m);
                }
                0x8 => self.set_t(self.r[n] & self.r[m] == 0),
                0x9 => self.r[n] &= self.r[m],
                0xA => self.r[n] ^= self.r[m],
                0xB => self.r[n] |= self.r[m],
                0xC => {
                    let bytes = (self.r[n] ^ self.r[m]).to_be_bytes();
                    self.set_t(bytes.contains(&0));
                }
                0xD => self.r[n] = self.r[n] >> 16 | self.r[m] << 16,
                0xE => self.macl = (self.r[n] & 0xFFFF).wrapping_mul(self.r[m] & 0xFFFF),
                0xF => {
                    let product = (self.r[n] as i16 as i32).wrapping_mul(self.r[m] as i16 as i32);
                    self.macl = product as u32;
                }
                _ => self.undefined(bus, op),
            },
            0x3 => {
                let (a, b) = (self.r[n], self.r[m]);
                match op & 15 {
                    0x0 => self.set_t(a == b),
                    0x2 => self.set_t(a >= b),
                    0x3 => self.set_t(a as i32 >= b as i32),
                    0x4 => self.div1(n, m),
                    0x5 => {
                        let product = a as u64 * b as u64;
                        self.mach = (product >> 32) as u32;
                        self.macl = product as u32;
                        self.cycles += 1;
                    }
                    0x6 => self.set_t(a > b),
                    0x7 => self.set_t(a as i32 > b as i32),
                    0x8 => self.r[n] = a.wrapping_sub(b),
                    0xA => {
                        let (val, borrow1) = a.overflowing_sub(b);
                        let (val, borrow2) = val.overflowing_sub(self.t());
                        self.r[n] = val;
                        self.set_t(borrow1 | borrow2);
                    }
                    0xB => {
                        let (val, overflow) = (a as i32).overflowing_sub(b as i32);
                        self.r[n] = val as u32;
                        self.set_t(overflow);
                    }
                    0xC => self.r[n] = a.wrapping_add(b),
                    0xD => {
                        let product = a as i32 as i64 * b as i32 as i64;
                        self.mach = (product >> 32) as u32;
                        self.macl = product as u32;
                        self.cycles += 1;
                    }
                    0xE => {
                        let (val, carry1) = a.overflowing_add(b);
                        let (val, carry2) = val.overflowing_add(self.t());
                        self.r[n] = val;
                        self.set_t(carry1 | carry2);
                    }
                    0xF => {
                        let (val, overflow) = (a as i32).overflowing_add(b as i32);
                        self.r[n] = val as u32;
                        self.set_t(overflow);
                    }
                    _ => self.undefined(bus, op),
                }
            }
            0x4 => self.execute_4(bus, op, n, m),
            0x5 => {
                let addr = self.r[m].wrapping_add(disp4 * 4);
                self.r[n] = self.load32(bus, addr);
            }
            0x6 => {
                let val = self.r[m];
                match op & 15 {
                    0x0 => self.r[n] = self.load8(bus, val) as i8 as u32,
                    0x1 => self.r[n] = self.load16(bus, val) as i16 as u32,
                    0x2 => self.r[n] = self.load32(bus, val),
                    0x3 => self.r[n] = val,
                    0x4 => {
                        self.r[m] = val.wrapping_add(1);
                        self.r[n] = self.load8(bus, val) as i8 as u32;
                    }
                    0x5 => {
                        self.r[m] = val.wrapping_add(2);
                        self.r[n] = self.load16(bus, val) as i16 as u32;
                    }
                    0x6 => {
                        self.r[m] = val.wrapping_add(4);
                        self.r[n] = self.load32(bus, val);
                    }
                    0x7 => self.r[n] = !val,
                    0x8 => self.r[n] = val & 0xFFFF_0000 | (val as u16).swap_bytes() as u32,
                    0x9 => self.r[n] = val.rotate_left(16),
                    0xA => {
                        let (result, borrow1) = 0u32.overflowing_sub(val);
                        let (result, borrow2) = result.overflowing_sub(self.t());
                        self.r[n] = result;
                        self.set_t(borrow1 | borrow2);
                    }
                    0xB => self.r[n] = val.wrapping_neg(),
                    0xC => self.r[n] = val & 0xFF,
                    0xD => self.r[n] = val & 0xFFFF,
                    0xE => self.r[n] = val as i8 as u32,
                    _ => self.r[n] = val as i16 as u32,
                }
            }
            0x7 => self.r[n] = self.r[n].wrapping_add(simm),
            0x8 => match n {
                0x0 => {
                    let addr = self.r[m].wrapping_add(disp4);
                    self.store8(bus, addr, self.r[0] as u8);
                }
                0x1 => {
                    let addr = self.r[m].wrapping_add(disp4 * 2);
                    self.store16(bus, addr, self.r[0] as u16);
                }
                0x4 => {
                    let addr = self.r[m].wrapping_add(disp4);
                    self.r[0] = self.load8(bus, addr) as i8 as u32;
                }
                0x5 => {
                    let addr = self.r[m].wrapping_add(disp4 * 2);
                    self.r[0] = self.load16(bus, addr) as i16 as u32;
                }
                0x8 => self.set_t(self.r[0] == simm),
                0x9 | 0xB | 0xD | 0xF => {
                    // BT and BF, and with a delay slot BT/S and BF/S
                    let taken = (self.t() != 0) == (n & 2 == 0);
                    let target = self.pc.wrapping_add(2).wrapping_add(simm << 1);
                    if n & 4 != 0 {
                        if taken {
                            self.cycles += 1;
                            self.branch_delayed(bus, target);
                        }
                    } else if taken {
                        self.cycles += 2;
                        self.pc = target;
                    }
                }
                _ => self.undefined(bus, op),
            },
            0x9 => {
                let addr = self.pc.wrapping_add(2 + imm * 2);
                self.r[n] = self.load16(bus, addr) as i16 as u32;
            }
            0xA | 0xB => {
                let disp = ((op << 4) as i16 >> 3) as u32;
                let after_slot = self.pc.wrapping_add(2);
                if op >> 12 == 0xB {
                    self.pr = after_slot;
                }
                self.cycles += 1;
                self.branch_delayed(bus, after_slot.wrapping_add(disp));
            }
            0xC => match n {
                0x0 => self.store8(bus, self.gbr.wrapping_add(imm), self.r[0] as u8),
                0x1 => self.store16(bus, self.gbr.wrapping_add(imm * 2), self.r[0] as u16),
                0x2 => self.store32(bus, self.gbr.wrapping_add(imm * 4), self.r[0]),
                0x3 => {
                    self.cycles += 7;
                    // Returns behind the instruction
                    let return_address = self.pc;
                    self.exception_trap(bus, imm, return_address);
                }
                0x4 => {
                    let addr = self.gbr.wrapping_add(imm);
                    self.r[0] = self.load8(bus, addr) as i8 as u32;
                }
                0x5 => {
                    let addr = self.gbr.wrapping_add(imm * 2);
                    self.r[0] = self.load16(bus, addr) as i16 as u32;
                }
                0x6 => {
                    let addr = self.gbr.wrapping_add(imm * 4);
                    self.r[0] = self.load32(bus, addr);
                }
                0x7 => self.r[0] = (self.pc.wrapping_add(2) & !3).wrapping_add(imm * 4),
                0x8 => self.set_t(self.r[0] & imm == 0),
                0x9 => self.r[0] &= imm,
                0xA => self.r[0] ^= imm,
                0xB => self.r[0] |= imm,
                _ => {
                    let addr = self.gbr.wrapping_add(self.r[0]);
                    let val = self.load8(bus, addr);
                    let imm = imm as u8;
                    self.cycles += 2;
                    match n {
                        0xC => self.set_t(val & imm == 0),
                        0xD => self.store8(bus, addr, val & imm),
                        0xE => self.store8(bus, addr, val ^ imm),
                        _ => self.store8(bus, addr, val | imm),
                    }
                }
            },
            0xD => {
                let addr = (self.pc.wrapping_add(2) & !3).wrapping_add(imm * 4);
                self.r[n] = self.load32(bus, addr);
            }
            0xE => self.r[n] = simm,
            _ => self.undefined(bus, op),
        }
    }

    fn exception_trap<B: Sh2Bus>(&mut self, bus: &mut B, vector: u32, return_address: u32) {
        self.push(bus, self.sr);
        self.push(bus, return_address);
        self.pc = self.load32(bus, self.vbr.wrapping_add(vector * 4));
    }

    #[cold]
    fn undefined<B: Sh2Bus>(&mut self, bus: &mut B, op: u16) {
        if !bus.undefined_instruction(self, op) {
            let addr = self.pc.wrapping_sub(2);
            self.exception(bus, vector::ILLEGAL, addr);
        }
    }

    #[inline]
    fn execute_0<B: Sh2Bus>(&mut self, bus: &mut B, op: u16, n: usize, m: usize) {
        match op & 15 {
            0x2 if m < 3 => {
                self.r[n] = [self.sr, self.gbr, self.vbr][m];
                self.hold_interrupts = true;
            }
            0x3 if m == 0 || m == 2 => {
                // BSRF and BRAF
                let after_slot = self.pc.wrapping_add(2);
                let target = after_slot.wrapping_add(self.r[n]);
                if m == 0 {
                    self.pr = after_slot;
                }
                self.cycles += 1;
                self.branch_delayed(bus, target);
            }
            0x4 => {
                let addr = self.r[n].wrapping_add(self.r[0]);
                self.store8(bus, addr, self.r[m] as u8);
            }
            0x5 => {
                let addr = self.r[n].wrapping_add(self.r[0]);
                self.store16(bus, addr, self.r[m] as u16);
            }
            0x6 => {
                let addr = self.r[n].wrapping_add(self.r[0]);
                self.store32(bus, addr, self.r[m]);
            }
            0x7 => {
                self.macl = self.r[n].wrapping_mul(self.r[m]);
                self.cycles += 1;
            }
            0x8 => match op {
                0x0008 => self.set_t(false),
                0x0018 => self.set_t(true),
                0x0028 => {
                    self.mach = 0;
                    self.macl = 0;
                }
                _ => self.undefined(bus, op),
            },
            0x9 if m == 2 => self.r[n] = self.t(),
            0x9 => match op {
                0x0009 => {}
                0x0019 => self.sr &= !(SR_Q | SR_M | SR_T),
                _ => self.undefined(bus, op),
            },
            0xA if m < 3 => {
                self.r[n] = [self.mach, self.macl, self.pr][m];
                self.hold_interrupts = true;
            }
            0xB => match op {
                0x000B => {
                    self.cycles += 1;
                    self.branch_delayed(bus, self.pr);
                }
                0x001B => {
                    self.sleeping = true;
                    self.cycles += 2;
                }
                0x002B => {
                    let sp = self.r[15];
                    let target = self.load32(bus, sp);
                    let sr = self.load32(bus, sp.wrapping_add(4));
                    self.r[15] = sp.wrapping_add(8);
                    self.set_sr(sr);
                    self.cycles += 3;
                    self.branch_delayed(bus, target);
                }
                _ => self.undefined(bus, op),
            },
            0xC => {
                let addr = self.r[m].wrapping_add(self.r[0]);
                self.r[n] = self.load8(bus, addr) as i8 as u32;
            }
            0xD => {
                let addr = self.r[m].wrapping_add(self.r[0]);
                self.r[n] = self.load16(bus, addr) as i16 as u32;
            }
            0xE => {
                let addr = self.r[m].wrapping_add(self.r[0]);
                self.r[n] = self.load32(bus, addr);
            }
            0xF => {
                // MAC.L
                let b = self.load32(bus, self.r[m]) as i32 as i64;
                self.r[m] = self.r[m].wrapping_add(4);
                let a = self.load32(bus, self.r[n]) as i32 as i64;
                self.r[n] = self.r[n].wrapping_add(4);
                let mac = ((self.mach as u64) << 32 | self.macl as u64) as i64;
                let sum = if self.sr & SR_S != 0 {
                    // The accumulator has 48 bits
                    let mac = mac << 16 >> 16;
                    let sum = mac as i128 + (a * b) as i128;
                    sum.clamp(-(1 << 47), (1 << 47) - 1) as i64
                } else {
                    mac.wrapping_add(a * b)
                };
                self.mach = (sum >> 32) as u32;
                self.macl = sum as u32;
            }
            _ => self.undefined(bus, op),
        }
    }

    #[inline]
    fn execute_4<B: Sh2Bus>(&mut self, bus: &mut B, op: u16, n: usize, m: usize) {
        let val = self.r[n];
        if op & 15 == 0xF {
            // MAC.W
            let b = self.load16(bus, self.r[m]) as i16 as i32;
            self.r[m] = self.r[m].wrapping_add(2);
            let a = self.load16(bus, self.r[n]) as i16 as i32;
            self.r[n] = self.r[n].wrapping_add(2);
            if self.sr & SR_S != 0 {
                // The accumulator has 32 bits, and a flag for overflow
                let (sum, overflow) = (self.macl as i32).overflowing_add(a * b);
                if overflow {
                    self.mach |= 1;
                    self.macl = if a * b < 0 { 0x8000_0000 } else { 0x7FFF_FFFF };
                } else {
                    self.macl = sum as u32;
                }
            } else {
                let mac = ((self.mach as u64) << 32 | self.macl as u64) as i64;
                let sum = mac.wrapping_add((a * b) as i64);
                self.mach = (sum >> 32) as u32;
                self.macl = sum as u32;
            }
            return;
        }
        match op & 0xFF {
            0x00 | 0x20 => {
                // SHLL and SHAL
                self.set_t(val >> 31 != 0);
                self.r[n] = val << 1;
            }
            0x01 => {
                self.set_t(val & 1 != 0);
                self.r[n] = val >> 1;
            }
            0x21 => {
                self.set_t(val & 1 != 0);
                self.r[n] = (val as i32 >> 1) as u32;
            }
            0x04 => {
                self.set_t(val >> 31 != 0);
                self.r[n] = val.rotate_left(1);
            }
            0x05 => {
                self.set_t(val & 1 != 0);
                self.r[n] = val.rotate_right(1);
            }
            0x24 => {
                self.r[n] = val << 1 | self.t();
                self.set_t(val >> 31 != 0);
            }
            0x25 => {
                self.r[n] = val >> 1 | self.t() << 31;
                self.set_t(val & 1 != 0);
            }
            0x08 => self.r[n] = val << 2,
            0x18 => self.r[n] = val << 8,
            0x28 => self.r[n] = val << 16,
            0x09 => self.r[n] = val >> 2,
            0x19 => self.r[n] = val >> 8,
            0x29 => self.r[n] = val >> 16,
            0x10 => {
                self.r[n] = val.wrapping_sub(1);
                self.set_t(val == 1);
            }
            0x11 => self.set_t(val as i32 >= 0),
            0x15 => self.set_t(val as i32 > 0),
            0x1B => {
                // TAS keeps the bus
                let old = self.load8(bus, val);
                self.set_t(old == 0);
                self.store8(bus, val, old | 0x80);
                self.cycles += 3;
            }
            0x0B | 0x2B => {
                // JSR and JMP
                if op & 0x20 == 0 {
                    self.pr = self.pc.wrapping_add(2);
                }
                self.cycles += 1;
                self.branch_delayed(bus, val);
            }
            // Store a register on the stack
            0x02 | 0x12 | 0x22 | 0x03 | 0x13 | 0x23 => {
                let register = if op & 1 == 0 {
                    [self.mach, self.macl, self.pr][m]
                } else {
                    self.cycles += 1;
                    [self.sr, self.gbr, self.vbr][m]
                };
                self.r[n] = val.wrapping_sub(4);
                self.store32(bus, self.r[n], register);
                self.hold_interrupts = true;
            }
            // Load it from the stack
            0x06 | 0x16 | 0x26 | 0x07 | 0x17 | 0x27 => {
                let register = self.load32(bus, val);
                self.r[n] = val.wrapping_add(4);
                if op & 1 != 0 {
                    self.cycles += 2;
                }
                self.load_register(op & 1 != 0, m, register);
            }
            0x0A | 0x1A | 0x2A => self.load_register(false, m, val),
            0x0E | 0x1E | 0x2E => self.load_register(true, m, val),
            _ => self.undefined(bus, op),
        }
    }

    fn load_register(&mut self, control: bool, m: usize, val: u32) {
        match (control, m) {
            (false, 0) => self.mach = val,
            (false, 1) => self.macl = val,
            (false, _) => self.pr = val,
            (true, 0) => self.set_sr(val),
            (true, 1) => self.gbr = val,
            (true, _) => self.vbr = val,
        }
        self.hold_interrupts = true;
    }

    /// One step of a division
    fn div1(&mut self, n: usize, m: usize) {
        let old_q = self.sr & SR_Q != 0;
        let flag_m = self.sr & SR_M != 0;
        let divisor = self.r[m];
        let top = self.r[n] >> 31 != 0;
        let dividend = self.r[n] << 1 | self.t();
        let (val, carry) = if old_q == flag_m {
            dividend.overflowing_sub(divisor)
        } else {
            dividend.overflowing_add(divisor)
        };
        self.r[n] = val;
        let q = top ^ carry ^ flag_m;
        self.sr = self.sr & !(SR_Q | SR_T) | (q as u32) << 8 | (q == flag_m) as u32;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    struct Ram(Vec<u8>, u8, u32);

    impl Sh2Bus for Ram {
        fn read8(&mut self, addr: u32) -> u8 {
            self.0[addr as usize & 0xFFFF]
        }
        fn read16(&mut self, addr: u32) -> u16 {
            u16::from_be_bytes([self.read8(addr), self.read8(addr + 1)])
        }
        fn read32(&mut self, addr: u32) -> u32 {
            (self.read16(addr) as u32) << 16 | self.read16(addr + 2) as u32
        }
        fn write8(&mut self, addr: u32, val: u8) {
            self.0[addr as usize & 0xFFFF] = val;
        }
        fn write16(&mut self, addr: u32, val: u16) {
            self.write8(addr, (val >> 8) as u8);
            self.write8(addr + 1, val as u8);
        }
        fn write32(&mut self, addr: u32, val: u32) {
            self.write16(addr, (val >> 16) as u16);
            self.write16(addr + 2, val as u16);
        }
        fn read_time(&self, _addr: u32, _bytes: u32) -> u32 {
            self.2
        }
        fn interrupt_level(&mut self, _is_slave: bool) -> u8 {
            self.1
        }
    }

    fn machine(program: &[u16]) -> (Sh2, Ram) {
        let mut ram = Ram(vec![0; 0x10000], 0, 0);
        ram.write32(0, 0x1000);
        ram.write32(4, 0x8000);
        for (i, &op) in program.iter().enumerate() {
            ram.write16(0x1000 + i as u32 * 2, op);
        }
        let mut cpu = Sh2::new(false);
        cpu.reset(&mut ram);
        (cpu, ram)
    }

    #[test]
    fn delay_slot_runs_before_the_target() {
        // BRA +2; MOV #1,R0; MOV #2,R0; MOV #3,R1
        let (mut cpu, mut ram) = machine(&[0xA001, 0xE001, 0xE002, 0xE103]);
        cpu.step(&mut ram);
        assert_eq!((cpu.r[0], cpu.pc), (1, 0x1006));
        cpu.step(&mut ram);
        assert_eq!((cpu.r[0], cpu.r[1]), (1, 3));
    }

    #[test]
    fn call_and_return() {
        // BSR +2; NOP; NOP; NOP; RTS; NOP
        let (mut cpu, mut ram) = machine(&[0xB002, 9, 9, 9, 0x000B, 9]);
        cpu.step(&mut ram);
        assert_eq!((cpu.pc, cpu.pr), (0x1008, 0x1004));
        cpu.step(&mut ram);
        assert_eq!(cpu.pc, 0x1004);
    }

    #[test]
    fn division_with_div1() {
        // DIV0U; then 32 times ROTCL R1, DIV1 R0,R2; ROTCL R1
        let mut program = vec![0x0019];
        for _ in 0..32 {
            program.extend([0x4124, 0x3204]);
        }
        program.push(0x4124);
        let (mut cpu, mut ram) = machine(&program);
        cpu.r[0] = 1234;
        cpu.r[1] = 0xDEAD_BEEF;
        cpu.r[2] = 0;
        for _ in 0..program.len() {
            cpu.step(&mut ram);
        }
        assert_eq!(cpu.r[1], 0xDEAD_BEEF / 1234);
    }

    /// Instructions that QEMU, which the rest was compared with, gets wrong
    #[test]
    fn flags_of_rotation_and_overflow() {
        let run = |op: u16, r1: u32, r2: u32| {
            let (mut cpu, mut ram) = machine(&[op]);
            cpu.r[1] = r1;
            cpu.r[2] = r2;
            cpu.step(&mut ram);
            assert_eq!(cpu.r[2], r2);
            (cpu.r[1], cpu.sr & SR_T)
        };
        assert_eq!(run(0x4104, 0x8000_0001, 0), (3, 1), "ROTL");
        assert_eq!(run(0x4105, 0x0000_0001, 0), (0x8000_0000, 1), "ROTR");
        assert_eq!(run(0x312F, 0x7FFF_FFFF, 1), (0x8000_0000, 1), "ADDV");
        assert_eq!(run(0x312F, 0xFFFF_FFFF, 1), (0, 0), "ADDV");
        assert_eq!(run(0x312B, 0x8000_0000, 1), (0x7FFF_FFFF, 1), "SUBV");
    }

    #[test]
    fn multiply_and_accumulate_words() {
        // MAC.W @R1+,@R2+
        let (mut cpu, mut ram) = machine(&[0x421F, 0x421F]);
        ram.write32(0x2000, 0xFFFE_7FFF);
        ram.write32(0x3000, 0x0003_7FFF);
        cpu.r[1] = 0x2000;
        cpu.r[2] = 0x3000;
        cpu.macl = 1;
        cpu.step(&mut ram);
        assert_eq!((cpu.mach, cpu.macl), (0xFFFF_FFFF, 0xFFFF_FFFB));
        cpu.sr |= SR_S;
        cpu.macl = 0x7FFF_0000;
        cpu.mach = 0;
        cpu.step(&mut ram);
        assert_eq!((cpu.mach, cpu.macl), (1, 0x7FFF_FFFF));
        assert_eq!((cpu.r[1], cpu.r[2]), (0x2004, 0x3004));
    }

    #[test]
    fn multiply_and_accumulate_saturates() {
        // MAC.L @R1+,@R2+
        let (mut cpu, mut ram) = machine(&[0x021F]);
        ram.write32(0x2000, 0x7FFF_FFFF);
        ram.write32(0x3000, 0x7FFF_FFFF);
        cpu.r[1] = 0x2000;
        cpu.r[2] = 0x3000;
        cpu.sr |= SR_S;
        cpu.step(&mut ram);
        assert_eq!((cpu.mach, cpu.macl), (0x7FFF, 0xFFFF_FFFF));
        assert_eq!((cpu.r[1], cpu.r[2]), (0x2004, 0x3004));
    }

    #[test]
    fn interrupt_and_return() {
        let (mut cpu, mut ram) = machine(&[9, 9]);
        ram.write32((64 + 3) * 4, 0x4000);
        ram.write16(0x4000, 0x002B); // RTE
        ram.write16(0x4002, 0x0009);
        cpu.set_sr(0x60);
        ram.1 = 6;
        cpu.step(&mut ram);
        assert_eq!(cpu.pc, 0x1002, "level 6 is masked");
        cpu.set_sr(0x50);
        cpu.accept_interrupt(&mut ram);
        assert_eq!((cpu.pc, cpu.sr, cpu.r[15]), (0x4000, 0x60, 0x7FF8));
        ram.1 = 0;
        cpu.step(&mut ram);
        assert_eq!((cpu.pc, cpu.sr, cpu.r[15]), (0x1002, 0x50, 0x8000));
    }

    #[test]
    fn sleep_ends_with_an_interrupt() {
        let (mut cpu, mut ram) = machine(&[0x001B]);
        ram.write32(vector::NMI * 4, 0x4000);
        ram.write32(0x4000, 0xAFFE_0009); // endless loop
        cpu.run(&mut ram, 1000);
        assert!(cpu.sleeping && cpu.cycles >= 1000);
        cpu.trigger_nmi();
        cpu.run(&mut ram, 1012);
        assert!(!cpu.sleeping);
        assert_eq!(ram.read32(cpu.r[15]), 0x1002);
    }

    #[test]
    fn divider_unit() {
        let (mut cpu, mut ram) = machine(&[]);
        cpu.store32(&mut ram, 0xFFFF_FF00, (-7i32) as u32);
        cpu.store32(&mut ram, 0xFFFF_FF04, 100);
        assert_eq!(cpu.load32(&mut ram, 0xFFFF_FF14) as i32, -14);
        assert_eq!(cpu.load32(&mut ram, 0xFFFF_FF10), 2);
        cpu.store32(&mut ram, 0xFFFF_FF00, 0);
        cpu.store32(&mut ram, 0xFFFF_FF04, 100);
        assert_eq!(cpu.load32(&mut ram, 0xFFFF_FF14), 0x7FFF_FFFF);
        assert_eq!(cpu.load32(&mut ram, 0xFFFF_FF08), 1);
    }

    #[test]
    fn dma_copies_and_interrupts() {
        let (mut cpu, mut ram) = machine(&[9]);
        ram.write32(0x2000, 0x1234_5678);
        ram.write32(0x2004, 0x9ABC_DEF0);
        ram.write32(0x50 * 4, 0x4000);
        cpu.store32(&mut ram, 0xFFFF_FF80, 0x2000);
        cpu.store32(&mut ram, 0xFFFF_FF84, 0x3000);
        cpu.store32(&mut ram, 0xFFFF_FF88, 2);
        cpu.store32(&mut ram, 0xFFFF_FFA0, 0x50);
        cpu.store16(&mut ram, 0xFFFF_FEE2, 0x0300);
        cpu.set_sr(0);
        // Long words, both addresses count up, auto request, interrupt
        cpu.store32(&mut ram, 0xFFFF_FF8C, 0x5A05);
        assert_eq!(ram.read32(0x3000), 0, "waits for the master enable");
        cpu.store32(&mut ram, 0xFFFF_FFB0, 1);
        assert_eq!(ram.read32(0x3000), 0x1234_5678);
        assert_eq!(ram.read32(0x3004), 0x9ABC_DEF0);
        assert_eq!(cpu.load32(&mut ram, 0xFFFF_FF8C) & 2, 2);
        cpu.step(&mut ram);
        assert_eq!(cpu.sr & SR_I, 0x30);
    }

    #[test]
    fn cache_saves_time() {
        let (mut cpu, mut ram) = machine(&[]);
        ram.2 = 10;
        let time = |cpu: &mut Sh2, ram: &mut Ram, addr: u32| {
            let start = cpu.cycles;
            cpu.load32(ram, addr);
            cpu.cycles - start
        };
        // Off, and then with a purge
        assert_eq!(time(&mut cpu, &mut ram, 0x100), 10);
        assert_eq!(time(&mut cpu, &mut ram, 0x100), 10);
        cpu.store8(&mut ram, 0xFFFF_FE92, 0x11);
        assert_eq!(time(&mut cpu, &mut ram, 0x100), 10);
        assert_eq!(time(&mut cpu, &mut ram, 0x10C), 0);
        assert_eq!(time(&mut cpu, &mut ram, 0x2000_0100), 10, "not cached");
        // The fifth line of a set takes the place of the oldest one
        for i in 1..4 {
            time(&mut cpu, &mut ram, 0x100 + i * 0x400);
        }
        assert_eq!(time(&mut cpu, &mut ram, 0x100), 0);
        assert_eq!(time(&mut cpu, &mut ram, 0x1100), 10);
        assert_eq!(time(&mut cpu, &mut ram, 0x100), 0);
        assert_eq!(time(&mut cpu, &mut ram, 0x500), 10);
        // Associative purge
        cpu.store32(&mut ram, 0x4000_0100, 0);
        assert_eq!(time(&mut cpu, &mut ram, 0x100), 10);
    }

    #[test]
    fn instructions_are_fetched_in_lines() {
        let (mut cpu, mut ram) = machine(&[9; 16]);
        ram.2 = 10;
        cpu.store8(&mut ram, 0xFFFF_FE92, 0x11);
        (0..8).for_each(|_| cpu.step(&mut ram));
        assert_eq!(cpu.cycles, 18);
        cpu.step(&mut ram);
        assert_eq!(cpu.cycles, 29);
    }

    #[test]
    fn free_running_timer() {
        let (mut cpu, mut ram) = machine(&[0xAFFE, 9]); // endless loop
        cpu.store8(&mut ram, 0xFFFF_FE17, 0x00);
        cpu.store8(&mut ram, 0xFFFF_FE14, 0x00);
        cpu.store8(&mut ram, 0xFFFF_FE15, 0x10);
        cpu.store8(&mut ram, 0xFFFF_FE11, 0x01);
        let start = cpu.cycles;
        // Reading the counter also takes time.
        cpu.run(&mut ram, start + 8 * 0x18 - PERIPHERAL_TIME);
        let count = cpu.load16(&mut ram, 0xFFFF_FE12);
        assert_eq!(count, 8, "starts again at the match");
        assert_eq!(cpu.load8(&mut ram, 0xFFFF_FE11), 0x09);
        cpu.trigger_input_capture();
        assert_eq!(cpu.load8(&mut ram, 0xFFFF_FE11), 0x89);
        cpu.store8(&mut ram, 0xFFFF_FE11, 0x01);
        assert_eq!(cpu.load8(&mut ram, 0xFFFF_FE11), 0x01);
    }

    #[test]
    fn undefined_instruction() {
        let (mut cpu, mut ram) = machine(&[0xFFFF]);
        ram.write32(4 * 4, 0x4000);
        cpu.step(&mut ram);
        assert_eq!(cpu.pc, 0x4000);
        assert_eq!(ram.read32(cpu.r[15]), 0x1000);
    }
}

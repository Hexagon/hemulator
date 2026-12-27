//! Commodore 1541 disk drive
//!
//! The drive is a computer of its own: a 6502 at 1 MHz with 2 KB of RAM, two
//! 6522 VIAs and 16 KB of ROM (not included). It runs its real software, so
//! fast loaders, copy protections and programs that run in the drive work.
//!
//! The computer advances the drive with [`Drive1541::run_until`] whenever it
//! uses the serial bus, and at least once in a while. The drive never gets
//! ahead of the computer, and changes of the lines carry their time, so both
//! see each other's signals in the right cycle.
//!
//! # Disk
//!
//! The recording on the [`Disk`] turns below the head, 200,000 cycles for a
//! revolution. As on the analog board the changes of the magnetic flux restart
//! a counter that is clocked at 16 MHz divided by 13 to 16, and the counter
//! decides where the bits are. Bits collect in a shift register; ten ones are
//! a SYNC, which aligns the bytes. Without any flux changes the amplifier
//! picks up noise.
//!
//! # References
//!
//! - Commodore, "Service Manual Model 1540/1541 Disk Drive"
//! - Immers/Neufeld, "Inside Commodore DOS" (1984)

use super::disk::{Disk, HALF_TRACKS};
use super::serial_bus::Lines;
use crate::cpu_6502::{writes_overflow, Cpu6502, Memory6502, Registers6502};
use crate::interrupts_6502::{InterruptBus, InterruptInputs};
use crate::mos_6522::Mos6522;
use crate::serde_state::blob;
use serde::{Deserialize, Deserializer, Serialize, Serializer};
use std::cell::RefCell;
use std::collections::VecDeque;

/// Clock of the drive in Hz
const CLOCK: u64 = 1_000_000;
const RAM_SIZE: usize = 0x800;
/// Size of the ROM: the upper 16 KB of the address space
pub const ROM_SIZE: usize = 0x4000;

/// Revolution in ticks of 1/65536 of the 16 MHz clock: 0.2 s
const REVOLUTION: u64 = 3_200_000 << 16;
/// Drive cycle in the same unit
const CYCLE: u32 = 16 << 16;

/// Time in 1/1000 of a cycle until a signal of the computer has reached the
/// drive and the answer has come back: the open collector lines rise slowly.
const LINE_DELAY: u64 = 900;

/// Half track that the head is on after switching on
const DIRECTORY: usize = 34;

/// Cycles that a disk needs to slide past the write protect sensor
const DISK_CHANGE: u32 = 400_000;

/// Counts of the bit counter without flux until noise appears
const NOISE_AFTER: u32 = 20;

/// The mechanism and the circuit that reads and writes
#[derive(Debug, Clone, Serialize, Deserialize)]
struct Mechanism {
    disk: Option<Disk>,
    /// Remaining cycles in which a disk moves in or out
    changing: u32,

    motor: bool,
    head: usize,
    /// 0 to 3, 3 is the fastest
    density: u8,
    writing: bool,

    /// Cell below the head, and time until the next one
    cell: usize,
    cell_left: u32,
    /// Length of a cell, and number of cells
    cell_time: u32,
    cells: usize,

    /// Time until the next step of the bit counter
    step_left: u32,
    bit_counter: u8,
    /// Steps since the last flux change
    quiet: u32,
    noise: u32,

    /// Last ten bits
    shift: u16,
    bits: u8,
    /// Byte that the VIA sees
    data: u8,
    /// Bits to write
    output: u8,
    sync: bool,
}

impl Mechanism {
    fn new() -> Self {
        let mut mechanism = Self {
            disk: None,
            changing: 0,
            motor: false,
            head: DIRECTORY,
            density: 0,
            writing: false,
            cell: 0,
            cell_left: 0,
            cell_time: 0,
            cells: 0,
            step_left: CYCLE,
            bit_counter: 0,
            quiet: 0,
            noise: 0x1541_0001,
            shift: 0,
            bits: 0,
            data: 0,
            output: 0,
            sync: false,
        };
        mechanism.select_track();
        mechanism
    }

    /// Time of a step of the bit counter
    #[inline]
    fn step_time(&self) -> u32 {
        (16 - self.density as u32) << 16
    }

    /// The head is over another track, or the track has changed: find the cell
    /// at the same angle.
    fn select_track(&mut self) {
        let recorded = self.disk.as_ref().map_or(0, |d| d.cells(self.head));
        // Without a recording the cells only keep the time
        let cells = if recorded > 0 { recorded } else { 50_000 };
        if let Some(cell) = (self.cell * cells).checked_div(self.cells) {
            self.cell = cell.min(cells - 1);
        }
        self.cells = cells;
        self.cell_time = (REVOLUTION / cells as u64) as u32;
        self.cell_left = self.cell_left.min(self.cell_time);
        if self.cell_left == 0 {
            self.cell_left = self.cell_time;
        }
    }

    /// Move the head with the two phases of the stepper motor.
    fn step(&mut self, phase: u8) {
        match phase.wrapping_sub(self.head as u8) & 3 {
            1 if self.head + 1 < HALF_TRACKS => self.head += 1,
            3 if self.head > 0 => self.head -= 1,
            _ => return,
        }
        self.select_track();
    }

    /// One drive cycle. Returns whether a byte is complete.
    #[inline]
    fn cycle(&mut self) -> bool {
        if self.changing > 0 {
            self.changing -= 1;
        }
        if !self.motor {
            return false;
        }
        let mut byte_ready = false;
        let mut left = CYCLE;
        loop {
            let next = self.step_left.min(self.cell_left);
            if next > left {
                self.step_left -= left;
                self.cell_left -= left;
                return byte_ready;
            }
            left -= next;
            self.step_left -= next;
            self.cell_left -= next;
            if self.cell_left == 0 {
                self.next_cell();
            }
            if self.step_left == 0 {
                self.step_left = self.step_time();
                self.bit_counter = (self.bit_counter + 1) & 0x0F;
                self.quiet += 1;
                if self.quiet > NOISE_AFTER && !self.writing {
                    self.add_noise();
                }
                if self.bit_counter & 3 == 2 {
                    byte_ready |= self.shift_bit(self.bit_counter == 2);
                }
            }
        }
    }

    fn next_cell(&mut self) {
        self.cell_left = self.cell_time;
        self.cell += 1;
        if self.cell >= self.cells {
            self.cell = 0;
        }
        let flux = match &self.disk {
            Some(disk) if disk.cells(self.head) > 0 => disk.cell(self.head, self.cell),
            _ => false,
        };
        if flux && !self.writing {
            self.quiet = 0;
            self.flux();
        }
    }

    fn flux(&mut self) {
        self.bit_counter = 0;
        self.step_left = self.step_time();
    }

    /// The amplifier's gain rises without a signal, until it sees noise.
    fn add_noise(&mut self) {
        self.noise ^= self.noise << 13;
        self.noise ^= self.noise >> 17;
        self.noise ^= self.noise << 5;
        if self.noise & 7 == 0 {
            self.flux();
        }
    }

    fn shift_bit(&mut self, bit: bool) -> bool {
        if self.writing {
            self.write_cell(self.output & 0x80 != 0);
            self.output <<= 1;
        }
        self.shift = (self.shift << 1 | bit as u16) & 0x3FF;
        self.sync = self.shift == 0x3FF && !self.writing;
        if self.sync {
            self.bits = 0;
            return false;
        }
        self.bits += 1;
        if self.bits < 8 {
            return false;
        }
        self.bits = 0;
        self.data = self.shift as u8;
        true
    }

    /// Write a bit into the next cell. The turning of the disk follows the
    /// writer's clock, so that no cell is left out.
    fn write_cell(&mut self, flux: bool) {
        let time = self.step_time() * 4;
        let Some(disk) = &mut self.disk else {
            return;
        };
        if disk.is_write_protected() {
            return;
        }
        if !(disk.cells(self.head) > 0 && self.cell_time.abs_diff(time) < time / 50) {
            // Another density than before
            let cells = (REVOLUTION / time as u64) as usize & !7;
            disk.resize_track(self.head, cells);
            self.select_track();
        }
        self.cell += 1;
        if self.cell >= self.cells {
            self.cell = 0;
        }
        // The next bit follows after as long as this one
        self.cell_left = self.cell_time + self.cell_time / 2;
        if let Some(disk) = &mut self.disk {
            disk.set_cell(self.head, self.cell, flux);
        }
    }

    /// The write protect sensor: dark while a disk moves past it, or if the
    /// notch is covered
    fn is_dark(&self) -> bool {
        match &self.disk {
            _ if self.changing > DISK_CHANGE / 2 => true,
            _ if self.changing > 0 => false,
            Some(disk) => disk.is_write_protected(),
            None => false,
        }
    }
}

/// Everything in the drive but the CPU
#[derive(Debug, Clone, Serialize, Deserialize)]
struct Board {
    #[serde(with = "blob")]
    ram: Vec<u8>,
    #[serde(skip)]
    rom: Vec<u8>,
    /// Serial bus
    via1: Mos6522,
    /// Mechanism
    via2: Mos6522,
    mechanism: Mechanism,

    /// Device number minus 8
    device: u8,
    /// Levels that the other devices let the bus lines have, and their coming
    /// changes
    bus: Lines,
    changes: VecDeque<(u64, Lines)>,

    /// Last value on the data bus
    data_bus: u8,
    /// Edge at the SO pin, which sets the CPU's V flag
    overflow: bool,
    interrupts: InterruptInputs,
    cycles: u64,
}

impl Board {
    fn new(rom: Vec<u8>, device: u8) -> Self {
        let mut board = Self {
            ram: vec![0; RAM_SIZE],
            rom,
            via1: Mos6522::new(),
            via2: Mos6522::new(),
            mechanism: Mechanism::new(),
            device,
            bus: Lines::RELEASED,
            changes: VecDeque::new(),
            data_bus: 0,
            overflow: false,
            interrupts: InterruptInputs::default(),
            cycles: 0,
        };
        board.update_bus();
        board
    }

    fn reset(&mut self) {
        self.via1.reset();
        self.via2.reset();
        self.overflow = false;
        self.interrupts = InterruptInputs::default();
        self.update_mechanism();
        self.update_bus();
    }

    /// What the drive lets the bus lines be, if the others hold ATN at this
    /// level. A gate answers ATN without the CPU.
    #[inline]
    fn output(&self, attention: bool) -> Lines {
        let out = self.via1.port_b();
        let acknowledge = out & 0x10 != 0;
        Lines {
            attention: true,
            clock: out & 0x08 == 0,
            data: out & 0x02 == 0 && acknowledge != attention,
        }
    }

    /// Connect the lines to VIA 1. The inputs are inverted.
    fn update_bus(&mut self) {
        let lines = self.bus.and(self.output(self.bus.attention));
        self.via1.set_port_b(
            (!lines.data) as u8
                | ((!lines.clock) as u8) << 2
                | ((!lines.attention) as u8) << 7
                | self.device << 5
                | 0x1A,
        );
        self.via1.set_ca1(!lines.attention);
    }

    /// Take over the outputs of VIA 2.
    fn update_mechanism(&mut self) {
        let out = self.via2.port_b();
        let mechanism = &mut self.mechanism;
        mechanism.motor = out & 0x04 != 0;
        mechanism.density = out >> 5 & 3;
        if mechanism.motor {
            mechanism.step(out & 3);
        }
        mechanism.writing = !self.via2.cb2();
    }

    /// One clock cycle, before the CPU's access
    #[inline]
    fn cycle(&mut self) {
        self.cycles += 1;
        while let Some(&(time, lines)) = self.changes.front() {
            if time > self.cycles {
                break;
            }
            self.changes.pop_front();
            self.bus = lines;
            self.update_bus();
        }
        self.via1.tick();
        self.via2.tick();
        if self.mechanism.cycle() {
            if self.via2.ca2() {
                self.overflow = true;
                self.via2.set_port_a(self.mechanism.data);
                self.via2.set_ca1(false);
                self.via2.set_ca1(true);
            }
            self.mechanism.output = self.via2.port_a();
        }
        let irq = self.via1.irq_line() || self.via2.irq_line();
        self.interrupts.cycle(false, irq);
    }

    /// Only some address lines are decoded.
    #[inline]
    fn peek(&self, addr: u16) -> u8 {
        if addr & 0x8000 != 0 {
            return self.rom[addr as usize & (ROM_SIZE - 1)];
        }
        match addr & 0x1C00 {
            0x0000 | 0x0400 => self.ram[addr as usize & (RAM_SIZE - 1)],
            0x1800 => self.via1.peek(addr as u8),
            0x1C00 => self.via2.peek(addr as u8),
            _ => self.data_bus,
        }
    }

    #[inline]
    fn read(&mut self, addr: u16) -> u8 {
        self.cycle();
        self.data_bus = match addr & 0x9C00 {
            0x1800 => self.via1.read(addr as u8),
            0x1C00 => {
                if addr & 0x0F == 0 {
                    let sync = self.mechanism.sync && self.mechanism.motor;
                    let dark = self.mechanism.is_dark();
                    self.via2
                        .set_port_b(0x6F | (!dark as u8) << 4 | (!sync as u8) << 7);
                }
                let val = self.via2.read(addr as u8);
                if addr & 0x0F == 1 {
                    self.update_mechanism();
                }
                val
            }
            _ => self.peek(addr),
        };
        self.data_bus
    }

    #[inline]
    fn write(&mut self, addr: u16, val: u8) {
        self.cycle();
        self.data_bus = val;
        if addr & 0x8000 != 0 {
            return;
        }
        match addr & 0x1C00 {
            0x0000 | 0x0400 => self.ram[addr as usize & (RAM_SIZE - 1)] = val,
            0x1800 => {
                self.via1.write(addr as u8, val);
                self.update_bus();
            }
            0x1C00 => {
                self.via2.write(addr as u8, val);
                self.update_mechanism();
            }
            _ => {}
        }
    }
}

/// The CPU's view of the drive
#[derive(Debug)]
struct DriveBus(RefCell<Board>);

impl Memory6502 for DriveBus {
    const DUMMY_READS: bool = true;
    const DUMMY_WRITES: bool = true;
    const CYCLE_EXACT: bool = true;
    const DECIMAL_MODE: bool = true;
    const JAM: bool = true;

    #[inline]
    fn read(&self, addr: u16) -> u8 {
        let mut board = self.0.borrow_mut();
        let addr = if addr >= 0xFFFE {
            board.interrupts.vector_address(addr)
        } else {
            addr
        };
        board.read(addr)
    }

    #[inline]
    fn write(&mut self, addr: u16, val: u8) {
        self.0.get_mut().write(addr, val);
    }

    #[inline]
    fn take_overflow_edge(&self) -> bool {
        std::mem::take(&mut self.0.borrow_mut().overflow)
    }

    #[inline]
    fn peek(&self, addr: u16) -> u8 {
        self.0.borrow().peek(addr)
    }
}

impl InterruptBus for DriveBus {
    fn interrupt_inputs(&mut self) -> &mut InterruptInputs {
        &mut self.0.get_mut().interrupts
    }
}

/// Commodore 1541 disk drive on the serial bus
#[derive(Debug)]
pub struct Drive1541 {
    cpu: Cpu6502<DriveBus>,
    /// Clock of the computer in Hz
    host_clock: u32,
    /// Computer's time at the last update, and what is left of its conversion
    host_time: u64,
    fraction: u64,
    /// The same moment in drive cycles
    time: u64,
}

impl Drive1541 {
    /// A drive with its ROM ($C000-$FFFF), connected to a computer that counts
    /// its time in cycles of `host_clock` Hz. The device number is 8 to 11.
    pub fn new(rom: &[u8; ROM_SIZE], device: u8, host_clock: u32) -> Self {
        Self::with_board(Board::new(rom.to_vec(), device & 3), host_clock)
    }

    /// A new drive with the ROM and the device number of this one, and no disk
    pub fn another(&self, host_clock: u32) -> Self {
        let board = self.cpu.memory.0.borrow();
        Self::with_board(Board::new(board.rom.clone(), board.device), host_clock)
    }

    fn with_board(board: Board, host_clock: u32) -> Self {
        let mut drive = Self {
            cpu: Cpu6502::new(DriveBus(RefCell::new(board))),
            host_clock,
            host_time: 0,
            fraction: 0,
            time: 0,
        };
        drive.reset(0);
        drive
    }

    /// Connect the drive to a computer with another clock.
    pub fn set_host_clock(&mut self, host_clock: u32) {
        self.host_clock = host_clock;
    }

    fn board(&mut self) -> &mut Board {
        self.cpu.memory.0.get_mut()
    }

    /// The reset line of the bus, at a time of the computer
    pub fn reset(&mut self, host_time: u64) {
        self.host_time = host_time;
        self.fraction = 0;
        let time = self.time;
        let board = self.board();
        board.cycles = time;
        board.changes.clear();
        board.bus = Lines::RELEASED;
        board.reset();
        self.cpu.reset();
    }

    /// Let the drive catch up with the computer.
    #[inline]
    pub fn run_until(&mut self, host_time: u64) {
        let elapsed = host_time.saturating_sub(self.host_time);
        if elapsed == 0 {
            return;
        }
        self.host_time = host_time;
        let scaled = elapsed * CLOCK + self.fraction;
        self.time += scaled / self.host_clock as u64;
        self.fraction = scaled % self.host_clock as u64;
        while self.cpu.memory.0.get_mut().cycles + self.cpu.next_instruction_cycles() as u64
            <= self.time
        {
            let op = self.cpu.memory.peek(self.cpu.pc);
            self.cpu.step_with_interrupts();
            if self.cpu.memory.take_overflow_edge() && !writes_overflow(op) {
                self.cpu.status |= 0x40;
            }
        }
    }

    /// The other devices have changed the bus lines at the time of the last
    /// [`Drive1541::run_until`].
    #[inline]
    pub fn set_bus(&mut self, lines: Lines) {
        let seen = self.fraction * 1000 / self.host_clock as u64 + LINE_DELAY;
        let time = self.time + seen / 1000;
        let board = self.board();
        let last = board.changes.back().map_or(board.bus, |c| c.1);
        if last != lines {
            // It is seen from the next cycle on
            board.changes.push_back((time + 1, lines));
        }
    }

    /// Levels that the drive lets the bus lines have now
    #[inline]
    pub fn output(&mut self) -> Lines {
        let board = self.board();
        let attention = board.changes.back().map_or(board.bus, |c| c.1).attention;
        board.output(attention)
    }

    /// Insert a disk. One that is in the drive is replaced.
    pub fn insert(&mut self, disk: Disk) {
        let mechanism = &mut self.board().mechanism;
        mechanism.disk = Some(disk);
        mechanism.changing = DISK_CHANGE;
        mechanism.select_track();
    }

    pub fn eject(&mut self) -> Option<Disk> {
        let mechanism = &mut self.board().mechanism;
        let disk = mechanism.disk.take();
        if disk.is_some() {
            mechanism.changing = DISK_CHANGE;
            mechanism.select_track();
        }
        disk
    }

    pub fn disk(&mut self) -> Option<&mut Disk> {
        self.board().mechanism.disk.as_mut()
    }

    pub fn has_disk(&self) -> bool {
        self.cpu.memory.0.borrow().mechanism.disk.is_some()
    }

    /// The image file of the disk, if something was written since it was last saved
    pub fn modified_disk(&self) -> Option<Vec<u8>> {
        let board = self.cpu.memory.0.borrow();
        let disk = board.mechanism.disk.as_ref()?;
        disk.is_modified().then(|| disk.to_bytes())
    }

    /// The red light, which is on while a file is open and blinks after errors
    pub fn led(&self) -> bool {
        self.cpu.memory.0.borrow().via2.port_b() & 0x08 != 0
    }

    pub fn is_motor_on(&self) -> bool {
        self.cpu.memory.0.borrow().mechanism.motor
    }

    /// Track below the head, in halves from 1.0
    pub fn track(&self) -> f32 {
        self.cpu.memory.0.borrow().mechanism.head as f32 / 2.0 + 1.0
    }

    /// Take over what save states leave out.
    pub fn restore_rom(&mut self, old: &mut Self) {
        let rom = std::mem::take(&mut old.board().rom);
        self.board().rom = rom;
    }

    pub fn registers(&self) -> Registers6502 {
        self.cpu.registers()
    }

    /// Read the drive's memory without side effects, for debuggers.
    pub fn peek(&self, addr: u16) -> u8 {
        self.cpu.memory.peek(addr)
    }
}

/// Save state, without the ROM
#[derive(Serialize, Deserialize)]
struct State<B> {
    registers: Registers6502,
    board: B,
    host_clock: u32,
    host_time: u64,
    fraction: u64,
    time: u64,
}

impl Serialize for Drive1541 {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        State {
            registers: self.cpu.registers(),
            board: &*self.cpu.memory.0.borrow(),
            host_clock: self.host_clock,
            host_time: self.host_time,
            fraction: self.fraction,
            time: self.time,
        }
        .serialize(serializer)
    }
}

impl<'de> Deserialize<'de> for Drive1541 {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let mut state = State::<Board>::deserialize(deserializer)?;
        state.board.rom = vec![0; ROM_SIZE];
        let mut cpu = Cpu6502::new(DriveBus(RefCell::new(state.board)));
        cpu.set_registers(state.registers);
        Ok(Self {
            cpu,
            host_clock: state.host_clock.max(1),
            host_time: state.host_time,
            fraction: state.fraction,
            time: state.time,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Fast loaders count on missing a byte that is complete during an ADC or
    /// the like, as the instruction writes the V flag afterwards.
    #[test]
    fn instructions_that_write_v_hide_the_byte_ready_signal() {
        const PROGRAM: &[u8] = &[
            0xD8, // CLD
            0xA9, 0x04, // LDA #$04
            0x8D, 0x02, 0x1C, // STA $1C02
            0x8D, 0x00, 0x1C, // STA $1C00: motor on
            0xA2, 0x00, // LDX #0
            0xA9, 0x00, // LDA #0
            0x18, // CLC
            0x63, 0x10, // loop: RRA ($10,X)
            0x70, 0x03, // BVS +3
            0x4C, 0x0E, 0xC0, // JMP loop
            0xA4, 0x11, // LDY $11
            0xEA, 0xEA, // NOP, NOP: one round more, which keeps the phase
            0xE6, 0x20, // INC $20
            0xD0, 0xF1, // BNE loop
            0xE6, 0x21, // INC $21
            0x4C, 0x0E, 0xC0, // JMP loop
        ];
        const CYCLES: u64 = 1_000_000;

        let mut rom = [0; ROM_SIZE];
        rom[..PROGRAM.len()].copy_from_slice(PROGRAM);
        rom[0x3FFC..0x3FFE].copy_from_slice(&[0x00, 0xC0]);
        let mut drive = Drive1541::new(&rom, 8, CLOCK as u32);
        drive.run_until(CYCLES);
        let seen = u16::from_le_bytes([drive.peek(0x20), drive.peek(0x21)]) as u64;
        // A byte takes 32 cycles here. The loop has 13, eight of them in RRA,
        // and those in JMP are too early as well.
        let bytes = CYCLES / 32;
        let share = seen * 100 / bytes;
        assert!((5..=40).contains(&share), "{share}% of the bytes seen");
    }
}

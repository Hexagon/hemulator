//! The Harmony and Melody cartridges, which DPC+ and CDF games are made for.
//!
//! These cartridges have no logic but an ARM microcontroller (NXP LPC2103, or
//! LPC213x with more memory). Its firmware, the driver at the start of the
//! image, watches the console's address bus and answers in time. The driver's
//! functions are emulated in [`dpc_plus`](super::dpc_plus) and
//! [`cdf`](super::cdf); the game's own ARM code, which the 6507 calls, runs on
//! an emulated ARM7TDMI here.
//!
//! While the ARM code runs, the driver feeds the 6507 with NOPs. Here the code
//! takes no time for the 6507: games wait for a timer afterwards, as the
//! duration varies.
//!
//! TODO: count the time of the ARM code. Games that take longer than a frame
//! allows run too well.
//!
//! # Memory map
//!
//! | Address     | Contents                                |
//! |-------------|-----------------------------------------|
//! | `$00000000` | Flash memory: the cartridge image       |
//! | `$40000000` | RAM: driver, display data, C variables  |
//! | `$E0004000` | Timer 0                                 |
//! | `$E0008000` | Timer 1                                 |
//!
//! # References
//!
//! - NXP UM10161, "LPC2101/02/03 User manual"

use emu_core::cpu_arm7tdmi::{Arm7Tdmi, MemoryArm7};
use serde::{Deserialize, Serialize};

const CPU_CLOCK: u64 = 1_193_182;
const ARM_CLOCK: u64 = 70_000_000;

/// Address of the RAM
pub const RAM_BASE: u32 = 0x4000_0000;
const TIMERS: [u32; 2] = [0xE000_4000, 0xE000_8000];
const TIMER_CONTROL: u32 = 4;
const TIMER_COUNTER: u32 = 8;

/// CPSR: system mode with interrupts off, Thumb state
const THUMB_STATE: u32 = 0xFF;

/// Calls take less than a frame, which is about a million instructions. A
/// program that crashed is stopped here.
const MAX_INSTRUCTIONS: u32 = 2_000_000;

/// Read a little endian word; 0 outside of the memory
pub fn word(memory: &[u8], offset: usize) -> u32 {
    memory
        .get(offset..offset + 4)
        .map_or(0, |b| u32::from_le_bytes([b[0], b[1], b[2], b[3]]))
}

pub fn set_word(memory: &mut [u8], offset: usize, val: u32) {
    if let Some(bytes) = memory.get_mut(offset..offset + 4) {
        bytes.copy_from_slice(&val.to_le_bytes());
    }
}

/// Clock of the music voices: 20 kHz
#[derive(Debug, Clone, Copy, Default, Serialize, Deserialize)]
pub struct Oscillator(u32);

impl Oscillator {
    const FREQUENCY: u32 = 20_000;

    /// One CPU cycle. Returns `true` when the oscillator ticks.
    #[inline]
    pub fn tick(&mut self) -> bool {
        self.0 += Self::FREQUENCY;
        let ticked = self.0 >= CPU_CLOCK as u32;
        if ticked {
            self.0 -= CPU_CLOCK as u32;
        }
        ticked
    }
}

/// A timer of the microcontroller, counting ARM clocks
#[derive(Debug, Clone, Copy, Default, Serialize, Deserialize)]
struct Timer {
    running: bool,
    /// Count while stopped; while running, the clock at which it was 0
    base: u32,
}

impl Timer {
    fn count(&self, now: u32) -> u32 {
        if self.running {
            now.wrapping_sub(self.base)
        } else {
            self.base
        }
    }

    fn set(&mut self, running: bool, count: u32, now: u32) {
        self.running = running;
        self.base = if running {
            now.wrapping_sub(count)
        } else {
            count
        };
    }
}

/// The ARM's view of the cartridge during a call
struct Bus<'a> {
    rom: &'a [u8],
    ram: &'a mut [u8],
    timers: &'a mut [Timer; 2],
    now: u32,
}

impl Bus<'_> {
    fn read<const N: usize>(&self, addr: u32) -> Option<[u8; N]> {
        let addr = addr & !(N as u32 - 1);
        let (memory, start) = match addr >> 28 {
            0 => (self.rom, addr as usize),
            4 => (&*self.ram, (addr - RAM_BASE) as usize),
            _ => return None,
        };
        memory.get(start..start + N)?.try_into().ok()
    }

    fn write<const N: usize>(&mut self, addr: u32, bytes: [u8; N]) {
        let addr = addr & !(N as u32 - 1);
        if addr >> 28 == 4 {
            let start = (addr - RAM_BASE) as usize;
            if let Some(memory) = self.ram.get_mut(start..start + N) {
                memory.copy_from_slice(&bytes);
            }
        }
    }

    fn timer(addr: u32) -> Option<(usize, u32)> {
        let n = TIMERS.iter().position(|&base| base == addr & !0xFF)?;
        Some((n, addr & 0xFF))
    }
}

impl MemoryArm7 for Bus<'_> {
    const GBA_BIOS_CALLS: bool = false;

    fn read_byte(&self, addr: u32) -> u8 {
        self.read::<1>(addr).map_or(0, |b| b[0])
    }

    fn read_halfword(&self, addr: u32) -> u16 {
        self.read(addr).map_or(0, u16::from_le_bytes)
    }

    fn read_word(&self, addr: u32) -> u32 {
        match Self::timer(addr) {
            Some((n, TIMER_CONTROL)) => self.timers[n].running as u32,
            Some((n, TIMER_COUNTER)) => self.timers[n].count(self.now),
            _ => self.read(addr).map_or(0, u32::from_le_bytes),
        }
    }

    fn write_byte(&mut self, addr: u32, val: u8) {
        self.write(addr, [val]);
    }

    fn write_halfword(&mut self, addr: u32, val: u16) {
        self.write(addr, val.to_le_bytes());
    }

    fn write_word(&mut self, addr: u32, val: u32) {
        let now = self.now;
        match Self::timer(addr) {
            Some((n, TIMER_CONTROL)) => {
                // Bit 1 holds the counter at 0
                let count = if val & 2 != 0 {
                    0
                } else {
                    self.timers[n].count(now)
                };
                self.timers[n].set(val & 1 != 0, count, now);
            }
            Some((n, TIMER_COUNTER)) => {
                let running = self.timers[n].running;
                self.timers[n].set(running, val, now);
            }
            _ => self.write(addr, val.to_le_bytes()),
        }
    }
}

/// Where the driver starts the game's ARM code
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct Entry {
    /// First instruction, in Thumb code
    pub start: u32,
    pub stack: u32,
    /// ARM code in the driver to return to
    pub link: u32,
}

/// The microcontroller. The CPU keeps nothing between calls.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct Microcontroller {
    timers: [Timer; 2],
    /// ARM clocks until the last call, and 6507 cycles since
    clock: u32,
    cycles: u64,
}

impl Microcontroller {
    /// One cycle of the 6507
    #[inline]
    pub fn tick(&mut self) {
        self.cycles += 1;
    }

    /// Call the game's code. It is Thumb code, and the driver is ARM code, so
    /// the end is where the state changes, unless that is a call of a function
    /// in the driver. `driver` gets the address of the instruction that left
    /// the Thumb code and the registers, and tells whether it was one.
    pub fn call(
        &mut self,
        rom: &[u8],
        ram: &mut [u8],
        entry: Entry,
        mut driver: impl FnMut(u32, &mut [u32; 16]) -> bool,
    ) {
        let elapsed = std::mem::take(&mut self.cycles) * ARM_CLOCK / CPU_CLOCK;
        let start = self.clock.wrapping_add(elapsed as u32);
        let mut cpu = Arm7Tdmi::new(Bus {
            rom,
            ram,
            timers: &mut self.timers,
            now: start,
        });
        cpu.cpsr = THUMB_STATE;
        cpu.gpr[13] = entry.stack;
        cpu.gpr[14] = entry.link;
        cpu.gpr[15] = entry.start & !1;
        for _ in 0..MAX_INSTRUCTIONS {
            let pc = cpu.pc();
            cpu.step();
            cpu.memory.now = start.wrapping_add(cpu.cycles as u32);
            if !cpu.is_thumb() {
                if !driver(pc, &mut cpu.gpr) {
                    break;
                }
                cpu.gpr[15] = cpu.gpr[14] & !1;
                cpu.cpsr = cpu.cpsr & 0xF000_0000 | THUMB_STATE;
            }
        }
        self.clock = cpu.memory.now;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const ENTRY: Entry = Entry {
        start: 0x100,
        stack: RAM_BASE + 0x1FFC,
        link: 0x80,
    };

    fn rom(code: &[u16]) -> Vec<u8> {
        let mut rom = vec![0; 0x100];
        rom.extend(code.iter().flat_map(|op| op.to_le_bytes()));
        rom.resize(0x200, 0);
        rom
    }

    #[test]
    fn code_runs_until_it_returns_to_the_driver() {
        // MOV r0,#1; LSL r0,#30; MOV r1,#0x5A; STRB r1,[r0,#3]; BX lr
        let rom = rom(&[0x2001, 0x0780, 0x215A, 0x70C1, 0x4770]);
        let mut ram = vec![0; 0x2000];
        Microcontroller::default().call(&rom, &mut ram, ENTRY, |pc, _| {
            assert_eq!(pc, 0x108);
            false
        });
        assert_eq!(ram[..5], [0, 0, 0, 0x5A, 0]);
    }

    #[test]
    fn driver_functions_return_to_the_caller() {
        // MOV r4,#0; BL $10A; STRB r2,[sp...]: here to RAM through r0; BX r5
        let rom = rom(&[
            0x2001, 0x0780, // r0 = RAM
            0x467D, // MOV r5,pc
            0x4676, // MOV r6,lr
            0x2207, // MOV r2,#7
            0xF000, 0xF802, // BL $112
            0x7002, // STRB r2,[r0]
            0x4730, // BX r6
            0x2440, // $112: MOV r4,#$40
            0x4720, // BX r4
        ]);
        let mut ram = vec![0; 0x2000];
        let mut calls = Vec::new();
        Microcontroller::default().call(&rom, &mut ram, ENTRY, |pc, registers| {
            calls.push(pc);
            registers[2] *= 2;
            pc == 0x114
        });
        assert_eq!(calls, [0x114, 0x110]);
        assert_eq!(ram[0], 14);
    }

    #[test]
    fn timers_run_between_calls() {
        let mut timers = [Timer::default(); 2];
        let mut bus = Bus {
            rom: &[],
            ram: &mut [],
            timers: &mut timers,
            now: 1000,
        };
        bus.write_word(0xE000_8008, 5);
        bus.write_word(0xE000_8004, 1);
        bus.now += 100;
        assert_eq!(bus.read_word(0xE000_8008), 105);
        bus.write_word(0xE000_8004, 0);
        bus.now += 100;
        assert_eq!(bus.read_word(0xE000_8008), 105);
        assert_eq!(bus.read_word(0xE000_4008), 0);
    }

    #[test]
    fn endless_loops_are_stopped() {
        let rom = rom(&[0xE7FE]);
        Microcontroller::default().call(&rom, &mut [], ENTRY, |_, _| false);
    }
}

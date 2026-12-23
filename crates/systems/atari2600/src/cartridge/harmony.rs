//! The Harmony and Melody cartridges, which DPC+ and CDF games are made for.
//!
//! These cartridges have no logic but an ARM microcontroller (NXP LPC2103, or
//! LPC213x with more memory). Its firmware, the driver at the start of the
//! image, watches the console's address bus and answers in time. The driver's
//! functions are emulated in [`dpc_plus`](super::dpc_plus) and
//! [`cdf`](super::cdf); the game's own ARM code, which the 6507 calls, runs on
//! an emulated ARM7TDMI here.
//!
//! # Time
//!
//! While the ARM code runs, the driver feeds the 6507 with NOPs, and at the
//! end with a JMP to where it was. The ARM's cycles are counted with the wait
//! states of the [flash memory](super::flash). The code runs at once, and then
//! the 6507 stands still for as long as it took. A game that takes too long
//! gets more scanlines, as on the console.
//!
//! A call can leave the driver's sound interrupt on. It then puts an
//! `LDA #volume`, `STA AUDV0` between the NOPs 20,000 times per second, which
//! costs the ARM code about 15% of its time.
//!
//! The length of the driver's own code was counted in its disassembly.
//!
//! # Memory map
//!
//! | Address     | Contents                                |
//! |-------------|-----------------------------------------|
//! | `$00000000` | Flash memory: the cartridge image       |
//! | `$40000000` | RAM: driver, display data, C variables  |
//! | `$E0004000` | Timer 0                                 |
//! | `$E0008000` | Timer 1                                 |
//! | `$E01FC000` | Accelerator of the flash memory         |
//!
//! # References
//!
//! - NXP UM10161, "LPC2101/02/03 User manual"

use super::flash::Flash;
use emu_core::cpu_arm7tdmi::{Access, Arm7Tdmi, MemoryArm7};
use serde::{Deserialize, Serialize};

/// All drivers set the clock multiplier for this frequency.
const ARM_CLOCK: u32 = 70_000_000;

/// ARM clocks of the driver for a call: 100 for its instructions, and one
/// 6507 cycle as it waits for the middle of a NOP to send the JMP
const CALL_OVERHEAD: u32 = 160;
/// ARM clocks after the bytes for the sound were sent
const SOUND_OVERHEAD: u32 = 20;
/// 6507 cycles from the interrupt until these bytes can be sent
const SOUND_LATENCY: u8 = 3;
/// 6507 cycles of `LDA #volume`, `STA AUDV0`, and of a JMP
const SOUND_CYCLES: u8 = 5;
const JMP_CYCLES: u8 = 3;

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
    pub fn tick(&mut self, cpu_clock: u32) -> bool {
        self.0 += Self::FREQUENCY;
        let ticked = self.0 >= cpu_clock;
        if ticked {
            self.0 -= cpu_clock;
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
    flash: &'a mut Flash,
    /// Clock at the start of the call, and now
    start: u32,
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

    fn wait_states(&mut self, addr: u32, access: Access, now: u64) -> u32 {
        self.now = self.start.wrapping_add(now as u32);
        if addr >> 28 == 0 {
            self.flash.wait_states(addr, access, now)
        } else {
            0
        }
    }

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
        self.flash.write_register(addr, val);
        self.write(addr, [val]);
    }

    fn write_halfword(&mut self, addr: u32, val: u16) {
        self.flash.write_register(addr, val as u8);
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
            _ => {
                self.flash.write_register(addr, val as u8);
                self.write(addr, val.to_le_bytes());
            }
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

/// What the driver feeds the 6507 with during a call
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
enum Feed {
    /// NOPs; `true` in the second cycle
    Nop(bool),
    /// Instructions for the sound, and the cycles left
    Sound(u8),
    /// The JMP back
    Jmp(u8),
}

/// A call that the 6507 waits for
#[derive(Debug, Clone, Serialize, Deserialize)]
struct Call {
    /// ARM clocks left
    clocks: u32,
    feed: Feed,
    /// The sound interrupt is on
    sound: bool,
    /// Cycles since a sound interrupt that waits for the end of a NOP
    interrupt: Option<u8>,
    /// Ticks of the oscillator without an interrupt
    missed: u8,
}

/// What happens in the cartridge in a cycle of the 6507
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Tick {
    /// Steps that the music voices take
    pub steps: u8,
    /// The 6507 is made to write the sound's amplitude to AUDV0
    pub writes_volume: bool,
}

/// The microcontroller. The CPU keeps nothing between calls.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct Microcontroller {
    timers: [Timer; 2],
    oscillator: Oscillator,
    flash: Flash,
    /// ARM clocks, and the remainder of the division by the 6507's clock
    clock: u32,
    fraction: u32,
    call: Option<Call>,
}

impl Microcontroller {
    /// One cycle of the 6507, which runs at `cpu_clock` Hz
    #[inline]
    pub fn tick(&mut self, cpu_clock: u32) -> Tick {
        self.fraction += ARM_CLOCK;
        let clocks = self.fraction / cpu_clock;
        self.fraction %= cpu_clock;
        self.clock = self.clock.wrapping_add(clocks);
        let ticked = self.oscillator.tick(cpu_clock);
        if self.call.is_some() {
            self.advance_call(clocks, ticked)
        } else {
            Tick {
                steps: ticked as u8,
                writes_volume: false,
            }
        }
    }

    /// Whether the 6507 waits for the end of a call
    pub fn is_busy(&self) -> bool {
        self.call.is_some()
    }

    fn advance_call(&mut self, clocks: u32, ticked: bool) -> Tick {
        let mut tick = Tick::default();
        let Some(call) = &mut self.call else {
            return tick;
        };
        if ticked && call.sound {
            tick.steps = 1;
            call.interrupt = Some(0);
        } else if ticked {
            call.missed += 1;
        }
        match &mut call.feed {
            Feed::Nop(second) => {
                let ended = *second;
                *second = !ended;
                match &mut call.interrupt {
                    Some(age) => {
                        *age += 1;
                        if ended && *age >= SOUND_LATENCY {
                            call.interrupt = None;
                            call.clocks += SOUND_OVERHEAD;
                            call.feed = Feed::Sound(SOUND_CYCLES);
                        }
                    }
                    None => {
                        call.clocks = call.clocks.saturating_sub(clocks);
                        if ended && call.clocks == 0 {
                            call.feed = Feed::Jmp(JMP_CYCLES);
                        }
                    }
                }
            }
            Feed::Sound(left) => {
                *left -= 1;
                if *left == 0 {
                    tick.writes_volume = true;
                    call.feed = Feed::Nop(false);
                }
            }
            Feed::Jmp(left) => {
                *left -= 1;
                if *left == 0 {
                    // The driver compares the two low bits of the timer to
                    // see how many steps it missed
                    tick.steps += call.missed % 4;
                    self.call = None;
                }
            }
        }
        tick
    }

    /// Let the 6507 wait for `clocks` clocks of work and the driver.
    pub fn wait(&mut self, clocks: u32, sound: bool) {
        self.call = Some(Call {
            clocks: clocks + CALL_OVERHEAD,
            feed: Feed::Nop(false),
            sound,
            interrupt: None,
            missed: 0,
        });
    }

    /// Call the game's code, with or without the sound interrupt. It is Thumb
    /// code, and the driver is ARM code, so the end is where the state
    /// changes, unless that is a call of a function in the driver. `driver`
    /// gets the address of the instruction that left the Thumb code and the
    /// registers, and returns the clocks that the function takes if it was
    /// one.
    pub fn call(
        &mut self,
        rom: &[u8],
        ram: &mut [u8],
        entry: Entry,
        sound: bool,
        mut driver: impl FnMut(u32, &mut [u32; 16]) -> Option<u32>,
    ) {
        self.flash.restart();
        let mut cpu = Arm7Tdmi::new(Bus {
            rom,
            ram,
            timers: &mut self.timers,
            flash: &mut self.flash,
            start: self.clock,
            now: self.clock,
        });
        cpu.cpsr = THUMB_STATE;
        cpu.gpr[13] = entry.stack;
        cpu.gpr[14] = entry.link;
        cpu.gpr[15] = entry.start & !1;
        for _ in 0..MAX_INSTRUCTIONS {
            let pc = cpu.pc();
            cpu.step();
            if !cpu.is_thumb() {
                let Some(clocks) = driver(pc, &mut cpu.gpr) else {
                    break;
                };
                cpu.cycles += clocks as u64;
                cpu.gpr[15] = cpu.gpr[14] & !1;
                cpu.cpsr = cpu.cpsr & 0xF000_0000 | THUMB_STATE;
            }
        }
        let clocks = cpu.cycles as u32;
        self.wait(clocks, sound);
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
        Microcontroller::default().call(&rom, &mut ram, ENTRY, false, |pc, _| {
            assert_eq!(pc, 0x108);
            None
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
        Microcontroller::default().call(&rom, &mut ram, ENTRY, false, |pc, registers| {
            calls.push(pc);
            registers[2] *= 2;
            (pc == 0x114).then_some(10)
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
            flash: &mut Flash::default(),
            start: 0,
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
        Microcontroller::default().call(&rom, &mut [], ENTRY, false, |_, _| None);
    }

    const CPU_CLOCK: u32 = 1_193_182;

    /// Cycles that the 6507 waits, and those in which it writes the volume
    fn wait_for_end(arm: &mut Microcontroller) -> (u32, Vec<u32>) {
        let mut cycles = 0;
        let mut writes = Vec::new();
        while arm.is_busy() {
            cycles += 1;
            if arm.tick(CPU_CLOCK).writes_volume {
                writes.push(cycles);
            }
        }
        (cycles, writes)
    }

    #[test]
    fn calls_take_the_time_of_the_arm() {
        // 1000 rounds of SUB r0,#1; BNE, with 1 + 3 clocks
        let rom = rom(&[0x20FA, 0x0080, 0x3801, 0xD1FD, 0x4770]);
        let mut arm = Microcontroller::default();
        arm.call(&rom, &mut [], ENTRY, false, |_, _| None);
        let (cycles, writes) = wait_for_end(&mut arm);
        let expected = 4000 / (ARM_CLOCK / CPU_CLOCK);
        assert!((expected..expected + 10).contains(&cycles), "{cycles}");
        assert!(writes.is_empty());
    }

    #[test]
    fn driver_functions_take_time() {
        // MOV r5,lr; MOV r0,#0; MOV r6,pc; ADD r6,#5; MOV lr,r6; BX r0; BX r5
        let rom = rom(&[0x4675, 0x2000, 0x467E, 0x3605, 0x46B6, 0x4700, 0x4728]);
        let wait = |clocks| {
            let mut arm = Microcontroller::default();
            let mut calls = 0;
            arm.call(&rom, &mut [], ENTRY, false, |_, _| {
                calls += 1;
                (calls == 1).then_some(clocks)
            });
            assert_eq!(calls, 2);
            wait_for_end(&mut arm).0
        };
        let extra = wait(70_000) - wait(0);
        assert!((1190..1196).contains(&extra), "{extra}");
    }

    #[test]
    fn sound_interrupts_take_time_and_write_the_volume() {
        let wait = |sound| {
            let mut arm = Microcontroller::default();
            arm.wait(ARM_CLOCK / 100, sound);
            wait_for_end(&mut arm)
        };
        let (silent, _) = wait(false);
        let (cycles, writes) = wait(true);
        // 20 kHz, and 8 to 10 cycles for each
        assert_eq!(writes.len() as u32, cycles / 60 + 1);
        let each = (cycles - silent) as f32 / writes.len() as f32;
        assert!((8.0..10.0).contains(&each), "{each}");
    }

    #[test]
    fn silent_calls_lose_steps_of_the_music() {
        let mut arm = Microcontroller::default();
        arm.wait(ARM_CLOCK / 1000, false);
        let mut steps = 0;
        while arm.is_busy() {
            steps += arm.tick(CPU_CLOCK).steps;
        }
        // Two low bits of 20
        assert_eq!(steps, 0);
    }

    #[test]
    fn timers_count_the_wait() {
        // r0 = $E0008000; start timer 1, or read it to RAM
        let start = [
            0x20E0, 0x0600, 0x2180, 0x0209, 0x1840, 0x2101, 0x6041, 0x4770,
        ];
        let read = [
            0x20E0, 0x0600, 0x2180, 0x0209, 0x1840, 0x6881, 0x2001, 0x0780, 0x6001, 0x4770,
        ];
        let mut arm = Microcontroller::default();
        let mut ram = vec![0; 0x2000];
        arm.call(&rom(&start), &mut ram, ENTRY, false, |_, _| None);
        let mut cycles = wait_for_end(&mut arm).0;
        while cycles < 1000 {
            arm.tick(CPU_CLOCK);
            cycles += 1;
        }
        arm.call(&rom(&read), &mut ram, ENTRY, false, |_, _| None);
        let clocks = word(&ram, 0);
        let expected = (1000 * ARM_CLOCK as u64 / CPU_CLOCK as u64) as u32;
        assert!(clocks.abs_diff(expected) < 30, "{clocks} {expected}");
    }
}

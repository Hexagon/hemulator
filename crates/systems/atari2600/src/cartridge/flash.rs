//! Timing of the microcontroller's flash memory with its accelerator (MAM).
//!
//! An access to the flash memory takes four clocks at 70 MHz, and gets a line
//! of 16 bytes. Three buffers of one line keep the CPU from waiting each time:
//! one for the program as it goes on, one for the target of the last branch
//! and one for data. While the CPU runs from a buffer, the next line is read
//! ahead. Data that is not in its buffer interrupts that. The program can
//! choose to use the buffers only for sequential code, or not at all.
//!
//! The manual leaves open what a branch does to a line being read ahead. Here
//! it is dropped at once.
//!
//! TODO: the LPC2104-2106 on boards with 128 KB have two banks of flash memory
//! that are read at the same time, which saves some clocks after branches.
//!
//! # References
//!
//! - NXP UM10161, "LPC2101/02/03 User manual", chapter 3

use emu_core::cpu_arm7tdmi::Access;
use serde::{Deserialize, Serialize};

/// Registers
const CONTROL: u32 = 0xE01F_C000;
const TIMING: u32 = 0xE01F_C004;
const LINE_SHIFT: u32 = 4;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
enum Mode {
    /// Every access has the time of one to the flash memory
    Off,
    /// Only sequential code comes from the buffers
    Partial,
    Full,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Flash {
    mode: Mode,
    /// Clocks per access
    access_time: u64,
    /// Lines in the buffers
    sequential: Option<u32>,
    branch: Option<u32>,
    data: Option<u32>,
    /// Line being read ahead, or kept by the flash memory, and when it is there
    ahead: Option<(u32, u64)>,
}

impl Default for Flash {
    /// As the drivers set it up
    fn default() -> Self {
        Self {
            mode: Mode::Full,
            access_time: 4,
            sequential: None,
            branch: None,
            data: None,
            ahead: None,
        }
    }
}

impl Flash {
    /// Start to count the time from 0 again. The driver has used the data
    /// buffer since the last call.
    pub fn restart(&mut self) {
        self.data = None;
        if let Some((_, ready)) = &mut self.ahead {
            *ready = 0;
        }
    }

    /// Write to the accelerator's registers, if `addr` is one of them.
    pub fn write_register(&mut self, addr: u32, val: u8) {
        match addr {
            CONTROL => {
                let mode = match val & 3 {
                    0 => Mode::Off,
                    1 => Mode::Partial,
                    _ => Mode::Full,
                };
                if mode != self.mode {
                    *self = Self {
                        mode,
                        access_time: self.access_time,
                        ..Self::default()
                    };
                }
            }
            TIMING => self.access_time = (val as u64 & 7).max(1),
            _ => {}
        }
    }

    /// Clocks that the CPU waits for an access that starts at `now`
    pub fn wait_states(&mut self, addr: u32, access: Access, now: u64) -> u32 {
        let uses_buffers = match self.mode {
            Mode::Off => false,
            Mode::Partial => access == Access::Sequential,
            Mode::Full => true,
        };
        let line = addr >> LINE_SHIFT;
        let mut done = if matches!(access, Access::Data | Access::SequentialData) {
            self.read_data(line, now)
        } else {
            self.read_code(line, access, now)
        };
        if !uses_buffers {
            done = done.max(now + self.access_time);
        }
        (done - now - 1) as u32
    }

    fn read_data(&mut self, line: u32, now: u64) -> u64 {
        if self.data == Some(line) {
            return now + 1;
        }
        self.data = Some(line);
        let done = now + self.access_time;
        if let Some((_, ready)) = self.ahead.as_mut().filter(|(_, ready)| *ready > now) {
            // Reading ahead starts over
            *ready = done + self.access_time;
        }
        done
    }

    fn read_code(&mut self, line: u32, access: Access, now: u64) -> u64 {
        let mut done = now + 1;
        let mut flash_free = now;
        if !self.has_code(line) {
            done = match self.ahead.take() {
                Some((ahead, ready)) if ahead == line => ready.max(done),
                _ => now + self.access_time,
            };
            flash_free = done;
            let buffer = match access {
                Access::NonSequential => &mut self.branch,
                _ => &mut self.sequential,
            };
            *buffer = Some(line);
        }
        let next = line + 1;
        if !self.has_code(next) && self.ahead.is_none_or(|(ahead, _)| ahead != next) {
            self.ahead = Some((next, flash_free + self.access_time));
        }
        done
    }

    fn has_code(&self, line: u32) -> bool {
        [self.sequential, self.branch].contains(&Some(line))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Run accesses one after the other and return the wait states of each.
    fn run(flash: &mut Flash, start: u64, accesses: &[(u32, Access)]) -> Vec<u32> {
        let mut now = start;
        accesses
            .iter()
            .map(|&(addr, access)| {
                let wait = flash.wait_states(addr, access, now);
                now += 1 + wait as u64;
                wait
            })
            .collect()
    }

    #[test]
    fn straight_code_waits_only_at_the_start() {
        let code: Vec<_> = (0..32)
            .map(|i| {
                (
                    0x100 + 2 * i,
                    [Access::Sequential, Access::NonSequential][(i == 0) as usize],
                )
            })
            .collect();
        let waits = run(&mut Flash::default(), 0, &code);
        assert_eq!(waits[0], 3);
        assert_eq!(waits[1..].iter().sum::<u32>(), 0);
    }

    #[test]
    fn branch_to_the_end_of_a_line_waits_twice() {
        let code = [
            (0x10E, Access::NonSequential),
            (0x110, Access::Sequential),
            (0x112, Access::Sequential),
        ];
        assert_eq!(run(&mut Flash::default(), 0, &code), [3, 3, 0]);
    }

    #[test]
    fn loops_run_from_the_buffers() {
        let mut flash = Flash::default();
        let code = [
            (0x100, Access::NonSequential),
            (0x102, Access::Sequential),
            (0x104, Access::Sequential),
            (0x106, Access::Sequential),
        ];
        assert_eq!(run(&mut flash, 0, &code), [3, 0, 0, 0]);
        assert_eq!(run(&mut flash, 7, &code), [0; 4]);
    }

    #[test]
    fn data_has_its_own_buffer_and_interrupts_reading_ahead() {
        let mut flash = Flash::default();
        let accesses = [
            (0x10C, Access::NonSequential), // Until 4, then line $110 until 8
            (0x200, Access::Data),          // Until 8, then line $110 until 12
            (0x20C, Access::Data),
            (0x10E, Access::Sequential),
            (0x110, Access::Sequential),
            (0x210, Access::Data),
        ];
        assert_eq!(run(&mut flash, 0, &accesses), [3, 3, 0, 0, 1, 3]);
    }

    #[test]
    fn program_can_turn_the_buffers_off() {
        let accesses = [
            (0x100, Access::NonSequential),
            (0x102, Access::Sequential),
            (0x104, Access::NonSequential),
            (0x200, Access::Data),
            (0x204, Access::Data),
        ];
        for (mode, waits) in [(0, [3; 5]), (1, [3, 0, 3, 3, 3]), (2, [3, 0, 0, 3, 0])] {
            let mut flash = Flash::default();
            flash.write_register(CONTROL, mode);
            assert_eq!(run(&mut flash, 0, &accesses), waits, "mode {mode}");
        }
        let mut flash = Flash::default();
        flash.write_register(TIMING, 2);
        assert_eq!(run(&mut flash, 0, &accesses), [1, 0, 0, 1, 0]);
    }
}

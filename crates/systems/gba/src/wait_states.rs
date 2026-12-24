//! How long the memories take, and the prefetch buffer of the cartridge bus
//!
//! Most memory answers in one cycle. The external work RAM is slow and has a bus
//! of 16 bits, and so has the cartridge, where the program chooses the wait
//! states in WAITCNT. While the CPU does not use the cartridge bus, the prefetch
//! buffer can read the instructions that come next.
//!
//! Source: <https://problemkaputt.de/gbatek.htm#gbagamepakprefetch> and
//! <https://problemkaputt.de/gbatek.htm#gbasystemcontrol>.

use emu_core::cpu_arm7tdmi::Access;
use serde::{Deserialize, Serialize};

/// Halfwords in the prefetch buffer
const BUFFER: u64 = 8;
/// No instruction is there
const NOWHERE: u32 = u32::MAX;

/// Cycles of an access to the cartridge
#[derive(Debug, Clone, Copy, Serialize, Deserialize)]
struct RomTiming {
    first: u64,
    /// When the access before was to the address before
    sequential: u64,
}

impl RomTiming {
    fn cycles(&self, addr: u32, size: u32, sequential: bool) -> u64 {
        // The chip starts over at each 128 KB
        let first = if sequential && addr & 0x1_FFFF != 0 {
            self.sequential
        } else {
            self.first
        };
        // Words are two accesses
        first + u64::from(size / 4) * self.sequential
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct WaitStates {
    /// The three mirrors of the ROM, each with wait states of its own
    rom: [RomTiming; 3],
    save_memory: u64,
    prefetch: bool,

    /// The address after the last instruction that was fetched from the ROM
    next: u32,
    /// When the ROM has delivered it. Without prefetch, the next instruction is
    /// only sequential if it is fetched right then.
    done: u64,
    /// Halfwords from `next` on in the buffer, and when the one after them has
    /// been read
    buffered: u64,
    ahead_done: u64,
}

impl Default for WaitStates {
    fn default() -> Self {
        let mut wait_states = Self {
            rom: [RomTiming {
                first: 1,
                sequential: 1,
            }; 3],
            save_memory: 1,
            prefetch: false,
            next: NOWHERE,
            done: 0,
            buffered: 0,
            ahead_done: 0,
        };
        wait_states.set_waitcnt(0);
        wait_states
    }
}

impl WaitStates {
    /// The program wrote to WAITCNT
    pub fn set_waitcnt(&mut self, value: u16) {
        let first = |shift: u32| [5, 4, 3, 9][usize::from(value >> shift & 3)];
        self.save_memory = first(0);
        for (i, slow) in [3, 5, 9].into_iter().enumerate() {
            let shift = 2 + 3 * i as u32;
            let fast = value >> (shift + 2) & 1 != 0;
            self.rom[i] = RomTiming {
                first: first(shift),
                sequential: if fast { 2 } else { slow },
            };
        }
        self.prefetch = value & 0x4000 != 0;
        self.next = NOWHERE;
    }

    /// Cycles that the CPU or DMA waits for an access of `size` bytes that starts
    /// at cycle `now`
    #[inline]
    pub fn wait(&mut self, addr: u32, size: u32, access: Access, now: u64) -> u32 {
        match addr >> 24 {
            // External work RAM
            0x02 => 2 + size / 4 * 3,
            // Colors and video RAM
            0x05 | 0x06 => size / 4,
            0x08..=0x0D => {
                let cycles = match access {
                    Access::Sequential | Access::NonSequential => self.fetch(addr, size, now),
                    Access::Data | Access::SequentialData => {
                        // Instructions start over after this
                        self.next = NOWHERE;
                        let sequential = access == Access::SequentialData;
                        self.timing(addr).cycles(addr, size, sequential)
                    }
                };
                cycles as u32 - 1
            }
            0x0E | 0x0F => {
                // It is on the same bus as the ROM
                self.next = NOWHERE;
                self.save_memory as u32 - 1
            }
            _ => 0,
        }
    }

    fn timing(&self, addr: u32) -> RomTiming {
        self.rom[(addr >> 25) as usize - 4]
    }

    fn fetch(&mut self, addr: u32, size: u32, now: u64) -> u64 {
        let timing = self.timing(addr);
        let follows = addr == self.next;
        self.next = addr.wrapping_add(size);
        if follows && self.prefetch {
            return self.fetch_from_buffer(size, timing.sequential, now);
        }
        // Any cycle without the bus in between ends the sequence
        let cycles = timing.cycles(addr, size, follows && now == self.done);
        self.done = now + cycles;
        self.buffered = 0;
        self.ahead_done = self.done + timing.sequential;
        cycles
    }

    fn fetch_from_buffer(&mut self, size: u32, sequential: u64, now: u64) -> u64 {
        while self.buffered < BUFFER && self.ahead_done <= now {
            self.buffered += 1;
            self.ahead_done += sequential;
        }
        if self.buffered == BUFFER {
            // It stops when it is full
            self.ahead_done = now + sequential;
        }
        let wanted = u64::from(size / 2);
        if self.buffered >= wanted {
            self.buffered -= wanted;
            return 1;
        }
        let done = self.ahead_done + (wanted - self.buffered - 1) * sequential;
        self.buffered = 0;
        self.ahead_done = done + sequential;
        done - now
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use Access::{Data, NonSequential, Sequential, SequentialData};

    /// Cycles of accesses one after the other. Those with address 0 are cycles
    /// without the bus.
    fn cycles(waitcnt: u16, accesses: &[(u32, u32, Access)]) -> Vec<u32> {
        let mut wait_states = WaitStates::default();
        wait_states.set_waitcnt(waitcnt);
        let mut now = 0;
        let mut run = |&(addr, size, access)| {
            let cycles = 1 + wait_states.wait(addr, size, access, now);
            now += u64::from(cycles);
            cycles
        };
        accesses.iter().map(&mut run).collect()
    }

    #[test]
    fn memories_have_the_cycles_of_gbatek() {
        for (addr, expected) in [
            (0x0000_0000, [1, 1, 1]),
            (0x0200_0000, [3, 3, 6]),
            (0x0300_0000, [1, 1, 1]),
            (0x0400_0000, [1, 1, 1]),
            (0x0500_0000, [1, 1, 2]),
            (0x0600_0000, [1, 1, 2]),
            (0x0700_0000, [1, 1, 1]),
            (0x0800_0000, [5, 5, 8]),
            (0x0A00_0000, [5, 5, 10]),
            (0x0C00_0000, [5, 5, 14]),
            (0x0E00_0000, [5, 5, 5]),
        ] {
            let measured = [1, 2, 4].map(|size| cycles(0, &[(addr, size, Data)])[0]);
            assert_eq!(measured, expected, "{addr:08X}");
        }
    }

    #[test]
    fn waitcnt_sets_the_cycles() {
        // The value that most programs use: 3 and 1 wait states
        let accesses = [
            (0x0800_0000, 2, Data),
            (0x0800_0002, 2, SequentialData),
            (0x0800_0004, 4, SequentialData),
            (0x0802_0000, 2, SequentialData),
        ];
        assert_eq!(cycles(0x0014, &accesses), [4, 2, 4, 4]);
        assert_eq!(cycles(0x0003, &[(0x0E00_0000, 1, Data)]), [9]);
    }

    #[test]
    fn save_memory_interrupts_the_prefetch() {
        let code = |i: u32| (0x0800_0000 + 2 * i, 2, Sequential);
        let accesses = [code(0), (0x0E00_0000, 1, Data), code(1)];
        assert_eq!(cycles(0x4014, &accesses), [4, 5, 4]);
    }

    #[test]
    fn code_is_sequential_only_without_a_pause() {
        let code = |i: u32| (0x0800_0000 + 2 * i, 2, Sequential);
        let accesses = [
            (0x0800_0000, 2, NonSequential),
            code(1),
            code(2),
            (0, 4, Data),
            code(3),
            code(4),
            (0x0800_1000, 2, Data),
            code(5),
        ];
        assert_eq!(cycles(0x0014, &accesses), [4, 2, 2, 1, 4, 2, 4, 4]);
    }

    #[test]
    fn prefetch_reads_during_other_cycles() {
        let code = |i: u32| (0x0800_0000 + 2 * i, 2, Sequential);
        let pause = (0, 4, Data);
        let accesses = [
            (0x0800_0000, 2, NonSequential),
            code(1),
            pause,
            // Half of it was read during the pause
            code(2),
            pause,
            pause,
            pause,
            pause,
            // Two halfwords are ready, and two more nearly in time
            code(3),
            code(4),
            code(5),
            code(6),
            code(7),
        ];
        assert_eq!(
            cycles(0x4014, &accesses),
            [4, 2, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 2]
        );
        // It holds eight halfwords, or four words. The fifth word is read while the
        // CPU takes those.
        let mut accesses = vec![(0x0800_0000, 4, NonSequential)];
        accesses.extend([pause; 40]);
        accesses.extend((1..=6).map(|i| (0x0800_0000 + 4 * i, 4, Sequential)));
        let measured = cycles(0x4014, &accesses);
        assert_eq!(measured[41..], [1, 1, 1, 1, 1, 3]);
        assert_eq!(measured[0], 6);
    }
}

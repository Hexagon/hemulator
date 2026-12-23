//! Clock of the MBC3

use serde::{Deserialize, Serialize};

/// Seconds, minutes, hours, days, and in the last one the upper bit of the days
/// with these:
const STOPPED: u8 = 0x40;
const OVERFLOW: u8 = 0x80;
/// Bits that exist
const MASKS: [u8; 5] = [0x3F, 0x3F, 0x1F, 0xFF, 0xC1];

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct Clock {
    registers: [u8; 5],
    latched: [u8; 5],
}

impl Clock {
    pub fn latch(&mut self, _val: u8) {
        self.latched = self.registers;
    }

    /// Registers 8 to 12
    pub fn read(&self, number: u8) -> u8 {
        let index = number as usize - 8;
        self.latched.get(index).copied().unwrap_or(0xFF)
    }

    pub fn write(&mut self, number: u8, val: u8) {
        let index = number as usize - 8;
        if let Some(mask) = MASKS.get(index) {
            self.registers[index] = val & mask;
            self.latched[index] = val & mask;
        }
    }

    pub fn count_second(&mut self) {
        if self.registers[4] & STOPPED != 0 {
            return;
        }
        // A value that is too large goes on to the end of its bits, and that
        // does not carry.
        for (index, limit) in [60, 60, 24].into_iter().enumerate() {
            let val = self.registers[index] + 1;
            if val != limit {
                self.registers[index] = val & MASKS[index];
                return;
            }
            self.registers[index] = 0;
        }
        self.count_days(1);
    }

    fn count_days(&mut self, count: u64) {
        let days = (self.registers[4] as u64 & 1) << 8 | self.registers[3] as u64;
        let days = days + count;
        self.registers[3] = days as u8;
        self.registers[4] = self.registers[4] & !1 | (days >> 8) as u8 & 1;
        if days > 0x1FF {
            self.registers[4] |= OVERFLOW;
        }
    }

    fn advance(&mut self, seconds: u64) {
        if self.registers[4] & STOPPED != 0 {
            return;
        }
        for _ in 0..seconds % 86400 {
            self.count_second();
        }
        self.count_days(seconds / 86400);
    }

    /// The end of a save file, as other emulators use it too: all registers and
    /// the latched ones with 32 bits each, then the time with 64 bits
    pub fn save(&self, now: u64) -> impl Iterator<Item = u8> {
        let registers = self.registers.into_iter().chain(self.latched);
        registers
            .flat_map(|val| [val, 0, 0, 0])
            .chain(now.to_le_bytes())
    }

    pub fn load(&mut self, data: &[u8], now: u64) {
        if data.len() < 44 {
            return;
        }
        for index in 0..5 {
            self.registers[index] = data[index * 4] & MASKS[index];
            self.latched[index] = data[20 + index * 4] & MASKS[index];
        }
        // Some files have only 32 bits for the time.
        let mut time = [0; 8];
        let count = if data.len() >= 48 { 8 } else { 4 };
        time[..count].copy_from_slice(&data[40..40 + count]);
        self.advance(now.saturating_sub(u64::from_le_bytes(time)));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn carries_and_overflows() {
        let mut clock = Clock::default();
        for (number, val) in [(8, 59), (9, 59), (10, 23), (11, 0xFF), (12, 1)] {
            clock.write(number, val);
        }
        clock.count_second();
        assert_eq!(clock.read(8), 59);
        clock.latch(1);
        assert_eq!(clock.latched, [0, 0, 0, 0, OVERFLOW]);
    }

    #[test]
    fn invalid_values_do_not_carry() {
        let mut clock = Clock::default();
        clock.write(8, 63);
        clock.count_second();
        assert_eq!(clock.registers, [0; 5]);
    }

    #[test]
    fn goes_on_while_the_console_is_off() {
        let mut clock = Clock::default();
        clock.write(9, 5);
        let saved: Vec<u8> = clock.save(1000).collect();
        let mut clock = Clock::default();
        clock.load(&saved, 1000 + 2 * 86400 + 3600 + 61);
        assert_eq!(clock.registers, [1, 6, 1, 2, 0]);
        // Stopped
        clock.write(12, STOPPED);
        clock.advance(100);
        assert_eq!(clock.registers[0], 1);
    }
}

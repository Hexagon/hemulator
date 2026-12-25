//! Ricoh RP5C01 real-time clock with RAM
//!
//! A clock with an alarm, and 26 nibbles of RAM that a battery keeps. The chip
//! has 16 registers of 4 bits. The upper three are common, the others are a
//! window to one of four blocks: the time, the alarm, and two blocks of RAM.
//!
//! The owner passes the time that has gone by with [`Rp5c01::advance`].
//!
//! Reference: Ricoh, *RP5C01/RF5C01/RP5C15/RF5C15 Real-Time Clock* data sheet

use crate::rtc_mc146818::{days_in_month, RtcDateTime};
use serde::{Deserialize, Serialize};

/// The divider of the 32768 Hz crystal reaches the test inputs at this rate
const TICK_HZ: u64 = 16_384;

/// Registers of a block
const BLOCK: usize = 13;
const TIME: usize = 0;
const ALARM: usize = 1;
const MODE_REGISTER: u8 = 13;
const TEST_REGISTER: u8 = 14;
const RESET_REGISTER: u8 = 15;
/// In the mode register: the clock runs
const TIMER_ENABLE: u8 = 0x08;
/// In the mode register: the alarm reaches the output pin
const ALARM_ENABLE: u8 = 0x04;
/// In the reset register: these pulses do not reach the output pin
const NO_16_HZ: u8 = 0x04;
const NO_1_HZ: u8 = 0x08;

fn no_pulses() -> u8 {
    NO_16_HZ | NO_1_HZ
}

/// Bits that exist in the blocks
const MASKS: [[u8; BLOCK]; 4] = [
    [15, 7, 15, 7, 15, 3, 7, 15, 3, 15, 1, 15, 15],
    [0, 0, 15, 7, 15, 3, 7, 15, 3, 0, 1, 3, 0],
    [15; BLOCK],
    [15; BLOCK],
];

/// RP5C01 state
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Rp5c01 {
    blocks: [[u8; BLOCK]; 4],
    mode: u8,
    test: u8,
    /// Time since the last tick of [`TICK_HZ`], in units of 1/TICK_HZ ns
    fraction: u64,
    /// Ticks since the last second
    ticks: u32,
    /// The bits of the reset register that turn pulses off
    #[serde(default = "no_pulses")]
    pulses: u8,
}

impl Rp5c01 {
    /// A running clock. The chip has two digits for the year and leaves it to the
    /// software what 0 means, which is `first_year`.
    pub fn new(time: RtcDateTime, first_year: u16) -> Self {
        let mut clock = Self {
            blocks: [[0; BLOCK]; 4],
            mode: TIMER_ENABLE,
            test: 0,
            fraction: 0,
            ticks: 0,
            pulses: no_pulses(),
        };
        // 24 hours, and the count of years since the last leap year
        clock.blocks[ALARM][10] = 1;
        clock.blocks[ALARM][11] = (time.year % 4) as u8;
        clock.set(0, time.second);
        clock.set(2, time.minute);
        clock.set_hour(time.hour);
        clock.blocks[TIME][6] = time.weekday.saturating_sub(1) & 7;
        clock.set(7, time.day);
        clock.set(9, time.month);
        clock.set(11, (time.year.saturating_sub(first_year) % 100) as u8);
        clock
    }

    /// The RAM, for a frontend that keeps it
    pub fn ram(&self) -> [u8; 2 * BLOCK] {
        std::array::from_fn(|i| self.blocks[2 + i / BLOCK][i % BLOCK])
    }

    pub fn set_ram(&mut self, ram: &[u8]) {
        for (i, value) in ram.iter().take(2 * BLOCK).enumerate() {
            self.blocks[2 + i / BLOCK][i % BLOCK] = value & 0x0F;
        }
    }

    /// Read a register. Only the lower 4 bits of the bus are connected.
    pub fn read(&self, register: u8) -> u8 {
        match register & 15 {
            MODE_REGISTER => self.mode,
            TEST_REGISTER | RESET_REGISTER => 15,
            register => self.blocks[self.block()][register as usize],
        }
    }

    pub fn write(&mut self, register: u8, value: u8) {
        let value = value & 15;
        match register & 15 {
            MODE_REGISTER => self.mode = value,
            TEST_REGISTER => self.test = value,
            RESET_REGISTER => {
                self.pulses = value & no_pulses();
                if value & 1 != 0 {
                    self.blocks[ALARM][2..9].fill(0);
                }
                if value & 2 != 0 {
                    self.fraction = 0;
                    self.ticks = 0;
                }
            }
            register => {
                let (block, register) = (self.block(), register as usize);
                self.blocks[block][register] = value & MASKS[block][register];
            }
        }
    }

    /// Level of the output pin ALARM: low during the minute of the alarm, and
    /// for half of each pulse of 16 Hz or 1 Hz that is turned on
    pub fn alarm_pin(&self) -> bool {
        let pulse = |off: u8, hz: u64| {
            let period = TICK_HZ / hz;
            self.pulses & off == 0 && self.ticks as u64 % period < period / 2
        };
        // Minute, hour, day of the week and day
        let alarm =
            self.mode & ALARM_ENABLE != 0 && self.blocks[TIME][2..9] == self.blocks[ALARM][2..9];
        !(alarm || pulse(NO_16_HZ, 16) || pulse(NO_1_HZ, 1))
    }

    fn block(&self) -> usize {
        self.mode as usize & 3
    }

    /// Let time pass
    pub fn advance(&mut self, ns: u64) {
        const SECOND: u64 = 1_000_000_000;
        self.fraction += ns * TICK_HZ;
        let ticks = self.fraction / SECOND;
        self.fraction %= SECOND;
        for _ in 0..ticks {
            self.tick();
        }
    }

    fn tick(&mut self) {
        // The test bits connect the fast clock to the counters
        for (bit, step) in [
            (1, Self::next_second as fn(&mut Self)),
            (2, Self::next_minute),
            (4, Self::next_day),
            (8, Self::next_year),
        ] {
            if self.test & bit != 0 {
                step(self);
            }
        }
        if self.mode & TIMER_ENABLE != 0 {
            self.ticks += 1;
            if self.ticks as u64 >= TICK_HZ {
                self.ticks = 0;
                self.next_second();
            }
        }
    }

    /// Number in two registers of the time
    fn get(&self, register: usize) -> u8 {
        self.blocks[TIME][register] + 10 * self.blocks[TIME][register + 1]
    }

    fn set(&mut self, register: usize, value: u8) {
        self.blocks[TIME][register] = value % 10;
        self.blocks[TIME][register + 1] = value / 10;
    }

    /// Otherwise bit 1 of the tens is AM or PM
    fn has_24_hours(&self) -> bool {
        self.blocks[ALARM][10] & 1 != 0
    }

    fn hour(&self) -> u8 {
        let hour = self.get(4);
        if !self.has_24_hours() && hour >= 20 {
            hour - 20 + 12
        } else {
            hour
        }
    }

    fn set_hour(&mut self, hour: u8) {
        let afternoon = !self.has_24_hours() && hour >= 12;
        self.set(4, if afternoon { hour - 12 + 20 } else { hour });
    }

    fn next_second(&mut self) {
        let second = self.get(0) + 1;
        self.set(0, second % 60);
        if second >= 60 {
            self.next_minute();
        }
    }

    fn next_minute(&mut self) {
        let minute = self.get(2) + 1;
        self.set(2, minute % 60);
        if minute < 60 {
            return;
        }
        let hour = self.hour() + 1;
        self.set_hour(hour % 24);
        if hour >= 24 {
            self.next_day();
        }
    }

    fn next_day(&mut self) {
        self.blocks[TIME][6] = (self.blocks[TIME][6] + 1) % 7;
        let month = self.get(9);
        let leap_year = self.blocks[ALARM][11] == 0;
        // The function wants a year, of which only this counts
        let days = days_in_month(month, if leap_year { 2000 } else { 2001 });
        let day = self.get(7) + 1;
        if day <= days {
            self.set(7, day);
            return;
        }
        self.set(7, 1);
        self.set(9, if month >= 12 { 1 } else { month + 1 });
        if month >= 12 {
            self.next_year();
        }
    }

    fn next_year(&mut self) {
        self.set(11, (self.get(11) + 1) % 100);
        self.blocks[ALARM][11] = (self.blocks[ALARM][11] + 1) & 3;
    }

    /// Replace the state with a saved one
    pub fn restore(&mut self, state: Self) {
        *self = state;
        self.mode &= 15;
        for (block, masks) in self.blocks.iter_mut().zip(MASKS) {
            for (value, mask) in block.iter_mut().zip(masks) {
                *value &= mask;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const SECOND: u64 = 1_000_000_000;

    fn clock(year: u16, month: u8, day: u8) -> Rp5c01 {
        let time = RtcDateTime {
            year,
            month,
            day,
            hour: 23,
            minute: 59,
            second: 58,
            weekday: 7,
        };
        Rp5c01::new(time, 1980)
    }

    fn time(clock: &mut Rp5c01) -> Vec<u8> {
        clock.write(MODE_REGISTER, TIMER_ENABLE);
        (0..13).map(|register| clock.read(register)).collect()
    }

    #[test]
    fn a_leap_day_and_the_end_of_a_year() {
        let mut leap = clock(1988, 2, 28);
        assert_eq!(time(&mut leap), [8, 5, 9, 5, 3, 2, 6, 8, 2, 2, 0, 8, 0]);
        leap.advance(2 * SECOND);
        assert_eq!(time(&mut leap), [0, 0, 0, 0, 0, 0, 0, 9, 2, 2, 0, 8, 0]);
        leap.advance(86_400 * SECOND);
        assert_eq!(time(&mut leap)[7..11], [1, 0, 3, 0]);

        let mut end = clock(1989, 12, 31);
        end.advance(SECOND);
        end.advance(SECOND);
        assert_eq!(time(&mut end)[7..], [1, 0, 1, 0, 0, 1]);
    }

    #[test]
    fn hours_with_am_and_pm() {
        let mut clock = clock(1986, 1, 1);
        clock.write(MODE_REGISTER, 1 | TIMER_ENABLE);
        clock.write(10, 0);
        clock.write(MODE_REGISTER, TIMER_ENABLE);
        // 11 in the afternoon
        clock.write(4, 1);
        clock.write(5, 3);
        clock.advance(2 * SECOND);
        assert_eq!(time(&mut clock)[4..6], [0, 0]);
    }

    #[test]
    fn the_output_pin_has_the_alarm_and_pulses() {
        let mut clock = clock(1986, 1, 1);
        // The alarm at 00:00 on day 2, which is weekday 0
        clock.write(MODE_REGISTER, 1 | TIMER_ENABLE);
        clock.write(RESET_REGISTER, 0x0D);
        clock.write(7, 2);
        clock.advance(2 * SECOND);
        assert!(clock.alarm_pin(), "not enabled");
        clock.write(MODE_REGISTER, TIMER_ENABLE | ALARM_ENABLE);
        assert!(!clock.alarm_pin());
        clock.advance(59 * SECOND);
        assert!(!clock.alarm_pin());
        clock.advance(SECOND);
        assert!(clock.alarm_pin());

        let mut falls = |register: u8| {
            clock.write(RESET_REGISTER, register);
            let mut before = clock.alarm_pin();
            let mut falls = 0;
            for _ in 0..400 {
                clock.advance(SECOND / 100);
                let now = clock.alarm_pin();
                falls += (before && !now) as u32;
                before = now;
            }
            falls
        };
        assert_eq!([falls(0x0C), falls(0x08), falls(0x04)], [0, 64, 4]);
    }

    #[test]
    fn ram_and_a_stopped_clock() {
        let mut clock = clock(1986, 1, 1);
        clock.write(MODE_REGISTER, 2);
        clock.write(0, 0xFA);
        clock.write(MODE_REGISTER, 3);
        assert_eq!(clock.read(0), 0);
        clock.write(12, 5);
        clock.advance(10 * SECOND);
        clock.write(MODE_REGISTER, 2);
        assert_eq!(clock.read(0), 0x0A);
        assert_eq!(time(&mut clock)[0], 8);
        let ram = clock.ram();
        assert_eq!((ram[0], ram[25]), (10, 5));
        clock.set_ram(&[1; 26]);
        clock.write(MODE_REGISTER, 3);
        assert_eq!(clock.read(7), 1);
    }
}

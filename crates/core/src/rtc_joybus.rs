//! Clock on the joybus of the Nintendo 64, in the cartridge of Animal Forest
//!
//! It has three blocks of 8 bytes. The first one stops the clock and protects the
//! others, the second one is memory for the game, and the third one is the time in BCD:
//! second, minute, hour with bit 7 set, day, day of the week, month, year, century.
//!
//! The clock follows that of the host. What a program sets is kept as the distance to
//! it.
//!
//! Sources: [n64brew](https://n64brew.dev/wiki/Joybus_Protocol) and ares.

use chrono::{DateTime, Datelike, Local, NaiveDate, Timelike};
use serde::{Deserialize, Serialize};

pub const BLOCK_SIZE: usize = 8;
/// What the joybus tells about the device
pub const DEVICE: [u8; 2] = [0x00, 0x10];

const STATUS_STOPPED: u8 = 0x80;
const CONTROL_STOP: u8 = 0x04;

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct JoybusRtc {
    control: [u8; BLOCK_SIZE],
    memory: [u8; BLOCK_SIZE],
    /// Seconds that the clock is ahead of the host
    ahead: i64,
    /// Where it stands still
    stopped_at: Option<i64>,
}

fn to_bcd(value: u32) -> u8 {
    (value / 10 * 16 + value % 10) as u8
}

fn from_bcd(value: u8) -> u32 {
    (value >> 4) as u32 * 10 + (value & 0xF) as u32
}

impl JoybusRtc {
    pub fn new() -> Self {
        Self::default()
    }

    /// Local time of the host in seconds, for the other functions
    pub fn host_time() -> i64 {
        Local::now().naive_local().and_utc().timestamp()
    }

    pub fn status(&self) -> u8 {
        if self.stopped_at.is_some() {
            STATUS_STOPPED
        } else {
            0
        }
    }

    fn time(&self, now: i64) -> i64 {
        self.stopped_at.unwrap_or(now + self.ahead)
    }

    pub fn read(&self, block: u8, now: i64) -> [u8; BLOCK_SIZE] {
        match block {
            0 => self.control,
            1 => self.memory,
            2 => {
                let time = DateTime::from_timestamp(self.time(now), 0).unwrap_or_default();
                let year = time.year().clamp(0, 9999) as u32;
                [
                    to_bcd(time.second()),
                    to_bcd(time.minute()),
                    to_bcd(time.hour()) | 0x80,
                    to_bcd(time.day()),
                    time.weekday().num_days_from_sunday() as u8,
                    to_bcd(time.month()),
                    to_bcd(year % 100),
                    // The century counts from 1900.
                    to_bcd((year / 100).saturating_sub(19)),
                ]
            }
            _ => [0; BLOCK_SIZE],
        }
    }

    pub fn write(&mut self, block: u8, data: [u8; BLOCK_SIZE], now: i64) {
        let is_protected = |block: u8| self.control[0] >> (block - 1) & 1 != 0;
        match block {
            0 => {
                self.control = data;
                let time = self.time(now);
                self.ahead = time - now;
                self.stopped_at = (data[1] & CONTROL_STOP != 0).then_some(time);
            }
            1 if !is_protected(1) => self.memory = data,
            2 if !is_protected(2) => self.set_time(data, now),
            _ => {}
        }
    }

    fn set_time(&mut self, data: [u8; BLOCK_SIZE], now: i64) {
        let [second, minute, hour, day, _, month, year, century] = data;
        let year = 1900 + from_bcd(century) * 100 + from_bcd(year);
        let time = NaiveDate::from_ymd_opt(year as i32, from_bcd(month), from_bcd(day))
            .and_then(|date| {
                date.and_hms_opt(from_bcd(hour & 0x7F), from_bcd(minute), from_bcd(second))
            })
            .map(|time| time.and_utc().timestamp());
        // A time that does not exist changes nothing.
        if let Some(time) = time {
            self.ahead = time - now;
            if self.stopped_at.is_some() {
                self.stopped_at = Some(time);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 2026-12-27 23:59:58, a Sunday
    fn now() -> i64 {
        let date = NaiveDate::from_ymd_opt(2026, 12, 27).unwrap();
        let time = date.and_hms_opt(23, 59, 58).unwrap();
        time.and_utc().timestamp()
    }

    #[test]
    fn shows_the_time_of_the_host() {
        let clock = JoybusRtc::new();
        let expected = [0x58, 0x59, 0xA3, 0x27, 0, 0x12, 0x26, 0x01];
        assert_eq!(clock.read(2, now()), expected);
        let expected = [0x00, 0x00, 0x80, 0x28, 1, 0x12, 0x26, 0x01];
        assert_eq!(clock.read(2, now() + 2), expected);
        assert_eq!(clock.status(), 0);
    }

    #[test]
    fn a_program_sets_the_clock() {
        let mut clock = JoybusRtc::new();
        clock.write(0, [0, CONTROL_STOP, 0, 0, 0, 0, 0, 0], now());
        assert_eq!(clock.status(), STATUS_STOPPED);
        let new_year = [0x00, 0x30, 0x87, 0x01, 6, 0x01, 0x00, 0x01];
        clock.write(2, new_year, now() + 5);
        assert_eq!(clock.read(2, now() + 500), new_year, "stands still");
        // It goes on, and can no longer be set.
        clock.write(0, [3, 0, 0, 0, 0, 0, 0, 0], now() + 500);
        clock.write(1, [9; 8], now() + 500);
        clock.write(2, [0x11; 8], now() + 500);
        assert_eq!(clock.read(1, now() + 500), [0; 8]);
        let mut later = new_year;
        later[0] = 0x07;
        assert_eq!(clock.read(2, now() + 507), later);
    }

    #[test]
    fn a_time_that_does_not_exist_is_ignored() {
        let mut clock = JoybusRtc::new();
        let before = clock.read(2, now());
        clock.write(2, [0x00, 0x00, 0x80, 0x31, 0, 0x02, 0x26, 0x01], now());
        assert_eq!(clock.read(2, now()), before);
    }
}

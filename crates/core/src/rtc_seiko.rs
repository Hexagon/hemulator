//! Clock chips by Seiko with three lines: the S-3511A in cartridges of the Game Boy
//! Advance, and the S-35180 in the Nintendo DS
//!
//! While the select line is high, the clock line moves bits on the data line, the lowest
//! one first. A command byte says what follows. The chip takes a bit when the clock line
//! rises, and shows its own when it falls.
//!
//! Source: GBATEK, "GBA Cart Real-Time Clock" and "DS Real-Time Clock".

use crate::logging::{log, LogCategory, LogLevel};
use chrono::{Datelike, Local, NaiveDateTime, Timelike};
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum Model {
    /// Game Boy Advance
    S3511,
    /// Nintendo DS
    S35180,
}

/// The lines that the computer drives
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Lines {
    pub select: bool,
    pub clock: bool,
    pub data: bool,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
enum Step {
    #[default]
    Command,
    /// Takes the bytes for a register
    Write(u8),
    /// Sends its bytes
    Read,
    /// Until the select line falls
    Done,
}

/// Commands, in the numbering of the bits as they are sent
mod command {
    /// Reset on the S-3511A
    pub const STATUS_1: u8 = 0;
    pub const ALARM_1: u8 = 1;
    pub const DATE_AND_TIME: u8 = 2;
    pub const ADJUST: u8 = 3;
    /// The only status register of the S-3511A
    pub const STATUS_2: u8 = 4;
    pub const ALARM_2: u8 = 5;
    pub const TIME: u8 = 6;
    pub const FREE: u8 = 7;
}

/// 24 hours, in the status register of the S-3511A
const S3511_24_HOURS: u8 = 0x40;
/// The same in the first one of the S-35180
const S35180_24_HOURS: u8 = 0x02;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SeikoRtc {
    model: Model,
    lines: Lines,
    step: Step,
    /// Bits of the byte that comes
    bits: u8,
    count: u8,
    bytes: Vec<u8>,
    output: bool,
    status: [u8; 2],
    alarms: [[u8; 3]; 2],
    adjust: u8,
    free: u8,
}

fn bcd(value: u32) -> u8 {
    (value / 10 * 16 + value % 10) as u8
}

impl SeikoRtc {
    pub fn new(model: Model) -> Self {
        let status = match model {
            Model::S3511 => [0, S3511_24_HOURS],
            Model::S35180 => [S35180_24_HOURS, 0],
        };
        Self {
            model,
            lines: Lines::default(),
            step: Step::default(),
            bits: 0,
            count: 0,
            bytes: Vec::new(),
            output: true,
            status,
            alarms: [[0; 3]; 2],
            adjust: 0,
            free: 0,
        }
    }

    /// The level that the chip puts on the data line
    pub fn output(&self) -> bool {
        self.output
    }

    /// The computer changes its lines.
    pub fn set_lines(&mut self, lines: Lines) {
        let before = std::mem::replace(&mut self.lines, lines);
        if !lines.select || !before.select {
            self.step = Step::Command;
            self.bits = 0;
            self.count = 0;
            self.output = true;
            return;
        }
        match (before.clock, lines.clock) {
            (false, true) if self.step != Step::Read => self.take_bit(lines.data),
            (true, false) if self.step == Step::Read => self.send_bit(),
            _ => {}
        }
    }

    fn take_bit(&mut self, data: bool) {
        self.bits |= u8::from(data) << self.count;
        self.count += 1;
        if self.count < 8 {
            return;
        }
        let byte = std::mem::take(&mut self.bits);
        self.count = 0;
        match self.step {
            Step::Command => self.begin(byte),
            Step::Write(register) => {
                self.bytes.push(byte);
                if self.bytes.len() == self.length(register) {
                    self.write(register);
                    self.step = Step::Done;
                }
            }
            Step::Read | Step::Done => {}
        }
    }

    fn send_bit(&mut self) {
        let byte = self.bytes.first().copied().unwrap_or(0xFF);
        self.output = byte >> self.count & 1 != 0;
        self.count += 1;
        if self.count == 8 {
            self.count = 0;
            if !self.bytes.is_empty() {
                self.bytes.remove(0);
            }
        }
    }

    fn begin(&mut self, byte: u8) {
        // Some programs send it from the other end
        let byte = match byte {
            _ if byte & 0x0F == 0x06 => byte,
            _ if byte >> 4 == 0x06 => byte.reverse_bits(),
            _ => {
                log(LogCategory::Bus, LogLevel::Warn, || {
                    format!("Clock: {byte:02X} is not a command")
                });
                self.step = Step::Done;
                return;
            }
        };
        let register = byte >> 4 & 7;
        self.bytes.clear();
        self.step = if self.model == Model::S3511 && register == command::STATUS_1 {
            self.status = [0; 2];
            Step::Done
        } else if byte & 0x80 != 0 {
            self.bytes = self.read(register, Local::now().naive_local());
            Step::Read
        } else if self.length(register) == 0 {
            Step::Done
        } else {
            Step::Write(register)
        };
    }

    /// Bytes of a register
    fn length(&self, register: u8) -> usize {
        match (register, self.model) {
            (command::DATE_AND_TIME, _) => 7,
            (command::TIME, _) => 3,
            (command::STATUS_2, _) => 1,
            (_, Model::S3511) => 0,
            // An alarm at a time, or a frequency
            (command::ALARM_1, _) if self.status[1] & 0x0F != 4 => 1,
            (command::ALARM_1 | command::ALARM_2, _) => 3,
            _ => 1,
        }
    }

    fn read(&mut self, register: u8, now: NaiveDateTime) -> Vec<u8> {
        let mut bytes = match register {
            command::STATUS_1 => {
                let status = self.status[0];
                // What has happened is told once
                self.status[0] &= 0x0F;
                vec![status]
            }
            command::STATUS_2 => vec![self.status[1]],
            command::DATE_AND_TIME => {
                let mut bytes = vec![
                    bcd(now.year().rem_euclid(100) as u32),
                    bcd(now.month()),
                    bcd(now.day()),
                    now.weekday().num_days_from_sunday() as u8,
                ];
                bytes.extend(self.time(now));
                bytes
            }
            command::TIME => self.time(now).to_vec(),
            command::ALARM_1 => self.alarms[0].to_vec(),
            command::ALARM_2 => self.alarms[1].to_vec(),
            command::ADJUST => vec![self.adjust],
            _ => vec![self.free],
        };
        bytes.truncate(self.length(register));
        bytes
    }

    fn time(&self, now: NaiveDateTime) -> [u8; 3] {
        let has_24_hours = match self.model {
            Model::S3511 => self.status[1] & S3511_24_HOURS != 0,
            Model::S35180 => self.status[0] & S35180_24_HOURS != 0,
        };
        let is_afternoon = now.hour() >= 12;
        let hour = match (has_24_hours, self.model) {
            (true, Model::S3511) => bcd(now.hour()),
            (true, Model::S35180) => bcd(now.hour()) | u8::from(is_afternoon) << 6,
            (false, Model::S3511) => bcd(now.hour() % 12) | u8::from(is_afternoon) << 7,
            (false, Model::S35180) => bcd(now.hour() % 12) | u8::from(is_afternoon) << 6,
        };
        [hour, bcd(now.minute()), bcd(now.second())]
    }

    fn write(&mut self, register: u8) {
        let first = self.bytes[0];
        match (register, self.model) {
            (command::STATUS_1, _) if first & 1 != 0 => *self = Self::new(self.model),
            (command::STATUS_1, _) => self.status[0] = self.status[0] & 0xF0 | first & 0x0E,
            (command::STATUS_2, _) => self.status[1] = first,
            (command::ALARM_1, _) => {
                self.alarms[0][..self.bytes.len()].copy_from_slice(&self.bytes)
            }
            (command::ALARM_2, _) => {
                self.alarms[1][..self.bytes.len()].copy_from_slice(&self.bytes)
            }
            (command::ADJUST, _) => self.adjust = first,
            (command::FREE, _) => self.free = first,
            // The clock shows the time of the host, whatever a program sets.
            _ => {}
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn lines(clock: bool, data: bool) -> Lines {
        Lines {
            select: true,
            clock,
            data,
        }
    }

    fn send(rtc: &mut SeikoRtc, byte: u8) {
        for bit in 0..8 {
            let data = byte >> bit & 1 != 0;
            rtc.set_lines(lines(false, data));
            rtc.set_lines(lines(true, data));
        }
    }

    fn receive(rtc: &mut SeikoRtc) -> u8 {
        (0..8).fold(0, |byte, bit| {
            rtc.set_lines(lines(false, false));
            rtc.set_lines(lines(true, false));
            byte | u8::from(rtc.output()) << bit
        })
    }

    fn start(rtc: &mut SeikoRtc, command: u8) {
        rtc.set_lines(Lines::default());
        rtc.set_lines(Lines {
            clock: true,
            ..Lines::default()
        });
        rtc.set_lines(lines(true, false));
        send(rtc, command);
    }

    fn afternoon() -> NaiveDateTime {
        let date = chrono::NaiveDate::from_ymd_opt(2026, 12, 27).unwrap();
        date.and_hms_opt(18, 5, 9).unwrap()
    }

    #[test]
    fn date_and_time() {
        let mut gba = SeikoRtc::new(Model::S3511);
        let date = [0x26, 0x12, 0x27, 0, 0x18, 0x05, 0x09];
        assert_eq!(gba.read(command::DATE_AND_TIME, afternoon()), date);
        gba.status[1] = 0;
        assert_eq!(gba.read(command::TIME, afternoon()), [0x86, 0x05, 0x09]);
        let mut ds = SeikoRtc::new(Model::S35180);
        assert_eq!(ds.read(command::TIME, afternoon()), [0x58, 0x05, 0x09]);
    }

    #[test]
    fn commands_on_the_lines() {
        for model in [Model::S3511, Model::S35180] {
            let mut rtc = SeikoRtc::new(model);
            // Status register 2, from both ends of the byte
            start(&mut rtc, 0x46);
            send(&mut rtc, 0x40);
            start(&mut rtc, 0xC6);
            assert_eq!(receive(&mut rtc), 0x40);
            start(&mut rtc, 0x63);
            assert_eq!(receive(&mut rtc), 0x40);

            start(&mut rtc, 0xA6);
            let date: Vec<u8> = (0..7).map(|_| receive(&mut rtc)).collect();
            assert!((1..=0x12).contains(&date[1]) && (1..=0x31).contains(&date[2]));
            assert!(date[3] < 7 && date[5] < 0x60 && date[6] < 0x60);

            // Not a command
            start(&mut rtc, 0xFF);
            assert_eq!(receive(&mut rtc), 0xFF);
        }
    }

    #[test]
    fn reset() {
        let mut rtc = SeikoRtc::new(Model::S3511);
        start(&mut rtc, 0x06);
        start(&mut rtc, 0xC6);
        assert_eq!(receive(&mut rtc), 0);
    }
}

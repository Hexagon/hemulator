//! HuC3: banks, a clock with an alarm, a speaker and an infrared port
//!
//! The clock is a small processor with 256 nibbles of memory. The game sends
//! commands to it.

use serde::{Deserialize, Serialize};

const MINUTES_PER_DAY: u16 = 1440;

/// What is behind the RAM area
mod mode {
    pub const RAM: u8 = 0x0A;
    pub const COMMAND: u8 = 0x0B;
    pub const RESPONSE: u8 = 0x0C;
    pub const READY: u8 = 0x0D;
    pub const INFRARED: u8 = 0x0E;
}

/// Places in the memory: the time as it is read and written, and the time that
/// runs. Three nibbles for the minutes, three for the days
const TIME: usize = 0x00;
const RUNNING_TIME: usize = 0x10;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Huc3 {
    pub bank: u8,
    pub ram_bank: u8,
    pub mode: u8,
    seconds: u8,
    /// Last command, with its operand in the lower half
    command: u8,
    response: u8,
    address: u8,
    #[serde(with = "emu_core::serde_state::blob")]
    memory: Vec<u8>,
}

impl Huc3 {
    pub fn new() -> Self {
        Self {
            bank: 1,
            ram_bank: 0,
            mode: 0,
            seconds: 0,
            command: 0,
            response: 0,
            address: 0,
            memory: vec![0; 256],
        }
    }

    pub fn is_ram_writable(&self) -> bool {
        self.mode == mode::RAM
    }

    /// Read a register. None for the RAM
    pub fn read(&self) -> Option<u8> {
        match self.mode {
            0 | mode::RAM => None,
            mode::RESPONSE => Some(0x80 | self.command & 0x70 | self.response),
            mode::READY => Some(0xFF),
            mode::INFRARED => Some(0xC0),
            _ => Some(0xFF),
        }
    }

    /// Write to a register. True if the memory has changed.
    pub fn write(&mut self, val: u8) -> bool {
        match self.mode {
            mode::COMMAND => self.command = val & 0x7F,
            // The flag for being ready is cleared to start the command.
            mode::READY if val & 1 == 0 => return self.execute(),
            _ => {}
        }
        false
    }

    fn execute(&mut self) -> bool {
        let operand = self.command & 15;
        let address = self.address as usize;
        match self.command >> 4 {
            1 => self.response = self.memory[address],
            3 => self.memory[address] = operand,
            4 => self.address = self.address & 0xF0 | operand,
            5 => self.address = self.address & 0x0F | operand << 4,
            6 => {
                match operand {
                    0 => self
                        .memory
                        .copy_within(RUNNING_TIME..RUNNING_TIME + 7, TIME),
                    1 => self.memory.copy_within(TIME..TIME + 7, RUNNING_TIME),
                    2 => self.response = 1,
                    _ => {}
                }
                return operand == 1;
            }
            _ => return false,
        }
        if matches!(self.command >> 4, 1 | 3) {
            self.address = self.address.wrapping_add(1);
        }
        self.command >> 4 == 3
    }

    fn number(&self, place: usize) -> u16 {
        let nibbles = &self.memory[place..place + 3];
        nibbles
            .iter()
            .rev()
            .fold(0, |sum, &nibble| sum << 4 | nibble as u16 & 15)
    }

    fn set_number(&mut self, place: usize, val: u16) {
        for n in 0..3 {
            self.memory[place + n] = (val >> (4 * n)) as u8 & 15;
        }
    }

    pub fn count_second(&mut self) {
        self.advance(1);
    }

    fn advance(&mut self, seconds: u64) {
        let seconds = self.seconds as u64 + seconds;
        self.seconds = (seconds % 60) as u8;
        let minutes = self.number(RUNNING_TIME) as u64 + seconds / 60;
        let days = self.number(RUNNING_TIME + 3) as u64 + minutes / MINUTES_PER_DAY as u64;
        self.set_number(RUNNING_TIME, (minutes % MINUTES_PER_DAY as u64) as u16);
        self.set_number(RUNNING_TIME + 3, days as u16 & 0xFFF);
    }

    /// The end of a save file: the time, the seconds and the memory
    pub fn save(&self, now: u64) -> impl Iterator<Item = u8> + '_ {
        let start = now.to_le_bytes().into_iter().chain([self.seconds]);
        start.chain(self.memory.iter().copied())
    }

    pub fn load(&mut self, data: &[u8], now: u64) {
        let Some((time, rest)) = data.split_first_chunk::<8>() else {
            return;
        };
        if rest.len() < 257 {
            return;
        }
        self.seconds = rest[0] % 60;
        self.memory.copy_from_slice(&rest[1..257]);
        self.advance(now.saturating_sub(u64::from_le_bytes(*time)));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn command(huc3: &mut Huc3, val: u8) -> u8 {
        huc3.mode = mode::COMMAND;
        huc3.write(val);
        huc3.mode = mode::READY;
        huc3.write(0xFE);
        huc3.mode = mode::RESPONSE;
        huc3.read().unwrap() & 15
    }

    #[test]
    fn time_is_set_and_read() {
        let mut huc3 = Huc3::new();
        // 23:59 on day 7
        for val in [0x40, 0x50, 0x3F, 0x39, 0x35, 0x37, 0x30, 0x30, 0x61] {
            command(&mut huc3, val);
        }
        let saved: Vec<u8> = huc3.save(100).collect();
        let mut huc3 = Huc3::new();
        huc3.load(&saved, 100 + 60);
        command(&mut huc3, 0x60);
        command(&mut huc3, 0x40);
        let nibbles = [(); 6].map(|()| command(&mut huc3, 0x10));
        assert_eq!(nibbles, [0, 0, 0, 8, 0, 0]);
    }
}

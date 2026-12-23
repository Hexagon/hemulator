//! Serial EEPROM 93LC56 of the MBC7, with 128 words

use serde::{Deserialize, Serialize};

const DATA_OUT: u8 = 0x01;
const DATA_IN: u8 = 0x02;
const CLOCK: u8 = 0x40;
const SELECT: u8 = 0x80;

/// Bits of a command after the start bit: two for the operation, eight for the
/// address
const COMMAND_BITS: u8 = 10;

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
enum Phase {
    /// Waits for the start bit
    #[default]
    Idle,
    Command,
    /// Sends a word
    Read,
    /// Receives a word, for one address or for all of them
    Write {
        is_all: bool,
    },
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Eeprom {
    #[serde(with = "emu_core::serde_state::blob")]
    words: Vec<u16>,
    pins: u8,
    output: bool,
    phase: Phase,
    shift: u16,
    count: u8,
    address: u8,
    is_writable: bool,
}

impl Default for Eeprom {
    fn default() -> Self {
        Self {
            words: vec![0xFFFF; 128],
            pins: 0,
            output: true,
            phase: Phase::Idle,
            shift: 0,
            count: 0,
            address: 0,
            is_writable: false,
        }
    }
}

impl Eeprom {
    pub fn read(&self) -> u8 {
        self.pins & (SELECT | CLOCK | DATA_IN) | if self.output { DATA_OUT } else { 0 }
    }

    /// Set the pins. True if the contents have changed.
    pub fn write(&mut self, val: u8) -> bool {
        let is_rising = val & !self.pins & CLOCK != 0;
        self.pins = val;
        if val & SELECT == 0 {
            self.phase = Phase::Idle;
            self.output = true;
            return false;
        }
        is_rising && self.clock(val & DATA_IN != 0)
    }

    fn clock(&mut self, input: bool) -> bool {
        self.shift = self.shift << 1 | input as u16;
        self.count += 1;
        match self.phase {
            Phase::Idle => {
                if input {
                    self.enter(Phase::Command);
                }
                false
            }
            Phase::Command => {
                if self.count == COMMAND_BITS {
                    return self.execute();
                }
                false
            }
            Phase::Read => {
                // The next words follow without a command.
                let word = self.words[self.address as usize];
                self.output = word >> (16 - self.count) & 1 != 0;
                if self.count == 16 {
                    self.count = 0;
                    self.address = (self.address + 1) & 0x7F;
                }
                false
            }
            Phase::Write { is_all } => {
                if self.count < 16 {
                    return false;
                }
                let val = self.shift;
                self.enter(Phase::Idle);
                self.output = true;
                if is_all {
                    self.fill(val)
                } else {
                    self.store(self.address, val)
                }
            }
        }
    }

    fn enter(&mut self, phase: Phase) {
        self.phase = phase;
        self.count = 0;
    }

    fn execute(&mut self) -> bool {
        self.address = self.shift as u8 & 0x7F;
        let operation = self.shift >> 8 & 3;
        self.enter(Phase::Idle);
        match (operation, self.shift >> 6 & 3) {
            (2, _) => {
                self.output = false;
                self.enter(Phase::Read);
            }
            (1, _) => self.enter(Phase::Write { is_all: false }),
            (3, _) => return self.store(self.address, 0xFFFF),
            (_, 1) => self.enter(Phase::Write { is_all: true }),
            (_, 2) => return self.fill(0xFFFF),
            (_, enable) => self.is_writable = enable == 3,
        }
        false
    }

    fn store(&mut self, address: u8, val: u16) -> bool {
        if self.is_writable {
            self.words[address as usize] = val;
        }
        self.is_writable
    }

    fn fill(&mut self, val: u16) -> bool {
        if self.is_writable {
            self.words.fill(val);
        }
        self.is_writable
    }

    /// Contents for the save file, upper bytes first
    pub fn save(&self) -> impl Iterator<Item = u8> + '_ {
        self.words.iter().flat_map(|word| word.to_be_bytes())
    }

    pub fn load(&mut self, data: &[u8]) {
        for (word, bytes) in self.words.iter_mut().zip(data.as_chunks::<2>().0) {
            *word = u16::from_be_bytes(*bytes);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn send(eeprom: &mut Eeprom, bits: u32, count: u32) -> u32 {
        let mut received = 0;
        for n in (0..count).rev() {
            let data = SELECT | if bits >> n & 1 != 0 { DATA_IN } else { 0 };
            eeprom.write(data);
            eeprom.write(data | CLOCK);
            received = received << 1 | (eeprom.read() & DATA_OUT) as u32;
        }
        received
    }

    #[test]
    fn writes_only_when_enabled() {
        let mut eeprom = Eeprom::default();
        let command = |eeprom: &mut Eeprom, bits, count| {
            let received = send(eeprom, bits, count);
            eeprom.write(0);
            received
        };
        command(&mut eeprom, 0b101 << 24 | 0x12 << 16 | 0x1234, 27);
        assert_eq!(eeprom.words[0x12], 0xFFFF);
        command(&mut eeprom, 0b100_1100_0000, 11);
        command(&mut eeprom, 0b101 << 24 | 0x12 << 16 | 0x1234, 27);
        assert_eq!(eeprom.words[0x12], 0x1234);
        let received = command(&mut eeprom, (0b110 << 8 | 0x12) << 16, 27);
        assert_eq!(received & 0xFFFF, 0x1234);
        command(&mut eeprom, 0b111 << 8 | 0x12, 11);
        assert_eq!(eeprom.words[0x12], 0xFFFF);
    }
}

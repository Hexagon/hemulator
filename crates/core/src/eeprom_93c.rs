//! Serial EEPROMs of the 93C family with a Microwire bus, organized in words
//! of 16 bits: 93C46, 93C56, 93C66, 93C76 and 93C86
//!
//! A command is a start bit, two bits for the operation and the address,
//! clocked in with the upper bits first. Writes take no time here, so the chip
//! is always ready.
//!
//! # References
//!
//! - Microchip, "93LC46/56/66 1K/2K/4K Microwire Serial EEPROM" (DS11168)
//! - STMicroelectronics, "M93C86, M93C76, M93C66, M93C56, M93C46" (4997)

use serde::{Deserialize, Serialize};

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

/// An EEPROM chip
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Eeprom93c {
    #[serde(with = "crate::serde_state::blob")]
    words: Vec<u16>,
    #[serde(default)]
    clock: bool,
    output: bool,
    phase: Phase,
    shift: u16,
    count: u8,
    address: u16,
    is_writable: bool,
}

impl Eeprom93c {
    /// An erased chip with a number of words, which is a power of two
    fn new(words: usize) -> Self {
        Self {
            words: vec![0xFFFF; words],
            clock: false,
            output: true,
            phase: Phase::Idle,
            shift: 0,
            count: 0,
            address: 0,
            is_writable: false,
        }
    }

    /// 93C46: 64 words
    pub fn new_93c46() -> Self {
        Self::new(64)
    }

    /// 93C56: 128 words
    pub fn new_93c56() -> Self {
        Self::new(128)
    }

    /// 93C86: 1024 words
    pub fn new_93c86() -> Self {
        Self::new(1024)
    }

    /// Bits of the address in a command. Chips come in pairs with commands of
    /// the same length, so the smaller one ignores the first bit.
    fn address_bits(&self) -> u32 {
        self.words.len().ilog2().next_multiple_of(2)
    }

    /// Level of the data output
    pub fn output(&self) -> bool {
        self.output
    }

    /// Set the inputs: chip select, clock and data. True if the contents have
    /// changed.
    pub fn set_pins(&mut self, select: bool, clock: bool, data: bool) -> bool {
        let is_rising = clock && !self.clock;
        self.clock = clock;
        if !select {
            self.phase = Phase::Idle;
            self.output = true;
            return false;
        }
        is_rising && self.clock(data)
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
                if self.count as u32 == self.address_bits() + 2 {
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
                    self.address = (self.address + 1) & (self.words.len() - 1) as u16;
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
        self.address = self.shift & (self.words.len() - 1) as u16;
        let operation = self.shift >> self.address_bits() & 3;
        self.enter(Phase::Idle);
        match (operation, self.shift >> (self.address_bits() - 2) & 3) {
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

    fn store(&mut self, address: u16, val: u16) -> bool {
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

    /// Send one command, and return what came out during its last 16 bits.
    fn command(eeprom: &mut Eeprom93c, bits: u32, count: u32) -> u16 {
        let mut received = 0;
        for n in (0..count).rev() {
            let data = bits >> n & 1 != 0;
            eeprom.set_pins(true, false, data);
            eeprom.set_pins(true, true, data);
            received = received << 1 | eeprom.output() as u16;
        }
        eeprom.set_pins(false, false, false);
        received
    }

    #[test]
    fn writes_only_when_enabled() {
        for (mut eeprom, bits) in [(Eeprom93c::new_93c56(), 8), (Eeprom93c::new_93c86(), 10)] {
            let write = (0b101 << bits | 0x12) << 16 | 0x1234;
            let read = (0b110 << bits | 0x12) << 16;
            let length = bits + 3;
            command(&mut eeprom, write, length + 16);
            assert_eq!(command(&mut eeprom, read, length + 16), 0xFFFF);
            command(&mut eeprom, 0b10011 << (bits - 2), length);
            command(&mut eeprom, write, length + 16);
            assert_eq!(command(&mut eeprom, read, length + 16), 0x1234);
            command(&mut eeprom, 0b111 << bits | 0x12, length);
            assert_eq!(command(&mut eeprom, read, length + 16), 0xFFFF);
        }
    }

    #[test]
    fn the_last_word_has_its_own_address() {
        let mut eeprom = Eeprom93c::new_93c86();
        command(&mut eeprom, 0b10011 << 8, 13);
        command(&mut eeprom, (0b101 << 10 | 0x3FF) << 16 | 0xABCD, 29);
        assert_eq!(eeprom.save().skip(2046).collect::<Vec<_>>(), [0xAB, 0xCD]);
        let mut copy = Eeprom93c::new_93c86();
        copy.load(&eeprom.save().collect::<Vec<_>>());
        assert_eq!(copy.words, eeprom.words);
    }
}

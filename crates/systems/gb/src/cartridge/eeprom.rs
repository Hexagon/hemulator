//! Serial EEPROM 93LC56 of the MBC7, with 128 words

use emu_core::eeprom_93c::Eeprom93c;
use serde::{Deserialize, Serialize};

const DATA_OUT: u8 = 0x01;
const DATA_IN: u8 = 0x02;
const CLOCK: u8 = 0x40;
const SELECT: u8 = 0x80;

/// The chip and the register with its pins
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Eeprom {
    #[serde(flatten)]
    chip: Eeprom93c,
    pins: u8,
}

impl Default for Eeprom {
    fn default() -> Self {
        Self {
            chip: Eeprom93c::new_93c56(),
            pins: 0,
        }
    }
}

impl Eeprom {
    pub fn read(&self) -> u8 {
        self.pins & (SELECT | CLOCK | DATA_IN) | if self.chip.output() { DATA_OUT } else { 0 }
    }

    /// Set the pins. True if the contents have changed.
    pub fn write(&mut self, val: u8) -> bool {
        self.pins = val;
        let [select, clock, data] = [SELECT, CLOCK, DATA_IN].map(|pin| val & pin != 0);
        self.chip.set_pins(select, clock, data)
    }

    /// Contents for the save file, upper bytes first
    pub fn save(&self) -> impl Iterator<Item = u8> + '_ {
        self.chip.save()
    }

    pub fn load(&mut self, data: &[u8]) {
        self.chip.load(data);
    }
}

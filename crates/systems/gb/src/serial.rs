//! Serial port
//!
//! The clock comes from the divider, like the one of the timer. Nothing is
//! connected, so ones are received, and a transfer with the clock of the other
//! side never ends.

use serde::{Deserialize, Serialize};

const START: u8 = 0x80;
const FAST: u8 = 0x02;
const OWN_CLOCK: u8 = 0x01;

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct Serial {
    data: u8,
    control: u8,
    bits_left: u8,
    /// What was sent and not yet taken by [`Serial::take_output`]
    #[serde(skip)]
    output: Vec<u8>,
    /// Byte that is on its way
    sent: u8,
}

/// Longest output that is kept while nobody takes it
const MAX_OUTPUT: usize = 0x10000;

impl Serial {
    /// Run while the clocks of the divider go from `before` to `after`. True if
    /// an interrupt is requested.
    #[inline]
    pub fn tick(&mut self, before: u16, after: u16) -> bool {
        const RUNNING: u8 = START | OWN_CLOCK;
        if self.control & RUNNING != RUNNING {
            return false;
        }
        let bit = if self.control & FAST != 0 { 3 } else { 8 };
        if before & !after & 1 << bit == 0 {
            return false;
        }
        self.data = self.data << 1 | 1;
        self.bits_left -= 1;
        if self.bits_left > 0 {
            return false;
        }
        self.control &= !START;
        if self.output.len() < MAX_OUTPUT {
            self.output.push(self.sent);
        }
        true
    }

    /// Everything that was sent since the last call
    pub fn take_output(&mut self) -> Vec<u8> {
        std::mem::take(&mut self.output)
    }

    pub fn read(&self, address: u16, is_color: bool) -> u8 {
        if address & 1 != 0 {
            self.data
        } else if is_color {
            0x7C | self.control
        } else {
            0x7E | self.control
        }
    }

    pub fn write(&mut self, address: u16, val: u8, is_color: bool) {
        if address & 1 != 0 {
            self.data = val;
            return;
        }
        let mask = START | OWN_CLOCK | if is_color { FAST } else { 0 };
        self.control = val & mask;
        if val & START != 0 {
            self.bits_left = 8;
            self.sent = self.data;
        }
    }
}

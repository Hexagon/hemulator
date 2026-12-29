//! The data channel of a monitor (VESA DDC2B): a memory with the monitor's
//! description (EDID) on an I2C bus of two lines
//!
//! [`Ddc::set_lines`] takes the levels that the display adapter gives the
//! lines, and [`Ddc::data`] is what it reads back. A line is low when either
//! side pulls it down.
//!
//! References: VESA Display Data Channel Standard, version 3; VESA Enhanced
//! EDID Standard, release A, revision 1; NXP UM10204, I2C-bus specification.

use serde::{Deserialize, Serialize};

/// Size of a description without extensions
pub const EDID_SIZE: usize = 128;

/// Address of the memory on the bus
const ADDRESS: u8 = 0x50;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
enum Phase {
    /// Nobody talks to the monitor
    #[default]
    Idle,
    Address,
    /// The next byte says where to read
    Offset,
    /// Bytes that would be written; the memory cannot be
    Write,
    Read,
}

/// The monitor's end of the channel
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Ddc {
    clock: bool,
    data: bool,
    /// The monitor pulls the data line down
    pulls: bool,
    phase: Phase,
    shift: u8,
    /// Clock pulses since the byte began; the ninth acknowledges
    bits: u8,
    offset: u8,
}

impl Default for Ddc {
    fn default() -> Self {
        Self {
            clock: true,
            data: true,
            pulls: false,
            phase: Phase::Idle,
            shift: 0,
            bits: 0,
            offset: 0,
        }
    }
}

impl Ddc {
    /// The adapter lets go of a line (true) or pulls it down (false)
    pub fn set_lines(&mut self, clock: bool, data: bool) {
        let rises = clock && !self.clock;
        let falls = !clock && self.clock;
        if clock && self.clock && data != self.data {
            // Data changes while the clock is high: start if it falls, or stop
            self.phase = if data { Phase::Idle } else { Phase::Address };
            self.bits = 0;
            self.pulls = false;
        }
        self.clock = clock;
        self.data = data;
        if self.phase == Phase::Idle {
            self.pulls = false;
        } else if rises {
            self.clock_rises();
        } else if falls {
            self.clock_falls();
        }
    }

    /// Level of the data line
    pub fn data(&self) -> bool {
        self.data && !self.pulls
    }

    /// Level of the clock line. The monitor never holds it.
    pub fn clock(&self) -> bool {
        self.clock
    }

    fn clock_rises(&mut self) {
        if self.phase != Phase::Read {
            if self.bits < 8 {
                self.shift = self.shift << 1 | self.data as u8;
            }
        } else if self.bits == 8 && self.data {
            // Not acknowledged: that was the last byte
            self.phase = Phase::Idle;
        }
        self.bits += 1;
    }

    fn clock_falls(&mut self) {
        let reading = self.phase == Phase::Read;
        match self.bits {
            8 if reading => self.pulls = false,
            8 => {
                self.pulls = self.phase != Phase::Address || self.shift >> 1 == ADDRESS;
                if !self.pulls {
                    self.phase = Phase::Idle;
                }
            }
            9.. => {
                self.bits = 0;
                self.pulls = false;
                self.phase = match self.phase {
                    Phase::Address if self.shift & 1 != 0 => Phase::Read,
                    Phase::Address => Phase::Offset,
                    Phase::Offset => {
                        self.offset = self.shift;
                        Phase::Write
                    }
                    phase => phase,
                };
                if self.phase == Phase::Read {
                    self.shift = monitor()[self.offset as usize % EDID_SIZE];
                    self.offset = self.offset.wrapping_add(1);
                    self.pulls = self.shift & 0x80 == 0;
                }
            }
            bits if reading => self.pulls = self.shift << bits & 0x80 == 0,
            _ => {}
        }
    }
}

/// Description of the monitor of the emulated computers: a CRT that shows
/// everything up to 1600x1200 at 75 Hz
pub fn monitor() -> [u8; EDID_SIZE] {
    let mut edid = [0; EDID_SIZE];
    edid[1..7].fill(0xFF);
    // Manufacturer "HEM" as three letters of five bits, product 1
    edid[8..10].copy_from_slice(&(8u16 << 10 | 5 << 5 | 13).to_be_bytes());
    edid[10] = 1;
    // Made in week 1 of 2001; EDID 1.3
    edid[16..20].copy_from_slice(&[1, 11, 1, 3]);
    // Analog, 36x27 cm, gamma 2.2; power management, RGB, the first detailed
    // timing is the best one, any timing in the range
    edid[20..25].copy_from_slice(&[0x08, 36, 27, 120, 0xEB]);
    // Colors of sRGB phosphors
    edid[25..35].copy_from_slice(&[0xEE, 0x91, 0xA3, 0x54, 0x4C, 0x99, 0x26, 0x0F, 0x50, 0x54]);
    // 640x480, 800x600, 1024x768 and 1280x1024, at the usual rates
    edid[35..38].copy_from_slice(&[0xBF, 0xEF, 0x80]);
    let standard = [
        [0x61, 0x59], // 1024x768 at 85 Hz
        [0x71, 0x4F], // 1152x864 at 75 Hz
        [0x81, 0x80], // 1280x1024 at 60 Hz
        [0x81, 0x99], // 1280x1024 at 85 Hz
        [0xA9, 0x40], // 1600x1200 at 60 Hz
        [0xA9, 0x4F], // 1600x1200 at 75 Hz
        [0x01, 0x01],
        [0x01, 0x01],
    ];
    edid[38..54].copy_from_slice(standard.as_flattened());
    // 1024x768 at 60 Hz: 65 MHz, 1344 by 806 in total
    edid[54..72].copy_from_slice(&[
        0x64, 0x19, 0x00, 0x40, 0x41, 0x00, 0x26, 0x30, 0x18, 0x88, 0x36, 0x00, 0x68, 0x0E, 0x11,
        0x00, 0x00, 0x18,
    ]);
    // 50 to 160 Hz, 30 to 107 kHz, up to 230 MHz
    edid[72..90].copy_from_slice(&[
        0, 0, 0, 0xFD, 0, 50, 160, 30, 107, 23, 0, 0x0A, 0x20, 0x20, 0x20, 0x20, 0x20, 0x20,
    ]);
    edid[90..95].copy_from_slice(&[0, 0, 0, 0xFC, 0]);
    edid[95..108].copy_from_slice(b"Hemulator\n   ");
    // A dummy
    edid[108..113].copy_from_slice(&[0, 0, 0, 0x10, 0]);
    let sum = edid.iter().fold(0u8, |sum, v| sum.wrapping_add(*v));
    edid[127] = sum.wrapping_neg();
    edid
}

#[cfg(test)]
mod tests {
    use super::*;

    fn send(ddc: &mut Ddc, v: u8) -> bool {
        for bit in (0..8).rev() {
            let bit = v >> bit & 1 != 0;
            ddc.set_lines(false, bit);
            ddc.set_lines(true, bit);
        }
        ddc.set_lines(false, true);
        ddc.set_lines(true, true);
        let acknowledged = !ddc.data();
        ddc.set_lines(false, true);
        acknowledged
    }

    fn start(ddc: &mut Ddc) {
        ddc.set_lines(false, true);
        ddc.set_lines(true, true);
        ddc.set_lines(true, false);
        ddc.set_lines(false, false);
    }

    fn receive(ddc: &mut Ddc, more: bool) -> u8 {
        let mut v = 0;
        for _ in 0..8 {
            ddc.set_lines(true, true);
            v = v << 1 | ddc.data() as u8;
            ddc.set_lines(false, true);
        }
        ddc.set_lines(false, !more);
        ddc.set_lines(true, !more);
        ddc.set_lines(false, !more);
        ddc.set_lines(false, true);
        v
    }

    #[test]
    fn the_description_is_read_over_the_two_lines() {
        let mut ddc = Ddc::default();
        start(&mut ddc);
        assert!(send(&mut ddc, 0xA0));
        assert!(send(&mut ddc, 0x00));
        start(&mut ddc);
        assert!(send(&mut ddc, 0xA1));
        let read: Vec<u8> = (0..EDID_SIZE)
            .map(|i| receive(&mut ddc, i + 1 < EDID_SIZE))
            .collect();
        assert_eq!(read, monitor());
        assert_eq!(read.iter().fold(0u8, |sum, v| sum.wrapping_add(*v)), 0);
        // Another device does not answer
        start(&mut ddc);
        assert!(!send(&mut ddc, 0x42));
        assert!(!send(&mut ddc, 0xA0));
    }
}

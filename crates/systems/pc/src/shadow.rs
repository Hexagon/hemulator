//! Shadow memory: RAM behind the ROMs from C0000h to FFFFFh.
//!
//! A BIOS copies itself there, because RAM is faster and can be changed while the
//! machine starts. The host bridge decides for each part whether reads and writes
//! go to the RAM. Reads that do not go there see the ROM, and writes are lost.
//!
//! # References
//! - Intel 82441FX PMC (290549), Programmable Attribute Map registers. Those of
//!   the 430 chipsets are the same.

const SIZE: usize = 0x4_0000;
const PART: usize = 0x4000;
const PARTS: usize = SIZE / PART;

/// Bits of a part
const READ: u8 = 1;
const WRITE: u8 = 2;

#[derive(serde::Serialize, serde::Deserialize)]
pub struct ShadowMemory {
    #[serde(with = "emu_core::serde_state::blob")]
    ram: Vec<u8>,
    /// Where reads and writes of each 16 KB go
    parts: [u8; PARTS],
}

impl Default for ShadowMemory {
    fn default() -> Self {
        Self {
            ram: vec![0; SIZE],
            parts: [0; PARTS],
        }
    }
}

impl ShadowMemory {
    /// The attribute registers, PAM0 to PAM6: the upper half of the first is for
    /// the last 64 KB, and the others are for 16 KB in each half, from C0000h.
    pub fn configure(&mut self, registers: [u8; 7]) {
        for (part, attributes) in self.parts.iter_mut().enumerate() {
            let register = match part {
                0..12 => registers[1 + part / 2] >> (part % 2 * 4),
                _ => registers[0] >> 4,
            };
            *attributes = register & (READ | WRITE);
        }
    }

    /// `offset` is from C0000h.
    pub fn read(&self, offset: usize) -> Option<u8> {
        (self.parts[offset / PART] & READ != 0).then(|| self.ram[offset])
    }

    pub fn write(&mut self, offset: usize, value: u8) {
        if self.parts[offset / PART] & WRITE != 0 {
            self.ram[offset] = value;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn each_register_is_for_its_part() {
        let mut shadow = ShadowMemory::default();
        shadow.write(0x3_0000, 1);
        assert_eq!(shadow.read(0x3_0000), None);
        // Write only for the last 64 KB, read and write for CC000h, read for D0000h
        shadow.configure([0x20, 0, 0x30, 0x01, 0, 0, 0]);
        for part in 0..PARTS {
            shadow.write(part * PART, 7);
        }
        let seen: Vec<_> = (0..PARTS).map(|part| shadow.read(part * PART)).collect();
        let mut expected = [None; PARTS];
        expected[3] = Some(7);
        expected[4] = Some(0);
        assert_eq!(seen, expected);
        shadow.configure([0x10, 0, 0, 0, 0, 0, 0]);
        shadow.write(0x3_FFFF, 9);
        assert_eq!(
            (shadow.read(0x3_C000), shadow.read(0x3_FFFF)),
            (Some(7), Some(0))
        );
    }
}

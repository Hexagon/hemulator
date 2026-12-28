//! Boards on which other logic takes part in what MMC3 does: cartridges with several
//! games, where a register chooses the part of the ROMs that MMC3 sees, and copies of
//! games that hide the registers.

/// The numbers of these boards
pub const NUMBERS: [u16; 15] = [
    12, 44, 45, 49, 52, 114, 115, 121, 182, 187, 189, 205, 245, 248, 254,
];

/// The state of MMC3 that this logic needs
pub struct Chip<'a> {
    pub registers: &'a [u8; 8],
    /// The two halves of the patterns are in each other's place.
    pub is_swapped: bool,
    pub prg_size: usize,
    pub chr_size: usize,
    /// The program may write to $6000.
    pub is_open: bool,
}

#[derive(Debug, Clone, Default, serde::Serialize, serde::Deserialize)]
pub struct Outer {
    registers: [u8; 8],
}

/// Bits 0 to 5 in the opposite order
fn mirrored(value: u8) -> u8 {
    value.reverse_bits() >> 2
}

impl Outer {
    pub fn power_on(&mut self, number: u16) {
        self.registers = [0; 8];
        match number {
            45 => self.registers[2] = 0x0F,
            121 => self.registers[3] = 0x80,
            _ => {}
        }
    }

    /// The reset button brings back the menu of some.
    pub fn press_reset(&mut self, number: u16) {
        if matches!(number, 44 | 45 | 49 | 52 | 121) {
            self.power_on(number);
        }
    }

    /// Gives what MMC3 gets of a write
    pub fn write(&mut self, number: u16, address: u16, value: u8, chip: Chip) -> Option<(u16, u8)> {
        let r = &mut self.registers;
        let pass = Some((address, value));
        match (number, address) {
            (12, 0x4020..=0x5FFF) => r[0] = value,
            (44, 0xA001..=0xBFFF) if address & 1 != 0 => {
                r[0] = (value & 7).min(6);
                return pass;
            }
            // The four registers one after the other
            (45, 0x6000..=0x7FFF) if r[3] & 0x40 == 0 => {
                r[r[4] as usize & 3] = value;
                r[4] = (r[4] + 1) & 3;
            }
            (49, 0x6000..=0x7FFF) if chip.is_open => r[0] = value,
            (52, 0x6000..=0x7FFF) if chip.is_open && r[0] & 0x80 == 0 => r[0] = value,
            (114 | 182, 0x5000..=0x7FFF) => r[0] = value,
            (114 | 182, 0x8000..) => return self.write_114(address, value),
            (115 | 248, 0x5080) => r[2] = value,
            (115 | 248, 0x4100..=0x7FFF) => r[(address & 1) as usize] = value,
            (121, 0x5000..=0x5FFF) => {
                r[4] = [0x83, 0x83, 0x42, 0][value as usize & 3];
                if address & 0x180 == 0x180 {
                    r[3] = value;
                }
            }
            (121, 0x8000..=0x9FFF) => return self.write_121(address, value),
            (187, 0x5000 | 0x6000) => r[0] = value,
            (187, 0x8000) => {
                r[1] = 1;
                return pass;
            }
            (187, 0x8001) if r[1] != 1 => {}
            (189, 0x4120..=0x7FFF) => r[0] = value,
            (205, 0x6000..=0x7FFF) => r[0] = value & 3,
            (254, 0x8000) => {
                r[0] = 1;
                return pass;
            }
            (254, 0xA001) => {
                r[1] = value;
                return pass;
            }
            _ => return pass,
        }
        None
    }

    /// The registers of MMC3 are at other addresses, and their numbers are mixed up.
    fn write_114(&mut self, address: u16, value: u8) -> Option<(u16, u8)> {
        const REGISTERS: [u8; 8] = [0, 3, 1, 5, 6, 7, 2, 4];
        match address & 0xE001 {
            0x8001 => Some((0xA000, value)),
            0xA000 => {
                self.registers[1] = 1;
                let register = REGISTERS[value as usize & 7];
                Some((0x8000, value & 0xC0 | register))
            }
            0xA001 => Some((0xC000, value)),
            0xC000 => (std::mem::take(&mut self.registers[1]) != 0).then_some((0x8001, value)),
            0xC001 | 0xE000 | 0xE001 => Some((address, value)),
            _ => None,
        }
    }

    /// The program writes its last three banks bit by bit in the wrong order.
    fn write_121(&mut self, address: u16, value: u8) -> Option<(u16, u8)> {
        let r = &mut self.registers;
        let mut chooses = false;
        match address & 3 {
            3 => {
                r[5] = value;
                chooses = true;
            }
            1 => {
                r[6] = mirrored(value);
                chooses = r[7] == 0;
            }
            _ => {}
        }
        if chooses {
            let bank = r[6];
            match r[5] & 0x3F {
                0x20 | 0x29 | 0x2B | 0x3C | 0x3F => (r[7], r[0]) = (1, bank),
                0x26 => (r[7], r[0]) = (0, bank),
                0x2C => {
                    r[7] = 1;
                    if bank != 0 {
                        r[0] = bank;
                    }
                }
                0x28 => (r[7], r[1]) = (0, bank),
                0x2A => (r[7], r[2]) = (0, bank),
                0x2F => {}
                _ => r[5] = 0,
            }
        }
        Some((0x8000 | address & 1, value))
    }

    /// A read below $6000
    pub fn read(&self, number: u16, address: u16) -> Option<u8> {
        match (number, address) {
            (115 | 248, 0x5000..=0x5FFF) => Some(self.registers[2]),
            (121, 0x5000..=0x5FFF) => Some(self.registers[4]),
            (187, 0x5000..=0x5FFF) => Some([0x83, 0x83, 0x42, 0][self.registers[1] as usize & 3]),
            _ => None,
        }
    }

    /// The bits of the RAM that the program reads inverted. 254 does this until the first
    /// bank is chosen, against copies on other boards.
    pub fn ram_mask(&self, number: u16) -> u8 {
        match (number, self.registers) {
            (254, [0, mask, ..]) => mask,
            _ => 0,
        }
    }

    /// The banks of the program. In `banks` the last two are 0xFFFE and 0xFFFF.
    pub fn program(&self, number: u16, banks: [usize; 4], chip: Chip) -> [usize; 4] {
        let r = self.registers.map(usize::from);
        let first = r[0];
        let part = |mask: usize, start: usize| banks.map(|bank| bank & mask | start);
        let from = |start: usize| [start, start + 1, start + 2, start + 3];
        let twice = |start: usize| [start, start + 1, start, start + 1];
        match number {
            44 if first <= 5 => part(0x0F, first << 4),
            44 => part(0x1F, first << 4),
            45 => part(0x3F ^ r[3] & 0x3F, r[1]),
            49 if first & 1 == 0 => from((first >> 4 & 3) * 4),
            49 => part(0x0F, (first >> 6) << 4),
            52 if first & 8 != 0 => part(0x0F, (first & 7) << 4),
            52 => part(0x1F, (first & 6) << 4),
            114 | 182 if first & 0x80 != 0 => twice((first & 0xF) << 1),
            115 | 248 if first & 0x80 != 0 => {
                let bank = first & 0xF;
                if first & 0x20 != 0 {
                    from((bank & !1) << 1)
                } else {
                    twice(bank << 1)
                }
            }
            121 => {
                let half = (r[3] & 0x80) >> 2;
                let usual = part(0x1F, half);
                if r[5] & 0x3F != 0 {
                    [usual[0], r[2] | half, r[1] | half, r[0] | half]
                } else {
                    usual
                }
            }
            187 if first & 0x80 != 0 => {
                let bank = first & 0x1F;
                match first & 0x60 {
                    0x60 => from(bank & !3),
                    0x20 => from((bank & !1) << 1),
                    _ => twice(bank << 1),
                }
            }
            187 => part(0x3F, 0),
            189 => from(((first | first >> 4) & 7) << 2),
            205 if first <= 1 => part(0x1F, first << 4),
            205 => part(0x0F, first << 4),
            245 => part(0x3F, (chip.registers[0] as usize & 2) << 5),
            _ => banks,
        }
    }

    /// The banks of 1 KB of the patterns
    pub fn patterns(&self, number: u16, banks: [usize; 8], chip: Chip) -> [usize; 8] {
        let r = self.registers.map(usize::from);
        let first = r[0];
        let part = |mask: usize, start: usize| banks.map(|bank| bank & mask | start);
        // The banks of 2 KB are from the second 256 KB.
        let split = || {
            std::array::from_fn(|window| {
                let is_large = (window < 4) != chip.is_swapped;
                banks[window] | (is_large as usize) << 8
            })
        };
        match number {
            12 => std::array::from_fn(|window| {
                let bit = if window < 4 { 1 } else { 0x10 };
                banks[window] | ((first & bit != 0) as usize) << 8
            }),
            44 if first <= 5 => part(0x7F, first << 7),
            44 => part(0xFF, first << 7),
            45 if chip.chr_size > 0 => {
                part(0xFF >> (0xF - (r[2] & 0xF)), first | (r[2] & 0xF0) << 4)
            }
            49 => part(0x7F, (first >> 6) << 7),
            52 if first & 0x40 != 0 => part(0x7F, (first & 4 | first >> 4 & 3) << 7),
            52 => part(0xFF, (first & 4 | first >> 4 & 2) << 7),
            115 | 248 => part(0xFF, (r[1] & 1) << 8),
            121 if chip.prg_size == chip.chr_size => part(0xFF, (r[3] & 0x80) << 1),
            121 | 187 => split(),
            205 if first >= 2 => part(0x7F, 0x100 | (first & 1) << 7),
            205 => part(0xFF, first << 7),
            // RAM, of which only the halves can change places
            245 => std::array::from_fn(|window| window ^ (chip.is_swapped as usize) << 2),
            _ => banks,
        }
    }
}

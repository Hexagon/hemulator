//! Boards on which other logic takes part in what MMC3 does: cartridges with several
//! games, where a register chooses the part of the ROMs that MMC3 sees, and copies of
//! games that hide the registers.
//!
//! Sources: the pages "INES Mapper 012", "044", "045", "049", "052", "114", "115",
//! "121", "182", "187", "189", "205", "245", "248" and "254" of the NESdev wiki, and MAME
//! (BSD-3-Clause), src/devices/bus/nes/mmc3_clones.cpp, rexsoft.cpp and waixing.cpp,
//! copyright Fabio Priuli.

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
    submapper: u8,
    registers: [u8; 4],
    /// The register of 45 that the next write goes to
    next: u8,
    /// Banks of 121 in place of those of MMC3 at $A000, $C000 and $E000
    protected: [Option<u8>; 3],
}

/// The part of the ROMs that MMC3 sees, in banks of 8 KB and 1 KB. The masks are for
/// the lines that MMC3 still drives.
struct Block {
    prg: usize,
    prg_mask: usize,
    chr: usize,
    chr_mask: usize,
}

/// What MMC3 sees if it chooses with all bits of its registers
const WHOLE: Block = Block {
    prg: 0,
    prg_mask: 0xFF,
    chr: 0,
    chr_mask: 0xFF,
};

/// What the game reads from the protection of 121
const ANSWERS_121: [u8; 4] = [0x83, 0x83, 0x42, 0x00];

/// The boards by SuperGame have the registers of MMC3 in another order: by the lines A14,
/// A13 and A0, for submapper 0 and 1.
const ADDRESSES_114: [[u16; 8]; 2] = [
    [
        0xA001, 0xA000, 0x8000, 0xC000, 0x8001, 0xC001, 0xE000, 0xE001,
    ],
    [
        0xA001, 0x8001, 0x8000, 0xC001, 0xA000, 0xC000, 0xE000, 0xE001,
    ],
];
/// The same for the numbers of the banks
const INDICES_114: [[u8; 8]; 2] = [[0, 3, 1, 5, 6, 7, 2, 4], [0, 2, 5, 3, 6, 1, 7, 4]];

/// A bank of 16 KB twice, or a pair of them
fn nrom(bank: usize, is_pair: bool) -> [usize; 4] {
    let pair = is_pair as usize;
    let (first, second) = (bank & !pair, bank | pair);
    [first * 2, first * 2 + 1, second * 2, second * 2 + 1]
}

impl Outer {
    pub fn power_on(&mut self, number: u16, submapper: u8) {
        *self = Self {
            submapper,
            ..Self::default()
        };
        if number == 45 {
            // All of the patterns
            self.registers[2] = 0x0F;
        }
    }

    /// The reset button brings back the menu of some.
    pub fn press_reset(&mut self, number: u16) {
        self.power_on(number, self.submapper);
    }

    /// Gives what MMC3 gets of a write
    pub fn write(&mut self, number: u16, address: u16, value: u8, chip: Chip) -> Option<(u16, u8)> {
        let in_ram = (0x6000..0x8000).contains(&address);
        match number {
            12 if address & 0xE100 == 0x4100 => self.registers[0] = value,
            44 if address & 0xE001 == 0xA001 => self.registers[0] = value & 7,
            45 if address & 0xF001 == 0x6001 => self.press_reset(number),
            // Bit 6 of the last register locks all.
            45 if in_ram && self.registers[3] & 0x40 == 0 => {
                self.registers[self.next as usize & 3] = value;
                self.next = (self.next + 1) & 3;
            }
            49 if in_ram && chip.is_open => self.registers[0] = value,
            52 if in_ram && chip.is_open && self.registers[0] & 0x80 == 0 => {
                self.registers[0] = value;
            }
            114 | 182 if in_ram => self.registers[address as usize & 1] = value,
            114 | 182 if address >= 0x8000 => return Some(self.unscramble(address, value)),
            115 | 248 if in_ram && address & 3 < 2 => {
                self.registers[address as usize & 1] = value;
            }
            121 => return Some(self.write_121(address, value)),
            187 if address & 0xF001 == 0x5000 => self.registers[0] = value,
            189 if address < 0x8000 => self.registers[0] = (value >> 4 | value) & 0xF,
            205 if in_ram => self.registers[0] = value & 3,
            254 => match address & 0xE001 {
                0x8000 => self.registers[1] = 1,
                0xA001 => self.registers[0] = value,
                _ => {}
            },
            _ => {}
        }
        Some((address, value))
    }

    fn unscramble(&self, address: u16, value: u8) -> (u16, u8) {
        let order = (self.submapper == 1) as usize;
        let address = ADDRESSES_114[order][(address >> 12 & 6 | address & 1) as usize];
        if address == 0x8000 {
            let index = INDICES_114[order][value as usize & 7];
            return (address, value & 0xC0 | index);
        }
        (address, value)
    }

    /// 121 has its own way to choose banks. The value written to $8001 is used with its
    /// bits in the opposite order, as the number written to $8003 says.
    fn write_121(&mut self, address: u16, value: u8) -> (u16, u8) {
        if address & 0xF000 == 0x5000 {
            self.registers[0] = value & 3;
        }
        if address & 0xF180 == 0x5180 {
            self.registers[1] = value >> 7;
        }
        let window = |command: u8| match command {
            0x2A => Some(0),
            0x28 => Some(1),
            0x26 => Some(2),
            _ => None,
        };
        match address & 0xE003 {
            0x8001 => {
                let bank = value.reverse_bits() >> 2;
                self.registers[2] = bank;
                if let Some(window) = window(self.registers[3]) {
                    self.protected[window] = Some(bank);
                }
            }
            0x8003 => {
                let (command, bank) = (value & 0x3F, self.registers[2]);
                self.registers[3] = command;
                match command {
                    0x26 | 0x28 | 0x2A => {
                        if let Some(window) = window(command) {
                            self.protected[window] = Some(bank);
                        }
                    }
                    0x2C if bank == 0 => {}
                    0x20 | 0x29 | 0x2B | 0x2C | 0x3C | 0x3F => self.protected[2] = Some(bank),
                    0x2F => {}
                    _ => self.protected = [None; 3],
                }
                return (0x8000, value);
            }
            _ => {}
        }
        (address, value)
    }

    /// A read below $6000
    pub fn read(&self, number: u16, address: u16) -> Option<u8> {
        let is_high = address >= 0x5000;
        match number {
            // The language: Chinese on all known boards
            12 if address & 0xE100 == 0x4100 => Some(1),
            // A switch with eight positions, one for each line from A4. It is in the first.
            45 if is_high => Some((address >> 4 & 1) as u8),
            121 if is_high => Some(ANSWERS_121[self.registers[0] as usize & 3]),
            187 if is_high => Some(0x80),
            _ => None,
        }
    }

    /// The bits of the RAM that the program reads inverted. 254 does this until the first
    /// bank is chosen, against copies on other boards.
    pub fn ram_mask(&self, number: u16) -> u8 {
        match number {
            254 if self.registers[1] == 0 => self.registers[0],
            _ => 0,
        }
    }

    fn block(&self, number: u16, chip: &Chip) -> Block {
        let [first, second, third, fourth] = self.registers.map(usize::from);
        // Blocks of 128 KB, or of 256 KB where MMC3 drives one line more
        let blocks = |prg: usize, is_prg_large: bool, chr: usize, is_chr_large: bool| Block {
            prg: prg << 4,
            prg_mask: if is_prg_large { 0x1F } else { 0xF },
            chr: chr << 7,
            chr_mask: if is_chr_large { 0xFF } else { 0x7F },
        };
        match number {
            44 => {
                let game = first.min(6);
                blocks(game, game == 6, game, game == 6)
            }
            45 => Block {
                prg: (third & 0xC0) << 2 | second,
                prg_mask: !fourth & 0x3F,
                chr: (third & 0xF0) << 4 | first,
                chr_mask: 0xFF >> (!third & 0xF),
            },
            49 => blocks(first >> 6, false, first >> 6, false),
            52 => {
                let (is_prg_large, is_chr_large) = (first & 8 == 0, first & 0x40 == 0);
                let prg = first & if is_prg_large { 6 } else { 7 };
                let chr = first & 4 | first >> 4 & if is_chr_large { 2 } else { 3 };
                blocks(prg, is_prg_large, chr, is_chr_large)
            }
            205 => blocks(first, first < 2, first, first < 2),
            114 | 182 => Block {
                chr: (second & 1) << 8,
                ..WHOLE
            },
            115 | 248 => Block {
                prg: (first >> 6 & 1) << 5,
                prg_mask: 0x1F,
                chr: (second & 1) << 8,
                chr_mask: 0xFF,
            },
            // The smaller board has no line for the outer bank.
            121 if chip.prg_size > 0x40000 => Block {
                prg: second << 5,
                prg_mask: 0x1F,
                chr: second << 8,
                chr_mask: 0xFF,
            },
            // A line for the patterns goes to the program instead.
            245 => {
                let register = if chip.is_swapped { 2 } else { 0 };
                Block {
                    prg: (chip.registers[register] as usize & 2) << 5,
                    prg_mask: 0x3F,
                    ..WHOLE
                }
            }
            _ => WHOLE,
        }
    }

    /// The banks of the program. In `banks` the last two are 0xFFFE and 0xFFFF.
    pub fn program(&self, number: u16, banks: [usize; 4], chip: Chip) -> [usize; 4] {
        let register = self.registers[0] as usize;
        let is_pair = register & 0x20 != 0;
        match number {
            // The program is chosen in 32 KB.
            49 if register & 1 == 0 => {
                let bank = (register >> 6 << 2 | register >> 4 & 3) * 4;
                return [bank, bank + 1, bank + 2, bank + 3];
            }
            189 => return std::array::from_fn(|window| register * 4 + window),
            114 | 182 if register & 0x80 != 0 => return nrom(register & 0xF, is_pair),
            115 | 248 if register & 0x80 != 0 => {
                return nrom(register >> 2 & 0x10 | register & 0xF, is_pair);
            }
            187 if register & 0x80 != 0 => return nrom(register >> 1 & 0xF, is_pair),
            _ => {}
        }
        let block = self.block(number, &chip);
        let count = chip.prg_size / 0x2000;
        // The last banks are right for a ROM of any size, if it is all in one block.
        let is_whole = block.prg == 0 && count <= block.prg_mask + 1;
        let mut banks = banks.map(|bank| match bank {
            0xFFFE | 0xFFFF if is_whole => count.saturating_sub(0x10000 - bank),
            _ => block.prg | bank & block.prg_mask,
        });
        if number == 121 {
            for (bank, protected) in banks[1..].iter_mut().zip(self.protected) {
                if let Some(protected) = protected {
                    *bank = block.prg | protected as usize & 0x1F;
                }
            }
        }
        banks
    }

    /// The banks of 1 KB of the patterns
    pub fn patterns(&self, number: u16, banks: [usize; 8], chip: Chip) -> [usize; 8] {
        if number == 245 && chip.chr_size == 0 {
            // The RAM is connected to the console, not to the chip.
            return std::array::from_fn(|window| window);
        }
        let block = self.block(number, &chip);
        let register = self.registers[0] as usize;
        std::array::from_fn(|window| {
            // On these, the half of the patterns chooses the half of the ROM.
            let is_right = window >= 4;
            let half = match number {
                12 => register >> if is_right { 4 } else { 0 } & 1,
                121 if chip.prg_size <= 0x40000 => is_right as usize,
                187 => is_right as usize,
                _ => 0,
            };
            block.chr | half << 8 | banks[window] & block.chr_mask
        })
    }
}

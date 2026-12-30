//! The memory modules in the slots of the motherboard with the 440BX: SDRAM with 64
//! bits (PC100), and the EEPROM on each that describes it (serial presence detect)
//!
//! # References
//! - Intel, PC SDRAM Serial Presence Detect (SPD) Specification, revision 1.2B
//! - Intel, 82443BX data sheet (290633): at most eight rows of 128 MB, in units of
//!   8 MB

/// Slots on the board
pub const SLOTS: usize = 4;
/// The largest module, with chips of 128 Mbit on both sides
pub const LARGEST_MB: u32 = 256;

/// A module with one or two rows of the same size
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Module {
    pub rows: u32,
    pub row_mb: u32,
}

impl Module {
    fn new(mb: u32) -> Self {
        // Rows of 16, 32, 64 and 128 MB have fitting chips.
        let rows = if mb >= 32 { 2 } else { 1 };
        Self {
            rows,
            row_mb: mb / rows,
        }
    }

    pub fn mb(&self) -> u32 {
        self.rows * self.row_mb
    }

    /// Address bits for the rows and columns of a chip, and its banks
    fn geometry(&self) -> (u8, u8, u8) {
        match self.row_mb {
            ..=16 => (11, 9, 2),
            32 => (12, 8, 4),
            64 => (12, 9, 4),
            _ => (12, 10, 4),
        }
    }

    /// Size of a page for the host bridge: 0 = 2 KB, 1 = 4 KB, 2 = 8 KB
    pub fn page_size(&self) -> u8 {
        self.geometry().1 - 8
    }

    /// What the EEPROM says
    pub fn description(&self) -> Vec<u8> {
        let (rows, columns, banks) = self.geometry();
        let mut spd = vec![0; 256];
        // 128 bytes used of 256, SDRAM, and the size
        spd[..6].copy_from_slice(&[0x80, 0x08, 0x04, rows, columns, self.rows as u8]);
        // 64 bits with 3.3 V, 8 ns per clock and 6 ns to the data at CAS latency 3
        spd[6..11].copy_from_slice(&[0x40, 0x00, 0x01, 0x80, 0x60]);
        // No parity, refresh by itself every 15.6 us, chips with 8 bits
        spd[11..15].copy_from_slice(&[0x00, 0x80, 0x08, 0x00]);
        // Bursts of 1 to 8 and of a page, the banks, and CAS latencies 2 and 3
        spd[15..21].copy_from_slice(&[0x01, 0x8F, banks, 0x06, 0x01, 0x01]);
        // No buffers; precharge all, automatic precharge, write one and read many
        spd[21..23].copy_from_slice(&[0x00, 0x0E]);
        // 10 ns and 6 ns at CAS latency 2
        spd[23..25].copy_from_slice(&[0xA0, 0x60]);
        // Precharge, row to row, row to column, and the time that a row is open
        spd[27..31].copy_from_slice(&[20, 16, 20, 50]);
        // Size of a row in units of 4 MB, setup and hold times
        spd[31..36].copy_from_slice(&[(self.row_mb / 4) as u8, 0x20, 0x10, 0x20, 0x10]);
        spd[62] = 0x12;
        spd[63] = spd[..63]
            .iter()
            .fold(0, |sum: u8, byte| sum.wrapping_add(*byte));
        spd[73..91].copy_from_slice(b"HEMULATOR         ");
        // 100 MHz, the clocks that are connected, and both CAS latencies
        spd[126] = 0x64;
        spd[127] = if self.rows == 2 { 0xF7 } else { 0xA7 };
        spd
    }
}

/// The modules for `memory_kb`, from the first slot on
pub fn modules(memory_kb: u32) -> Vec<Module> {
    let mut left = memory_kb / 1024;
    let mut modules = Vec::new();
    while left > 0 && modules.len() < SLOTS {
        // The largest that is a power of two
        let mb = (1 << left.ilog2()).min(LARGEST_MB);
        modules.push(Module::new(mb));
        left -= mb;
    }
    modules
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn modules_have_the_size_that_they_say() {
        for mb in [16, 32, 64, 128, 256, 512, 768, 1024] {
            let modules = modules(mb * 1024);
            assert_eq!(modules.iter().map(Module::mb).sum::<u32>(), mb);
            for module in modules {
                let spd = module.description();
                assert_eq!(spd.len(), 256);
                let bytes = 8u64 << (spd[3] + spd[4]) << spd[17].ilog2();
                assert_eq!(bytes, (module.row_mb as u64) << 20, "{mb} MB");
                assert_eq!(spd[31] as u32 * 4, module.row_mb);
                assert!(module.row_mb <= 128 && module.row_mb.is_multiple_of(8));
                let sum = spd[..63].iter().map(|b| *b as u32).sum::<u32>();
                assert_eq!(sum as u8, spd[63]);
            }
        }
    }
}

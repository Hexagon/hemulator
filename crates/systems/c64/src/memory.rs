//! Memory map: what the PLA selects for every 4 KB page
//!
//! The PLA decides from the three lines of the processor port (LORAM, HIRAM,
//! CHAREN) and the two of the expansion port (GAME, EXROM):
//!
//! ```text
//! $0000-$0FFF  RAM (the processor port is at $0000-$0001)
//! $1000-$7FFF  RAM
//! $8000-$9FFF  RAM or cartridge ROM (ROML)
//! $A000-$BFFF  BASIC, RAM or cartridge ROM (ROMH)
//! $C000-$CFFF  RAM
//! $D000-$DFFF  I/O, character ROM or RAM
//! $E000-$FFFF  KERNAL, RAM or cartridge ROM (ROMH)
//! ```

/// What a page is connected to
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Region {
    #[default]
    Ram,
    Basic,
    Kernal,
    Characters,
    Io,
    /// Cartridge ROM at $8000
    RomLow,
    /// Cartridge ROM at $A000 or $E000
    RomHigh,
    /// Nothing answers (Ultimax mode)
    Open,
}

/// State of the lines into the PLA, `true` is high
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Lines {
    pub loram: bool,
    pub hiram: bool,
    pub charen: bool,
    pub game: bool,
    pub exrom: bool,
}

impl Lines {
    /// Only the cartridge and the I/O area answer.
    pub fn is_ultimax(self) -> bool {
        !self.game && self.exrom
    }

    /// Region that the CPU reads from, for every page
    pub fn map(self) -> [Region; 16] {
        use Region::*;
        let mut map = [Ram; 16];
        if self.is_ultimax() {
            map[1..8].fill(Open);
            map[8..10].fill(RomLow);
            map[10..13].fill(Open);
            map[13] = Io;
            map[14..].fill(RomHigh);
            return map;
        }
        let both = self.loram && self.hiram;
        if !self.exrom && both {
            map[8..10].fill(RomLow);
        }
        if !self.exrom && !self.game {
            if self.hiram {
                map[10..12].fill(RomHigh);
            }
        } else if both {
            map[10..12].fill(Basic);
        }
        if self.hiram || self.loram {
            map[13] = if self.charen {
                Io
            } else if self.hiram || self.game {
                Characters
            } else {
                Ram
            };
        }
        if self.hiram {
            map[14..].fill(Kernal);
        }
        map
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn map(port: u8, game: bool, exrom: bool) -> [Region; 16] {
        Lines {
            loram: port & 1 != 0,
            hiram: port & 2 != 0,
            charen: port & 4 != 0,
            game,
            exrom,
        }
        .map()
    }

    #[test]
    fn without_cartridge() {
        use Region::*;
        let pages = |port| {
            let m = map(port, true, true);
            assert_eq!(m[..10], [Ram; 10]);
            assert_eq!(m[12], Ram);
            (m[10], m[13], m[14])
        };
        assert_eq!(pages(7), (Basic, Io, Kernal));
        assert_eq!(pages(6), (Ram, Io, Kernal));
        assert_eq!(pages(5), (Ram, Io, Ram));
        assert_eq!(pages(4), (Ram, Ram, Ram));
        assert_eq!(pages(3), (Basic, Characters, Kernal));
        assert_eq!(pages(2), (Ram, Characters, Kernal));
        assert_eq!(pages(1), (Ram, Characters, Ram));
        assert_eq!(pages(0), (Ram, Ram, Ram));
    }

    #[test]
    fn with_cartridge() {
        use Region::*;
        let m = map(7, true, false); // 8 KB
        assert_eq!((m[8], m[10], m[14]), (RomLow, Basic, Kernal));
        let m = map(7, false, false); // 16 KB
        assert_eq!((m[8], m[10], m[14]), (RomLow, RomHigh, Kernal));
        let m = map(6, false, false);
        assert_eq!((m[8], m[10], m[14]), (Ram, RomHigh, Kernal));
        let m = map(0, false, true); // Ultimax ignores the processor port
        assert_eq!((m[1], m[8], m[13], m[15]), (Open, RomLow, Io, RomHigh));
    }
}

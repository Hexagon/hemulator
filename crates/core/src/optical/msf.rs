//! Minute:second:frame (MSF) addressing.
//!
//! A CD has 75 sectors ("frames") per second. Absolute MSF 00:02:00 is
//! logical block address (LBA) 0: the first 150 sectors are the lead-in
//! pregap of track 1.

/// Sectors per second.
pub const FRAMES_PER_SECOND: u32 = 75;
/// Sectors per minute.
pub const FRAMES_PER_MINUTE: u32 = 60 * FRAMES_PER_SECOND;
/// Offset between absolute MSF sector numbers and LBA (2 seconds).
pub const LBA_OFFSET: u32 = 150;

/// Convert a binary value (0-99) to BCD.
pub fn to_bcd(v: u8) -> u8 {
    ((v / 10) << 4) | (v % 10)
}

/// Convert BCD to binary. Invalid nibbles are taken as-is.
pub fn from_bcd(v: u8) -> u8 {
    (v >> 4) * 10 + (v & 0x0F)
}

/// Returns true if `v` is a valid BCD byte.
pub fn is_bcd(v: u8) -> bool {
    (v >> 4) < 10 && (v & 0x0F) < 10
}

/// A minute:second:frame position (binary, not BCD).
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Default, Hash)]
pub struct Msf {
    pub minute: u8,
    pub second: u8,
    pub frame: u8,
}

impl Msf {
    pub const fn new(minute: u8, second: u8, frame: u8) -> Self {
        Self {
            minute,
            second,
            frame,
        }
    }

    /// From a sector count (0 = 00:00:00), no 2-second offset.
    pub fn from_sectors(sectors: u32) -> Self {
        Self {
            minute: (sectors / FRAMES_PER_MINUTE) as u8,
            second: ((sectors / FRAMES_PER_SECOND) % 60) as u8,
            frame: (sectors % FRAMES_PER_SECOND) as u8,
        }
    }

    /// Sector count (00:00:00 = 0), no 2-second offset.
    pub fn to_sectors(self) -> u32 {
        self.minute as u32 * FRAMES_PER_MINUTE
            + self.second as u32 * FRAMES_PER_SECOND
            + self.frame as u32
    }

    /// From an LBA (LBA 0 = 00:02:00).
    pub fn from_lba(lba: u32) -> Self {
        Self::from_sectors(lba + LBA_OFFSET)
    }

    /// To an LBA (00:02:00 = LBA 0). Positions before 00:02:00 saturate to 0.
    pub fn to_lba(self) -> u32 {
        self.to_sectors().saturating_sub(LBA_OFFSET)
    }

    /// From three BCD bytes.
    pub fn from_bcd(m: u8, s: u8, f: u8) -> Self {
        Self::new(from_bcd(m), from_bcd(s), from_bcd(f))
    }

    /// As three BCD bytes.
    pub fn to_bcd(self) -> [u8; 3] {
        [to_bcd(self.minute), to_bcd(self.second), to_bcd(self.frame)]
    }

    /// Parse "MM:SS:FF" (as used in CUE sheets).
    pub fn parse(s: &str) -> Option<Self> {
        let mut it = s.trim().split(':').map(|p| p.parse::<u8>().ok());
        let m = it.next()??;
        let sec = it.next()??;
        let f = it.next()??;
        if it.next().is_some() || sec >= 60 || f >= 75 {
            return None;
        }
        Some(Self::new(m, sec, f))
    }
}

impl std::fmt::Display for Msf {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{:02}:{:02}:{:02}", self.minute, self.second, self.frame)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lba_roundtrip() {
        assert_eq!(Msf::from_lba(0), Msf::new(0, 2, 0));
        assert_eq!(Msf::new(0, 2, 16).to_lba(), 16);
        for lba in [0, 1, 74, 75, 4499, 4500, 333_000] {
            assert_eq!(Msf::from_lba(lba).to_lba(), lba);
        }
    }

    #[test]
    fn bcd() {
        assert_eq!(to_bcd(59), 0x59);
        assert_eq!(from_bcd(0x74), 74);
        assert!(is_bcd(0x99) && !is_bcd(0x1A));
        assert_eq!(Msf::from_bcd(0x01, 0x23, 0x45), Msf::new(1, 23, 45));
        assert_eq!(Msf::new(1, 23, 45).to_bcd(), [0x01, 0x23, 0x45]);
    }

    #[test]
    fn parse() {
        assert_eq!(Msf::parse("03:12:74"), Some(Msf::new(3, 12, 74)));
        assert_eq!(Msf::parse("00:60:00"), None);
        assert_eq!(Msf::parse("1:2"), None);
    }
}

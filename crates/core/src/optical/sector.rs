//! Raw CD sector layout (2352 bytes), EDC and ECC.
//!
//! | Mode            | Layout                                                        |
//! |-----------------|---------------------------------------------------------------|
//! | Audio (CD-DA)   | 2352 bytes of 16-bit stereo PCM                               |
//! | Mode 1          | sync 12, header 4, data 2048, EDC 4, zero 8, ECC 276          |
//! | Mode 2 Form 1   | sync 12, header 4, subheader 8, data 2048, EDC 4, ECC 276      |
//! | Mode 2 Form 2   | sync 12, header 4, subheader 8, data 2324, EDC 4              |
//!
//! The header holds the absolute MSF address (BCD) and the mode byte. The
//! Mode 2 subheader (file, channel, submode, coding info) appears twice.
//!
//! Reference: ECMA-130, <https://psx-spx.consoledev.net/cdromformat/>

use super::msf::Msf;

/// Raw sector size.
pub const RAW_SECTOR_SIZE: usize = 2352;
/// Stereo frames in an audio sector.
pub const AUDIO_FRAMES: usize = RAW_SECTOR_SIZE / 4;
/// User data size of Mode 1 / Mode 2 Form 1 sectors.
pub const DATA_SIZE: usize = 2048;
/// User data size of Mode 2 Form 2 sectors.
pub const FORM2_DATA_SIZE: usize = 2324;

/// Sync pattern at the start of every data sector.
pub const SYNC: [u8; 12] = [
    0x00, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0x00,
];

/// Submode bit: Form 2.
pub const SUBMODE_FORM2: u8 = 0x20;

/// Sector type, as decoded from the header.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SectorKind {
    Audio,
    Mode0,
    Mode1,
    Mode2Form1,
    Mode2Form2,
}

/// A raw 2352-byte sector.
#[derive(Clone)]
pub struct RawSector(pub [u8; RAW_SECTOR_SIZE]);

impl Default for RawSector {
    fn default() -> Self {
        Self([0; RAW_SECTOR_SIZE])
    }
}

impl std::fmt::Debug for RawSector {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "RawSector({:?})", self.kind())
    }
}

impl RawSector {
    /// Returns true if the sector starts with the data sync pattern.
    pub fn has_sync(&self) -> bool {
        self.0[..12] == SYNC
    }

    /// Header address (binary MSF), if this is a data sector.
    pub fn header_msf(&self) -> Option<Msf> {
        self.has_sync()
            .then(|| Msf::from_bcd(self.0[12], self.0[13], self.0[14]))
    }

    /// Mode byte from the header.
    pub fn mode(&self) -> u8 {
        self.0[15]
    }

    /// Write the sync pattern, the address and the mode.
    pub(super) fn set_header(&mut self, msf: Msf, mode: u8) {
        self.0[..12].copy_from_slice(&SYNC);
        let [minute, second, frame] = msf.to_bcd();
        self.0[12..16].copy_from_slice(&[minute, second, frame, mode]);
    }

    /// Mode 2 subheader: file, channel, submode, coding info.
    pub fn subheader(&self) -> [u8; 4] {
        [self.0[16], self.0[17], self.0[18], self.0[19]]
    }

    /// Classify the sector. Sectors without sync are audio.
    pub fn kind(&self) -> SectorKind {
        if !self.has_sync() {
            return SectorKind::Audio;
        }
        match self.mode() {
            0 => SectorKind::Mode0,
            1 => SectorKind::Mode1,
            2 if self.0[18] & SUBMODE_FORM2 != 0 => SectorKind::Mode2Form2,
            2 => SectorKind::Mode2Form1,
            _ => SectorKind::Audio,
        }
    }

    /// The user data area: 2048 bytes for Mode 1 / Form 1, 2324 for Form 2,
    /// the whole sector for audio.
    pub fn user_data(&self) -> &[u8] {
        match self.kind() {
            SectorKind::Audio => &self.0[..],
            SectorKind::Mode0 | SectorKind::Mode1 => &self.0[16..16 + DATA_SIZE],
            SectorKind::Mode2Form1 => &self.0[24..24 + DATA_SIZE],
            SectorKind::Mode2Form2 => &self.0[24..24 + FORM2_DATA_SIZE],
        }
    }

    /// Build a complete Mode 1 sector (sync, header, EDC, ECC) from 2048 bytes.
    pub fn mode1(msf: Msf, data: &[u8]) -> Self {
        let mut s = Self::default();
        s.0[..12].copy_from_slice(&SYNC);
        s.write_header(msf, 1);
        let n = data.len().min(DATA_SIZE);
        s.0[16..16 + n].copy_from_slice(&data[..n]);
        let edc = edc(&s.0[..0x810]);
        s.0[0x810..0x814].copy_from_slice(&edc.to_le_bytes());
        s.compute_ecc();
        s
    }

    /// Build a complete Mode 2 Form 1 sector from a subheader and 2048 bytes.
    pub fn mode2_form1(msf: Msf, subheader: [u8; 4], data: &[u8]) -> Self {
        let mut s = Self::default();
        s.0[..12].copy_from_slice(&SYNC);
        s.write_header(msf, 2);
        s.0[16..20].copy_from_slice(&subheader);
        s.0[20..24].copy_from_slice(&subheader);
        let n = data.len().min(DATA_SIZE);
        s.0[24..24 + n].copy_from_slice(&data[..n]);
        let edc = edc(&s.0[0x10..0x818]);
        s.0[0x818..0x81C].copy_from_slice(&edc.to_le_bytes());
        // The header is excluded from Mode 2 ECC
        let header = [s.0[12], s.0[13], s.0[14], s.0[15]];
        s.0[12..16].fill(0);
        s.compute_ecc();
        s.0[12..16].copy_from_slice(&header);
        s
    }

    fn write_header(&mut self, msf: Msf, mode: u8) {
        let [m, sec, f] = msf.to_bcd();
        self.0[12] = m;
        self.0[13] = sec;
        self.0[14] = f;
        self.0[15] = mode;
    }

    /// Compute P and Q parity over bytes 0x0C..0x8C8.
    fn compute_ecc(&mut self) {
        let tables = ecc_tables();
        // P parity: 86 columns of 24 bytes
        let (src, rest) = self.0.split_at_mut(0x81C);
        ecc_block(tables, &src[0x0C..], 86, 24, 2, 86, &mut rest[..172]);
        // Q parity: 52 diagonals of 43 bytes (covers P parity too)
        let (src, rest) = self.0.split_at_mut(0x8C8);
        ecc_block(tables, &src[0x0C..], 52, 43, 86, 88, &mut rest[..104]);
    }

    /// Check the EDC of a Mode 1 or Mode 2 Form 1/2 sector.
    pub fn edc_ok(&self) -> bool {
        let (range, at) = match self.kind() {
            SectorKind::Mode1 => (0..0x810, 0x810),
            SectorKind::Mode2Form1 => (0x10..0x818, 0x818),
            SectorKind::Mode2Form2 => (0x10..0x92C, 0x92C),
            _ => return true,
        };
        let stored = u32::from_le_bytes(self.0[at..at + 4].try_into().unwrap());
        // Form 2 EDC is optional (0 = not present)
        (self.kind() == SectorKind::Mode2Form2 && stored == 0) || edc(&self.0[range]) == stored
    }
}

/// CD-ROM EDC: CRC-32 with the reversed polynomial 0xD8018001, initial 0.
pub fn edc(data: &[u8]) -> u32 {
    static TABLE: std::sync::OnceLock<[u32; 256]> = std::sync::OnceLock::new();
    let table = TABLE.get_or_init(|| {
        let mut t = [0u32; 256];
        for (i, e) in t.iter_mut().enumerate() {
            let mut v = i as u32;
            for _ in 0..8 {
                v = if v & 1 != 0 {
                    (v >> 1) ^ 0xD801_8001
                } else {
                    v >> 1
                };
            }
            *e = v;
        }
        t
    });
    data.iter().fold(0u32, |crc, &b| {
        (crc >> 8) ^ table[((crc ^ b as u32) & 0xFF) as usize]
    })
}

/// GF(2^8) tables for the Reed-Solomon product code (polynomial 0x11D).
struct EccTables {
    /// Multiply by alpha.
    f: [u8; 256],
    /// Inverse of (x -> x ^ f[x]).
    b: [u8; 256],
}

fn ecc_tables() -> &'static EccTables {
    static T: std::sync::OnceLock<EccTables> = std::sync::OnceLock::new();
    T.get_or_init(|| {
        let mut f = [0u8; 256];
        let mut b = [0u8; 256];
        for i in 0..256usize {
            let j = ((i << 1) ^ if i & 0x80 != 0 { 0x11D } else { 0 }) as u8;
            f[i] = j;
            b[i ^ j as usize] = i as u8;
        }
        EccTables { f, b }
    })
}

/// Compute one parity block (ECMA-130 Annex A).
fn ecc_block(
    t: &EccTables,
    src: &[u8],
    major_count: usize,
    minor_count: usize,
    major_mult: usize,
    minor_inc: usize,
    dest: &mut [u8],
) {
    let size = major_count * minor_count;
    for major in 0..major_count {
        let mut index = (major >> 1) * major_mult + (major & 1);
        let mut a = 0u8;
        let mut b = 0u8;
        for _ in 0..minor_count {
            let v = src[index];
            index += minor_inc;
            if index >= size {
                index -= size;
            }
            a ^= v;
            b ^= v;
            a = t.f[a as usize];
        }
        a = t.b[(t.f[a as usize] ^ b) as usize];
        dest[major] = a;
        dest[major + major_count] = a ^ b;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn mode1_sector_layout_and_edc() {
        let data: Vec<u8> = (0..2048).map(|i| i as u8).collect();
        let s = RawSector::mode1(Msf::from_lba(16), &data);
        assert!(s.has_sync());
        assert_eq!(s.kind(), SectorKind::Mode1);
        assert_eq!(s.header_msf(), Some(Msf::new(0, 2, 16)));
        assert_eq!(s.user_data(), &data[..]);
        assert!(s.edc_ok());
        // ECC is filled in
        assert!(s.0[0x81C..].iter().any(|&b| b != 0));
    }

    #[test]
    fn mode2_form1_layout() {
        let s = RawSector::mode2_form1(Msf::from_lba(0), [1, 2, 0x08, 0], &[0xAA; 2048]);
        assert_eq!(s.kind(), SectorKind::Mode2Form1);
        assert_eq!(s.subheader(), [1, 2, 0x08, 0]);
        assert_eq!(s.user_data().len(), 2048);
        assert!(s.edc_ok());
    }

    #[test]
    fn form2_and_audio_kinds() {
        let mut s = RawSector::mode2_form1(Msf::from_lba(0), [0, 0, SUBMODE_FORM2, 0], &[]);
        assert_eq!(s.kind(), SectorKind::Mode2Form2);
        assert_eq!(s.user_data().len(), FORM2_DATA_SIZE);
        s.0[0] = 0x12;
        assert_eq!(s.kind(), SectorKind::Audio);
    }

    #[test]
    fn edc_known_value() {
        // EDC of an all-zero buffer is 0; one byte changes it.
        assert_eq!(edc(&[0; 16]), 0);
        assert_ne!(edc(&[1]), 0);
    }

    #[test]
    fn ecc_corrects_nothing_on_valid_sector() {
        // Recomputing ECC over an already valid sector gives the same parity.
        let s = RawSector::mode1(Msf::from_lba(100), &[0x5A; 2048]);
        let mut t = s.clone();
        t.0[0x81C..].fill(0);
        t.compute_ecc();
        assert_eq!(&s.0[0x81C..], &t.0[0x81C..]);
    }
}

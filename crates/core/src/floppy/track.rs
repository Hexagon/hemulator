//! Track of a floppy in the IBM format with double density (MFM), byte by byte
//!
//! | Bytes | Contents |
//! |-------|----------|
//! | 80, 12, 4, 50 | Gap 4E, zeros, index mark (C2 C2 C2 FC), gap |
//! | 12, 4 | Per sector: zeros, address mark (A1 A1 A1 FE) |
//! | 4, 2 | Cylinder, head, number, size code, and CRC |
//! | 22, 12, 4 | Gap, zeros, data mark (A1 A1 A1 FB, or F8 for deleted data) |
//! | 512, 2, 84 | Data, CRC, gap |
//! | rest | Gap |
//!
//! The A1 bytes of a mark lack a clock pulse, which tells them from data.
//!
//! Reference: ECMA-100, *Data interchange on 90 mm flexible disk cartridges*

/// Bytes that pass the head in a revolution, at 250 kbit/s and 300 rpm
pub const LENGTH: usize = 6250;

/// A byte, or a mark: A1 without one of its clock pulses
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Cell {
    Data(u8),
    Mark,
}

impl Cell {
    /// The byte that a controller reads
    pub fn byte(self) -> u8 {
        match self {
            Self::Data(byte) => byte,
            Self::Mark => 0xA1,
        }
    }
}

pub const ID_MARK: u8 = 0xFE;
pub const DATA_MARK: u8 = 0xFB;
pub const DELETED_MARK: u8 = 0xF8;

const GAP: Cell = Cell::Data(0x4E);
const ZERO: Cell = Cell::Data(0);
/// Bytes of a sector with 512 bytes of data, without the gap after it
const SECTOR_LENGTH: usize = 574;
const GAP_AFTER_SECTOR: usize = 84;
const HEADER_LENGTH: usize = 146;

/// CRC of the marks and fields, polynomial 1021h. It is 0 after the CRC itself.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct Crc(pub u16);

impl Default for Crc {
    fn default() -> Self {
        Self(0xFFFF)
    }
}

impl Crc {
    pub fn update(&mut self, byte: u8) {
        self.0 ^= (byte as u16) << 8;
        for _ in 0..8 {
            let carry = self.0 & 0x8000 != 0;
            self.0 = self.0 << 1 ^ if carry { 0x1021 } else { 0 };
        }
    }
}

/// Finds marks in the bytes that pass the head, and the CRC of what follows
#[derive(Debug, Clone, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct MarkFinder {
    pub crc: Crc,
    marks: u8,
}

impl MarkFinder {
    /// Take the next byte. Returns it if it is the kind of a mark, as in FE for an
    /// address.
    pub fn next(&mut self, cell: Cell) -> Option<u8> {
        if cell == Cell::Mark {
            if self.marks == 0 {
                self.crc = Crc::default();
            }
            self.marks = self.marks.saturating_add(1);
        }
        self.crc.update(cell.byte());
        if cell == Cell::Mark {
            return None;
        }
        let marks = std::mem::take(&mut self.marks);
        (marks >= 3).then_some(cell.byte())
    }
}

/// Sector as it is on a track
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Sector {
    /// Cylinder, head, number and size code
    pub id: [u8; 4],
    pub data: Vec<u8>,
}

/// The bytes of a track, from the index hole
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Track {
    cells: Vec<Cell>,
}

impl Track {
    /// A track without any marks
    pub fn unformatted() -> Self {
        Self {
            cells: vec![GAP; LENGTH],
        }
    }

    /// A track with sectors of 512 bytes, numbered from 1
    ///
    /// # Panics
    ///
    /// If there are more sectors than fit: 10
    pub fn formatted<'a>(
        cylinder: u8,
        head: u8,
        sectors: impl ExactSizeIterator<Item = &'a [u8]>,
    ) -> Self {
        let free = LENGTH - HEADER_LENGTH - SECTOR_LENGTH * sectors.len();
        let gap = (free / sectors.len().max(1)).min(GAP_AFTER_SECTOR);
        let mut cells = Vec::with_capacity(LENGTH);
        let repeat = |cells: &mut Vec<Cell>, cell, count| cells.extend([cell].repeat(count));
        repeat(&mut cells, GAP, 80);
        repeat(&mut cells, ZERO, 12);
        cells.extend([0xC2, 0xC2, 0xC2, 0xFC].map(Cell::Data));
        repeat(&mut cells, GAP, 50);
        for (number, data) in (1..).zip(sectors) {
            repeat(&mut cells, ZERO, 12);
            push_field(&mut cells, ID_MARK, &[cylinder, head, number, 2]);
            repeat(&mut cells, GAP, 22);
            repeat(&mut cells, ZERO, 12);
            push_field(&mut cells, DATA_MARK, data);
            repeat(&mut cells, GAP, gap);
        }
        cells.resize(LENGTH, GAP);
        Self { cells }
    }

    pub fn cell(&self, at: usize) -> Cell {
        self.cells[at % LENGTH]
    }

    pub fn set_cell(&mut self, at: usize, cell: Cell) {
        self.cells[at % LENGTH] = cell;
    }

    /// The sectors that have no errors
    pub fn sectors(&self) -> Vec<Sector> {
        let mut sectors = Vec::new();
        let mut finder = MarkFinder::default();
        let mut id = None;
        for at in 0..LENGTH {
            match finder.next(self.cell(at)) {
                Some(ID_MARK) => {
                    let field = self.field(at + 1, 4, finder.crc);
                    id = field.and_then(|field| <[u8; 4]>::try_from(field).ok());
                }
                Some(DATA_MARK | DELETED_MARK) => {
                    let Some(id) = id.take() else {
                        continue;
                    };
                    let size = 128 << (id[3] & 3);
                    if let Some(data) = self.field(at + 1, size, finder.crc) {
                        sectors.push(Sector { id, data });
                    }
                }
                _ => {}
            }
        }
        sectors
    }

    /// Bytes behind a mark, if their CRC is right
    fn field(&self, start: usize, length: usize, mut crc: Crc) -> Option<Vec<u8>> {
        let cells = (start..start + length + 2).map(|at| self.cell(at).byte());
        let mut bytes: Vec<u8> = cells.inspect(|&byte| crc.update(byte)).collect();
        bytes.truncate(length);
        (crc.0 == 0).then_some(bytes)
    }
}

fn push_field(cells: &mut Vec<Cell>, mark: u8, data: &[u8]) {
    let mut crc = Crc::default();
    cells.extend([Cell::Mark; 3]);
    for byte in [0xA1; 3].iter().chain(&[mark]).chain(data) {
        crc.update(*byte);
    }
    cells.push(Cell::Data(mark));
    cells.extend(data.iter().map(|&byte| Cell::Data(byte)));
    cells.extend(crc.0.to_be_bytes().map(Cell::Data));
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn crc_of_marks() {
        let mut crc = Crc::default();
        for _ in 0..3 {
            crc.update(0xA1);
        }
        assert_eq!(crc.0, 0xCDB4);
    }

    #[test]
    fn sectors_survive() {
        for count in [1, 8, 9, 10] {
            let data: Vec<Vec<u8>> = (0..count).map(|n| vec![0xA1 ^ n; 512]).collect();
            let sectors = data.iter().map(Vec::as_slice);
            let mut track = Track::formatted(7, 1, sectors);
            let found = track.sectors();
            assert_eq!(found.len(), count as usize);
            for (number, sector) in found.iter().enumerate() {
                assert_eq!(sector.id, [7, 1, number as u8 + 1, 2]);
                assert_eq!(sector.data, data[number]);
            }
            // The first byte of the first sector
            let at = HEADER_LENGTH + 12 + 10 + 22 + 12 + 4;
            assert_eq!(track.cell(at), Cell::Data(0xA1));
            track.set_cell(at, Cell::Data(0));
            assert_eq!(track.sectors().len(), count as usize - 1);
        }
        assert!(Track::unformatted().sectors().is_empty());
    }
}

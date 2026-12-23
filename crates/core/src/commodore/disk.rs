//! Floppy disks for the 1541 family, single sided, and their image files
//!
//! A [`Disk`] holds the magnetic recording of every half track, so drives can
//! read and write it bit by bit:
//!
//! - **D64**: contents of all sectors, with 35 to 42 tracks and optional error
//!   codes. The recording is made as the DOS would do it.
//! - **G64**: the recording itself, for copy protections and other formats.
//!
//! A changed disk is saved in the format that it was loaded from.
//!
//! References: "D64" and "G64" by Peter Schepers,
//! <https://vice-emu.sourceforge.io/vice_17.html>

use super::gcr;
use serde::{Deserialize, Serialize};

pub const SECTOR_SIZE: usize = 256;
/// Positions of the head: 42 tracks and the space between them
pub const HALF_TRACKS: usize = 84;
/// Track with the directory
const DIRECTORY: usize = 18;

const G64_SIGNATURE: &[u8] = b"GCR-1541";
const G64_TRACK_SIZE: usize = 7928;

/// Problem that the drive has with a sector
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum SectorError {
    None,
    NoHeader,
    NoSync,
    NoData,
    DataChecksum,
    HeaderChecksum,
    WrongId,
}

impl SectorError {
    /// Error codes in D64 files are the job codes of the DOS.
    fn from_code(code: u8) -> Self {
        match code {
            2 => Self::NoHeader,
            3 => Self::NoSync,
            4 => Self::NoData,
            5 => Self::DataChecksum,
            9 => Self::HeaderChecksum,
            11 => Self::WrongId,
            _ => Self::None,
        }
    }

    fn code(self) -> u8 {
        match self {
            Self::None => 1,
            Self::NoHeader => 2,
            Self::NoSync => 3,
            Self::NoData => 4,
            Self::DataChecksum => 5,
            Self::HeaderChecksum => 9,
            Self::WrongId => 11,
        }
    }
}

/// Error when loading a disk image
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DiskError {
    /// Neither D64 nor G64; the size in bytes
    UnknownFormat(usize),
    /// Parts of a G64 are missing
    Damaged,
}

impl std::fmt::Display for DiskError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::UnknownFormat(size) => write!(f, "not a D64 or G64 disk image ({size} bytes)"),
            Self::Damaged => f.write_str("damaged G64 disk image"),
        }
    }
}

impl std::error::Error for DiskError {}

/// Where the disk came from, and how it is saved
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
enum Source {
    D64 { tracks: usize, errors: bool },
    G64,
}

/// Recording on a half track
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
struct Track {
    /// Cells in order, bit 7 first; a one is a change of the magnetic field
    #[serde(with = "crate::serde_state::blob")]
    cells: Vec<u8>,
    modified: bool,
}

/// A file in the directory of a disk
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DirectoryEntry {
    /// Name in PETSCII
    pub name: Vec<u8>,
    /// 1 sequential, 2 program, 3 user, 4 relative
    pub kind: u8,
    start: (usize, usize),
}

/// A floppy disk
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Disk {
    tracks: Vec<Track>,
    source: Source,
    /// Sectors of a D64 as loaded, for those that cannot be read back
    #[serde(with = "crate::serde_state::blob")]
    sectors: Vec<u8>,
    #[serde(with = "crate::serde_state::blob")]
    errors: Vec<u8>,
    write_protected: bool,
    modified: bool,
}

/// Number of sectors on all tracks before this one
fn sectors_before(track: usize) -> usize {
    (1..track).map(gcr::sectors).sum()
}

impl Disk {
    /// Load a disk image.
    pub fn load(data: &[u8]) -> Result<Self, DiskError> {
        if data.starts_with(G64_SIGNATURE) {
            Self::from_g64(data)
        } else {
            Self::from_d64(data)
        }
    }

    /// A disk without any recording
    pub fn blank() -> Self {
        Self {
            tracks: vec![Track::default(); HALF_TRACKS],
            source: Source::G64,
            sectors: Vec::new(),
            errors: Vec::new(),
            write_protected: false,
            modified: false,
        }
    }

    /// A formatted, empty disk
    pub fn formatted(name: &str, id: [u8; 2]) -> Self {
        let mut data = vec![0; sectors_before(36) * SECTOR_SIZE];
        let start = sectors_before(DIRECTORY) * SECTOR_SIZE;
        let bam = &mut data[start..][..2 * SECTOR_SIZE];
        bam[..3].copy_from_slice(&[DIRECTORY as u8, 1, b'A']);
        for track in 1..=35 {
            let mut free = (1u32 << gcr::sectors(track)) - 1;
            if track == DIRECTORY {
                free &= !3;
            }
            bam[track * 4] = free.count_ones() as u8;
            bam[track * 4 + 1..][..3].copy_from_slice(&free.to_le_bytes()[..3]);
        }
        bam[0x90..0xAB].fill(0xA0);
        for (place, c) in bam[0x90..0xA0].iter_mut().zip(name.bytes()) {
            *place = c.to_ascii_uppercase();
        }
        bam[0xA2..0xA4].copy_from_slice(&id);
        bam[0xA5..0xA7].copy_from_slice(b"2A");
        // Empty directory
        bam[SECTOR_SIZE + 1] = 0xFF;
        Self::from_sectors(data, Vec::new(), 35)
    }

    fn from_d64(data: &[u8]) -> Result<Self, DiskError> {
        for tracks in 35..=42 {
            let sectors = sectors_before(tracks + 1);
            let size = sectors * SECTOR_SIZE;
            if data.len() == size || data.len() == size + sectors {
                let (contents, errors) = data.split_at(size);
                return Ok(Self::from_sectors(
                    contents.to_vec(),
                    errors.to_vec(),
                    tracks,
                ));
            }
        }
        Err(DiskError::UnknownFormat(data.len()))
    }

    fn from_sectors(sectors: Vec<u8>, errors: Vec<u8>, tracks: usize) -> Self {
        let bam = &sectors[sectors_before(DIRECTORY) * SECTOR_SIZE..];
        let id = [bam[0xA2], bam[0xA3]];
        let mut disk = Self::blank();
        for track in 1..=tracks {
            let first = sectors_before(track);
            let mut cells = gcr::write_track(track, id, |sector| {
                let index = first + sector;
                let error = errors.get(index).copied().unwrap_or(1);
                (
                    &sectors[index * SECTOR_SIZE..][..SECTOR_SIZE],
                    SectorError::from_code(error),
                )
            });
            // Formatting does not align the tracks: it takes a little more
            // than two turns for each of them.
            let shift = cells.len() * (track * 37 % 100) / 100;
            cells.rotate_right(shift);
            disk.tracks[(track - 1) * 2].cells = cells;
        }
        disk.source = Source::D64 {
            tracks,
            errors: !errors.is_empty(),
        };
        disk.sectors = sectors;
        disk.errors = errors;
        disk
    }

    fn from_g64(data: &[u8]) -> Result<Self, DiskError> {
        let u32_at = |offset: usize| {
            let bytes = data.get(offset..offset + 4)?;
            Some(u32::from_le_bytes(bytes.try_into().unwrap()) as usize)
        };
        let count = *data.get(9).ok_or(DiskError::Damaged)? as usize;
        let mut disk = Self::blank();
        for half_track in 0..count.min(HALF_TRACKS) {
            let offset = u32_at(12 + half_track * 4).ok_or(DiskError::Damaged)?;
            if offset == 0 {
                continue;
            }
            let size = data.get(offset..offset + 2).ok_or(DiskError::Damaged)?;
            let size = u16::from_le_bytes([size[0], size[1]]) as usize;
            let cells = data
                .get(offset + 2..offset + 2 + size)
                .ok_or(DiskError::Damaged)?;
            disk.tracks[half_track].cells = cells.to_vec();
        }
        Ok(disk)
    }

    /// The disk as an image file of the kind it was loaded from
    pub fn to_bytes(&self) -> Vec<u8> {
        match self.source {
            Source::D64 { tracks, errors } => self.to_d64(tracks, errors),
            Source::G64 => self.to_g64(),
        }
    }

    fn to_d64(&self, tracks: usize, with_errors: bool) -> Vec<u8> {
        let mut data = self.sectors.clone();
        let mut errors = self.errors.clone();
        for track in 1..=tracks {
            let recording = &self.tracks[(track - 1) * 2];
            if !recording.modified {
                continue;
            }
            for (sector, contents, error) in gcr::read_track(&recording.cells) {
                if sector < gcr::sectors(track) {
                    let index = sectors_before(track) + sector;
                    data[index * SECTOR_SIZE..][..SECTOR_SIZE].copy_from_slice(&contents);
                    if with_errors {
                        errors[index] = error.code();
                    }
                }
            }
        }
        data.extend(errors);
        data
    }

    fn to_g64(&self) -> Vec<u8> {
        let longest = self.tracks.iter().map(|t| t.cells.len()).max();
        let size = longest.unwrap_or(0).max(G64_TRACK_SIZE);
        let mut data = G64_SIGNATURE.to_vec();
        data.extend([0, HALF_TRACKS as u8]);
        data.extend((size as u16).to_le_bytes());
        let first = data.len() + HALF_TRACKS * 8;
        let used = |track: &&Track| !track.cells.is_empty();
        let mut offset = first;
        for track in &self.tracks {
            let here = if used(&track) { offset } else { 0 };
            data.extend((here as u32).to_le_bytes());
            if here != 0 {
                offset += size + 2;
            }
        }
        for track in &self.tracks {
            // The zone whose nominal length is closest
            let length = track.cells.len();
            let zone = (0..4u8)
                .min_by_key(|&zone| gcr::track_size(zone).abs_diff(length))
                .unwrap_or(0);
            data.extend((zone as u32).to_le_bytes());
        }
        for track in self.tracks.iter().filter(used) {
            data.extend((track.cells.len() as u16).to_le_bytes());
            data.extend(&track.cells);
            data.resize(data.len() + size - track.cells.len(), 0xFF);
        }
        data
    }

    pub fn is_write_protected(&self) -> bool {
        self.write_protected
    }

    /// Cover or open the notch.
    pub fn set_write_protected(&mut self, protected: bool) {
        self.write_protected = protected;
    }

    /// Something was written since the last [`Disk::mark_saved`].
    pub fn is_modified(&self) -> bool {
        self.modified
    }

    pub fn mark_saved(&mut self) {
        self.modified = false;
    }

    // --- For the drive ---

    /// Number of cells on a half track; 0 if nothing is recorded there
    #[inline]
    pub fn cells(&self, half_track: usize) -> usize {
        self.tracks[half_track].cells.len() * 8
    }

    /// Whether there is a flux change in a cell
    #[inline]
    pub fn cell(&self, half_track: usize, index: usize) -> bool {
        self.tracks[half_track].cells[index / 8] >> (7 - index % 8) & 1 != 0
    }

    #[inline]
    pub fn set_cell(&mut self, half_track: usize, index: usize, flux: bool) {
        let track = &mut self.tracks[half_track];
        let bit = 0x80 >> (index % 8);
        if flux {
            track.cells[index / 8] |= bit;
        } else {
            track.cells[index / 8] &= !bit;
        }
        track.modified = true;
        self.modified = true;
    }

    /// Divide a half track into another number of cells (a multiple of 8),
    /// keeping the places of the flux changes.
    pub fn resize_track(&mut self, half_track: usize, cells: usize) {
        let old = self.cells(half_track);
        let mut resized = vec![0u8; cells / 8];
        for index in (0..old).filter(|&i| self.cell(half_track, i)) {
            let place = index * cells / old;
            resized[place / 8] |= 0x80 >> (place % 8);
        }
        self.tracks[half_track].cells = resized;
    }

    // --- File system ---

    /// Contents of a sector, read from the recording
    pub fn sector(&self, track: usize, sector: usize) -> Option<Vec<u8>> {
        let recording = self.tracks.get(track.checked_sub(1)? * 2)?;
        gcr::read_track(&recording.cells)
            .into_iter()
            .find(|(number, ..)| *number == sector)
            .map(|(_, contents, _)| contents)
    }

    /// Files in the directory
    pub fn directory(&self) -> Vec<DirectoryEntry> {
        let mut files = Vec::new();
        let mut next = (DIRECTORY, 1);
        for _ in 0..gcr::sectors(DIRECTORY) {
            let Some(data) = self.sector(next.0, next.1) else {
                break;
            };
            for entry in data.chunks(32).filter(|e| e[2] & 0x07 != 0) {
                let name = &entry[5..21];
                let length = name.iter().position(|&c| c == 0xA0).unwrap_or(16);
                files.push(DirectoryEntry {
                    name: name[..length].to_vec(),
                    kind: entry[2] & 0x07,
                    start: (entry[3] as usize, entry[4] as usize),
                });
            }
            next = (data[0] as usize, data[1] as usize);
            if next.0 == 0 {
                break;
            }
        }
        files
    }

    /// Contents of a file
    pub fn read_file(&self, entry: &DirectoryEntry) -> Option<Vec<u8>> {
        let mut contents = Vec::new();
        let mut next = entry.start;
        // No file is longer than a disk
        for _ in 0..sectors_before(43) {
            let data = self.sector(next.0, next.1)?;
            next = (data[0] as usize, data[1] as usize);
            if next.0 == 0 {
                contents.extend_from_slice(data.get(2..=next.1)?);
                return Some(contents);
            }
            contents.extend_from_slice(&data[2..]);
        }
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn formatted_disk_is_empty() {
        let disk = Disk::formatted("test", *b"AB");
        assert!(disk.directory().is_empty());
        let data = disk.to_bytes();
        assert_eq!(data.len(), 174_848);
        let bam = &data[sectors_before(18) * 256..];
        assert_eq!(&bam[0x90..0x95], b"TEST\xA0");
        let free: u32 = (1..=35)
            .filter(|&t| t != 18)
            .map(|t| bam[t * 4] as u32)
            .sum();
        assert_eq!(free, 664);
        assert!(Disk::load(&data).is_ok());
    }

    #[test]
    fn written_cells_return_to_the_image() {
        let mut disk = Disk::formatted("test", *b"AB");
        let mut changed = Disk::formatted("other", *b"AB");
        assert!(!disk.is_modified());
        let track = 17 * 2;
        for cell in 0..disk.cells(track) {
            disk.set_cell(track, cell, changed.cell(track, cell));
        }
        assert!(disk.is_modified());
        assert_eq!(disk.to_bytes(), changed.to_bytes());
        changed.mark_saved();
        assert!(!changed.is_modified());
    }

    #[test]
    fn g64_round_trip() {
        let mut disk = Disk::formatted("test", *b"AB");
        disk.source = Source::G64;
        let data = disk.to_bytes();
        let copy = Disk::load(&data).unwrap();
        assert_eq!(copy.source, Source::G64);
        for half_track in 0..HALF_TRACKS {
            assert_eq!(copy.tracks[half_track].cells, disk.tracks[half_track].cells);
        }
        for length in [8, 9, 100, 700, 9000] {
            assert!(Disk::load(&data[..length]).is_err());
        }
    }

    #[test]
    fn files_are_found() {
        let mut data = Disk::formatted("test", *b"AB").to_bytes();
        let directory = (sectors_before(18) + 1) * 256;
        data[directory + 2..][..7].copy_from_slice(&[0x82, 1, 0, b'H', b'I', 0xA0, 0xA0]);
        data[0] = 2;
        data[1] = 5;
        data[2..256].fill(7);
        let last = (sectors_before(2) + 5) * 256;
        data[last..][..4].copy_from_slice(&[0, 3, 8, 9]);
        let disk = Disk::load(&data).unwrap();
        let files = disk.directory();
        assert_eq!(files.len(), 1);
        assert_eq!((files[0].name.as_slice(), files[0].kind), (&b"HI"[..], 2));
        let contents = disk.read_file(&files[0]).unwrap();
        assert_eq!(contents.len(), 256);
        assert_eq!(contents[250..], [7, 7, 7, 7, 8, 9]);
    }
}

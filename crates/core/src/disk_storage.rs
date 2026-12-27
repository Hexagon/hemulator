//! Where the contents of a disk are: in memory, or in a file that is too large
//! for that.
//!
//! [`DiskFile`] reads from its file when the guest does, and keeps only what the
//! guest has written in memory until [`DiskFile::save`]. So a disk of many
//! gigabytes needs almost no memory, and the file changes at the same moments as
//! that of a disk in memory.

use std::collections::BTreeMap;
use std::fs::{File, OpenOptions};
use std::io::{self, Read, Seek, SeekFrom, Write};
use std::path::Path;

/// The contents of a disk, by byte offset
pub trait DiskStorage {
    /// Size in bytes
    fn size(&self) -> u64;

    /// Fill `data` from `offset`. False if that is not on the disk, or cannot be
    /// read.
    fn read_at(&self, offset: u64, data: &mut [u8]) -> bool;

    /// False if it is not on the disk. Then nothing is written.
    fn write_at(&mut self, offset: u64, data: &[u8]) -> bool;

    /// The first 512 bytes: the boot sector, or the partition table
    fn first_sector(&self) -> Option<[u8; 512]> {
        let mut sector = [0; 512];
        self.read_at(0, &mut sector).then_some(sector)
    }
}

/// The place of `length` bytes at `offset`, if they are on a disk of `size` bytes
fn part(offset: u64, length: usize, size: u64) -> Option<std::ops::Range<u64>> {
    let end = offset.checked_add(length as u64)?;
    (end <= size).then_some(offset..end)
}

impl DiskStorage for Vec<u8> {
    fn size(&self) -> u64 {
        self.len() as u64
    }

    fn read_at(&self, offset: u64, data: &mut [u8]) -> bool {
        let Some(part) = part(offset, data.len(), self.size()) else {
            return false;
        };
        data.copy_from_slice(&self[part.start as usize..part.end as usize]);
        true
    }

    fn write_at(&mut self, offset: u64, data: &[u8]) -> bool {
        let Some(part) = part(offset, data.len(), self.size()) else {
            return false;
        };
        self[part.start as usize..part.end as usize].copy_from_slice(data);
        true
    }
}

/// A number that is the same for the same bytes, and almost surely another for
/// others. For noticing that something has changed, not against forgery.
pub fn content_hash(data: &[u8]) -> u64 {
    const KEYS: [u64; 3] = [
        0x2D35_8DCC_AA6C_78A5,
        0x8BB8_4B93_962E_ACC9,
        0x4B33_A62E_D433_D4A3,
    ];
    fn mix(a: u64, b: u64) -> u64 {
        let product = u128::from(a) * u128::from(b);
        product as u64 ^ (product >> 64) as u64
    }
    fn step(hash: u64, part: &[u8; 16]) -> u64 {
        let (a, b) = part.split_at(8);
        let word = |bytes: &[u8]| u64::from_le_bytes(bytes.try_into().expect("eight bytes"));
        mix(word(a) ^ KEYS[1], word(b) ^ hash)
    }
    let (parts, rest) = data.as_chunks::<16>();
    let mut hash = KEYS[0] ^ data.len() as u64;
    for part in parts {
        hash = step(hash, part);
    }
    if !rest.is_empty() {
        let mut last = [0; 16];
        last[..rest.len()].copy_from_slice(rest);
        hash = step(hash, &last);
    }
    mix(hash, KEYS[2])
}

/// What a disk held at some moment, to see later if it still holds the same:
/// its size and a [`content_hash`] of each piece of [`DiskPrint::PIECE`] bytes
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct DiskPrint {
    pub size: u64,
    #[serde(with = "crate::serde_state::blob")]
    pub pieces: Vec<u64>,
}

impl DiskPrint {
    pub const PIECE: usize = 0x1_0000;

    /// Of a disk in memory
    pub fn of(image: &[u8]) -> Self {
        Self {
            size: image.len() as u64,
            pieces: image.chunks(Self::PIECE).map(content_hash).collect(),
        }
    }

    /// How many pieces are not as in `other`. `None` if that has another
    /// size.
    pub fn changed_pieces(&self, other: &DiskPrint) -> Option<usize> {
        let same_size = other.size == self.size && other.pieces.len() == self.pieces.len();
        same_size.then(|| {
            let pairs = self.pieces.iter().zip(&other.pieces);
            pairs.filter(|(a, b)| a != b).count()
        })
    }
}

/// Unit in which changes are kept
const BLOCK: usize = 0x1_0000;

/// A disk in a file, of which only the changes are in memory
#[derive(Debug)]
pub struct DiskFile {
    file: File,
    size: u64,
    /// Changed blocks by number. The last block of the disk can be shorter.
    changed: BTreeMap<u64, Vec<u8>>,
}

impl DiskFile {
    /// Use the file at `path`. If it is write protected, the guest can still
    /// write, but [`Self::save`] fails.
    pub fn open(path: &Path) -> io::Result<Self> {
        let file = OpenOptions::new().read(true).write(true).open(path);
        let file = file.or_else(|_| File::open(path))?;
        Ok(Self {
            size: file.metadata()?.len(),
            file,
            changed: BTreeMap::new(),
        })
    }

    /// Whether the guest has written something that is not in the file
    pub fn is_changed(&self) -> bool {
        !self.changed.is_empty()
    }

    /// Write the changes to the file. What could not be written is kept.
    pub fn save(&mut self) -> io::Result<()> {
        while let Some(block) = self.changed.first_entry() {
            self.file
                .seek(SeekFrom::Start(block.key() * BLOCK as u64))?;
            self.file.write_all(block.get())?;
            block.remove();
        }
        Ok(())
    }

    fn read_file(&self, offset: u64, data: &mut [u8]) -> io::Result<()> {
        let mut file = &self.file;
        file.seek(SeekFrom::Start(offset))?;
        file.read_exact(data)
    }

    /// The block with `offset`, ready to be changed
    fn block_mut(&mut self, number: u64) -> io::Result<&mut Vec<u8>> {
        if !self.changed.contains_key(&number) {
            let start = number * BLOCK as u64;
            let mut block = vec![0; (self.size - start).min(BLOCK as u64) as usize];
            self.read_file(start, &mut block)?;
            self.changed.insert(number, block);
        }
        Ok(self.changed.get_mut(&number).expect("it is there now"))
    }
}

/// Number of the block with `offset`, the place in it, and how much of `length`
/// bytes is in it
fn place(offset: u64, length: usize) -> (u64, usize, usize) {
    let at = (offset % BLOCK as u64) as usize;
    (offset / BLOCK as u64, at, length.min(BLOCK - at))
}

impl DiskStorage for DiskFile {
    fn size(&self) -> u64 {
        self.size
    }

    fn read_at(&self, mut offset: u64, mut data: &mut [u8]) -> bool {
        if part(offset, data.len(), self.size).is_none() {
            return false;
        }
        while !data.is_empty() {
            let (number, at, length) = place(offset, data.len());
            let (now, rest) = data.split_at_mut(length);
            match self.changed.get(&number) {
                Some(block) => now.copy_from_slice(&block[at..at + length]),
                None if self.read_file(offset, now).is_ok() => {}
                None => return false,
            }
            offset += length as u64;
            data = rest;
        }
        true
    }

    fn write_at(&mut self, mut offset: u64, mut data: &[u8]) -> bool {
        let Some(part) = part(offset, data.len(), self.size) else {
            return false;
        };
        // Get all blocks first, so that an error leaves the disk as it was.
        let numbers = part.start / BLOCK as u64..part.end.div_ceil(BLOCK as u64);
        for number in numbers.filter(|_| !data.is_empty()) {
            if self.block_mut(number).is_err() {
                return false;
            }
        }
        while !data.is_empty() {
            let (number, at, length) = place(offset, data.len());
            let (now, rest) = data.split_at(length);
            let block = self.changed.get_mut(&number).expect("it was read above");
            block[at..at + length].copy_from_slice(now);
            offset += length as u64;
            data = rest;
        }
        true
    }
}

/// A disk that is in memory or in a file
#[derive(Debug)]
pub enum DiskImage {
    Memory(Vec<u8>),
    File(DiskFile),
}

impl DiskImage {
    /// All of it, if it is in memory
    pub fn as_slice(&self) -> Option<&[u8]> {
        match self {
            Self::Memory(data) => Some(data),
            Self::File(_) => None,
        }
    }

    /// The file, if it is in one
    pub fn as_file(&self) -> Option<&DiskFile> {
        match self {
            Self::Memory(_) => None,
            Self::File(file) => Some(file),
        }
    }

    pub fn as_file_mut(&mut self) -> Option<&mut DiskFile> {
        match self {
            Self::Memory(_) => None,
            Self::File(file) => Some(file),
        }
    }
}

impl DiskStorage for DiskImage {
    fn size(&self) -> u64 {
        match self {
            Self::Memory(data) => data.size(),
            Self::File(file) => file.size(),
        }
    }

    fn read_at(&self, offset: u64, data: &mut [u8]) -> bool {
        match self {
            Self::Memory(memory) => memory.read_at(offset, data),
            Self::File(file) => file.read_at(offset, data),
        }
    }

    fn write_at(&mut self, offset: u64, data: &[u8]) -> bool {
        match self {
            Self::Memory(memory) => memory.write_at(offset, data),
            Self::File(file) => file.write_at(offset, data),
        }
    }
}

/// Let a file have holes. Windows needs to be told: otherwise a write near the end
/// of a new disk of many gigabytes first fills all that is before it. Not all file
/// systems have holes, and the file is right without them too.
#[cfg(windows)]
pub fn allow_holes(file: &File) {
    use std::ffi::c_void;
    use std::os::windows::io::AsRawHandle;
    use std::ptr::{null, null_mut};

    const FSCTL_SET_SPARSE: u32 = 0x0009_00C4;
    #[link(name = "kernel32")]
    extern "system" {
        fn DeviceIoControl(
            device: *mut c_void,
            code: u32,
            input: *const c_void,
            input_size: u32,
            output: *mut c_void,
            output_size: u32,
            returned: *mut u32,
            overlapped: *mut c_void,
        ) -> i32;
    }
    let mut returned = 0;
    // SAFETY: the handle is open for as long as `file` is borrowed. The function
    // takes no input or output buffer for this code, and `returned` outlives it.
    unsafe {
        DeviceIoControl(
            file.as_raw_handle(),
            FSCTL_SET_SPARSE,
            null(),
            0,
            null_mut(),
            0,
            &mut returned,
            null_mut(),
        );
    }
}

#[cfg(not(windows))]
/// Let a file have holes. Here all files can, if the file system has them.
pub fn allow_holes(_: &File) {}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;

    fn test_file(name: &str, data: &[u8]) -> PathBuf {
        let name = format!("hemu-{name}-{}.img", std::process::id());
        let path = std::env::temp_dir().join(name);
        std::fs::write(&path, data).unwrap();
        path
    }

    /// The same reads and writes on a file and in memory
    #[test]
    fn a_file_behaves_as_memory() {
        let size = 3 * BLOCK + 512;
        let mut memory: Vec<u8> = (0..size).map(|i| (i / 512) as u8).collect();
        let path = test_file("storage", &memory);
        let mut disk = DiskFile::open(&path).unwrap();
        assert_eq!(disk.size(), size as u64);
        let mut seed = 1u32;
        let mut random = |limit: usize| {
            seed = seed.wrapping_mul(1_103_515_245).wrapping_add(12_345);
            (seed >> 8) as usize % limit
        };
        for round in 0..400 {
            let offset = random(size + 1024) as u64;
            let length = random(2 * BLOCK);
            let data = vec![round as u8; length];
            assert_eq!(disk.write_at(offset, &data), memory.write_at(offset, &data));
            let (offset, length) = (random(size) as u64, random(2 * BLOCK));
            let (mut a, mut b) = (vec![0; length], vec![0; length]);
            assert_eq!(disk.read_at(offset, &mut a), memory.read_at(offset, &mut b));
            assert!(a == b);
            if round % 50 == 49 {
                disk.save().unwrap();
                assert!(!disk.is_changed());
                assert!(std::fs::read(&path).unwrap() == memory);
            }
        }
        std::fs::remove_file(path).unwrap();
    }

    #[test]
    fn the_file_changes_when_it_is_saved() {
        let path = test_file("saved", &[1; 1024]);
        let mut disk = DiskFile::open(&path).unwrap();
        assert!(disk.write_at(512, &[2; 512]));
        assert!(disk.is_changed());
        assert_eq!(std::fs::read(&path).unwrap(), [1; 1024]);
        assert!(!disk.write_at(1024, &[3]) && !disk.write_at(u64::MAX, &[3]));
        assert!(!disk.read_at(513, &mut [0; 512]));
        disk.save().unwrap();
        assert_eq!(std::fs::read(&path).unwrap()[511..514], [1, 2, 2]);
        assert_eq!(disk.first_sector(), Some([1; 512]));
        std::fs::remove_file(path).unwrap();
    }

    #[test]
    fn what_cannot_be_saved_is_kept() {
        let path = test_file("protected", &[1; 1024]);
        let mut disk = DiskFile::open(&path).unwrap();
        // As if the file were write protected, also for the superuser
        disk.file = File::open(&path).unwrap();
        assert!(disk.write_at(0, &[2; 512]));
        assert!(disk.save().is_err());
        assert!(disk.is_changed());
        assert_eq!(disk.first_sector(), Some([2; 512]));
        std::fs::remove_file(path).unwrap();
    }
}

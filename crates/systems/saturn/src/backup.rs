//! Backup memory: 32 KB with a battery, and the files in it
//!
//! The first block of a file has its name and other data, then the numbers of
//! its other blocks, then the contents. The format is the one of the BIOS, so
//! that files stay when a real BIOS is used later.

use emu_core::serde_state::blob;
use serde::{Deserialize, Serialize};

pub const SIZE: usize = 0x8000;
pub const BLOCK_SIZE: usize = 64;
pub const BLOCKS: usize = SIZE / BLOCK_SIZE;
/// Bytes of a block after its mark
const PAYLOAD: usize = BLOCK_SIZE - 4;
/// Name, comment and so on
const HEADER: usize = 30;
const SIGNATURE: &[u8; 16] = b"BackUpRam Format";
/// The first blocks are for the signature.
const FIRST_BLOCK: usize = 2;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BackupError {
    NotFormatted,
    Full,
    NotFound,
    Exists,
    Broken,
}

/// Description of a file, as in the memory of the program
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct FileInfo {
    /// Up to 11 characters, filled with zeros
    pub name: [u8; 11],
    pub comment: [u8; 10],
    pub language: u8,
    /// Minutes since 1980
    pub date: u32,
    pub size: u32,
}

#[derive(Clone, Serialize, Deserialize)]
pub struct Backup {
    #[serde(with = "blob")]
    data: Vec<u8>,
    #[serde(skip)]
    pub modified: bool,
}

impl Backup {
    pub fn new() -> Self {
        let mut backup = Self {
            data: vec![0; SIZE],
            modified: false,
        };
        backup.format();
        backup.modified = false;
        backup
    }

    pub fn data(&self) -> &[u8] {
        &self.data
    }

    /// Load a file with the contents. Files with a byte in every word also
    /// work.
    pub fn load(&mut self, data: &[u8]) -> bool {
        if data.len() == SIZE {
            self.data.copy_from_slice(data);
        } else if data.len() == SIZE * 2 {
            let odd = data.iter().skip(1).step_by(2);
            self.data
                .iter_mut()
                .zip(odd)
                .for_each(|(to, from)| *to = *from);
        } else {
            return false;
        }
        self.modified = false;
        true
    }

    pub fn read(&self, index: usize) -> u8 {
        self.data[index % SIZE]
    }

    pub fn write(&mut self, index: usize, val: u8) {
        let byte = &mut self.data[index % SIZE];
        self.modified |= *byte != val;
        *byte = val;
    }

    // --- Files ---

    pub fn format(&mut self) {
        self.data.fill(0);
        for part in self.data[..BLOCK_SIZE].as_chunks_mut::<16>().0 {
            *part = *SIGNATURE;
        }
        self.modified = true;
    }

    pub fn is_formatted(&self) -> bool {
        self.data.starts_with(SIGNATURE)
    }

    fn block(&self, number: usize) -> &[u8] {
        &self.data[number * BLOCK_SIZE..][..BLOCK_SIZE]
    }

    /// Blocks for a file with a size
    pub fn blocks_for(size: u32) -> usize {
        // Each block needs an entry in the list
        (size as usize + HEADER).div_ceil(PAYLOAD - 2)
    }

    fn file_starts(&self) -> impl Iterator<Item = usize> + '_ {
        let formatted = self.is_formatted();
        (FIRST_BLOCK..BLOCKS).filter(move |&i| formatted && self.block(i)[0] & 0x80 != 0)
    }

    fn info(&self, start: usize) -> FileInfo {
        let block = self.block(start);
        let number = |at: usize| {
            u32::from_be_bytes([block[at], block[at + 1], block[at + 2], block[at + 3]])
        };
        let mut info = FileInfo {
            language: block[15],
            date: number(26),
            size: number(30),
            ..Default::default()
        };
        info.name.copy_from_slice(&block[4..15]);
        info.comment.copy_from_slice(&block[16..26]);
        info
    }

    fn find(&self, name: &[u8]) -> Result<usize, BackupError> {
        if !self.is_formatted() {
            return Err(BackupError::NotFormatted);
        }
        let mut starts = self.file_starts();
        starts
            .find(|&start| same_name(&self.info(start).name, name))
            .ok_or(BackupError::NotFound)
    }

    /// Blocks of a file and its contents
    fn follow(&self, start: usize) -> Result<(Vec<usize>, Vec<u8>), BackupError> {
        let mut blocks = vec![start];
        let mut stream = self.block(start)[4 + HEADER..].to_vec();
        let mut list = 0;
        // Blocks to read come from the list, which can itself be in them
        let mut loaded = 1;
        loop {
            while stream.len() < list + 2 {
                let next = *blocks.get(loaded).ok_or(BackupError::Broken)?;
                stream.extend_from_slice(&self.block(next)[4..]);
                loaded += 1;
            }
            let number = u16::from_be_bytes([stream[list], stream[list + 1]]) as usize;
            list += 2;
            if number == 0 {
                break;
            }
            if !(FIRST_BLOCK..BLOCKS).contains(&number) || blocks.contains(&number) {
                return Err(BackupError::Broken);
            }
            blocks.push(number);
        }
        for &block in &blocks[loaded..] {
            stream.extend_from_slice(&self.block(block)[4..]);
        }
        let size = self.info(start).size as usize;
        let data = stream.get(list..list + size).ok_or(BackupError::Broken)?;
        Ok((blocks, data.to_vec()))
    }

    fn free_list(&self) -> Vec<usize> {
        let mut used = vec![false; BLOCKS];
        used[..FIRST_BLOCK].fill(true);
        for start in self.file_starts() {
            used[start] = true;
            if let Ok((blocks, _)) = self.follow(start) {
                blocks.iter().for_each(|&block| used[block] = true);
            }
        }
        (0..BLOCKS).filter(|&i| !used[i]).collect()
    }

    pub fn free_blocks(&self) -> usize {
        if self.is_formatted() {
            self.free_list().len()
        } else {
            0
        }
    }

    pub fn read_file(&self, name: &[u8]) -> Result<Vec<u8>, BackupError> {
        self.follow(self.find(name)?).map(|(_, data)| data)
    }

    pub fn delete_file(&mut self, name: &[u8]) -> Result<(), BackupError> {
        let start = self.find(name)?;
        self.data[start * BLOCK_SIZE] = 0;
        self.modified = true;
        Ok(())
    }

    pub fn write_file(
        &mut self,
        info: &FileInfo,
        data: &[u8],
        overwrite: bool,
    ) -> Result<(), BackupError> {
        let existing = match self.find(&info.name) {
            Ok(_) if !overwrite => return Err(BackupError::Exists),
            Ok(start) => Some(start),
            Err(BackupError::NotFound) => None,
            Err(error) => return Err(error),
        };
        let old_mark = existing.map(|start| self.data[start * BLOCK_SIZE]);
        if let Some(start) = existing {
            self.data[start * BLOCK_SIZE] = 0;
        }
        let mut blocks = self.free_list();
        let count = Self::blocks_for(data.len() as u32);
        if blocks.len() < count {
            // The old file stays
            if let (Some(start), Some(mark)) = (existing, old_mark) {
                self.data[start * BLOCK_SIZE] = mark;
            }
            return Err(BackupError::Full);
        }
        blocks.truncate(count);

        let mut stream = Vec::with_capacity(count * PAYLOAD);
        stream.extend_from_slice(&info.name);
        stream.push(info.language);
        stream.extend_from_slice(&info.comment);
        stream.extend_from_slice(&info.date.to_be_bytes());
        stream.extend_from_slice(&(data.len() as u32).to_be_bytes());
        for &block in &blocks[1..] {
            stream.extend_from_slice(&(block as u16).to_be_bytes());
        }
        stream.extend_from_slice(&[0, 0]);
        stream.extend_from_slice(data);
        stream.resize(count * PAYLOAD, 0);
        for (i, (&block, part)) in blocks.iter().zip(stream.chunks(PAYLOAD)).enumerate() {
            let target = &mut self.data[block * BLOCK_SIZE..][..BLOCK_SIZE];
            target[..4].copy_from_slice(&[if i == 0 { 0x80 } else { 0 }, 0, 0, 0]);
            target[4..].copy_from_slice(part);
        }
        self.modified = true;
        Ok(())
    }

    /// Files whose names begin with some characters
    pub fn list(&self, prefix: &[u8]) -> Vec<FileInfo> {
        let prefix = trim(prefix);
        self.file_starts()
            .map(|start| self.info(start))
            .filter(|info| info.name.starts_with(prefix))
            .collect()
    }
}

/// The characters before a zero
fn trim(name: &[u8]) -> &[u8] {
    let end = name.iter().position(|&c| c == 0).unwrap_or(name.len());
    &name[..end.min(11)]
}

fn same_name(a: &[u8], b: &[u8]) -> bool {
    trim(a) == trim(b)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn info(name: &[u8]) -> FileInfo {
        let mut info = FileInfo::default();
        info.name[..name.len()].copy_from_slice(name);
        info
    }

    #[test]
    fn files() {
        let mut backup = Backup::new();
        let free = backup.free_blocks();
        assert_eq!(free, 510);
        let small: Vec<u8> = (0..20).collect();
        // The block list of this one does not fit into the first block
        let large: Vec<u8> = (0..5000).map(|i| (i * 7) as u8).collect();
        backup.write_file(&info(b"SMALL"), &small, false).unwrap();
        backup
            .write_file(&info(b"LARGE_01"), &large, false)
            .unwrap();
        assert_eq!(backup.free_blocks(), free - 1 - 87);
        assert_eq!(backup.read_file(b"SMALL\0xx").unwrap(), small);
        assert_eq!(backup.read_file(b"LARGE_01").unwrap(), large);
        assert_eq!(backup.list(b"LAR").len(), 1);
        assert_eq!(backup.list(b"")[1].size, 5000);

        let again = backup.write_file(&info(b"SMALL"), &large, false);
        assert_eq!(again, Err(BackupError::Exists));
        backup.write_file(&info(b"SMALL"), &large, true).unwrap();
        assert_eq!(backup.read_file(b"SMALL").unwrap(), large);
        backup.delete_file(b"SMALL").unwrap();
        backup.delete_file(b"LARGE_01").unwrap();
        assert_eq!(backup.free_blocks(), free);
        assert_eq!(backup.read_file(b"SMALL"), Err(BackupError::NotFound));
    }

    #[test]
    fn full_memory_keeps_the_old_file() {
        let mut backup = Backup::new();
        backup.write_file(&info(b"A"), &[1; 100], false).unwrap();
        let result = backup.write_file(&info(b"A"), &[2; 40_000], true);
        assert_eq!(result, Err(BackupError::Full));
        assert_eq!(backup.read_file(b"A").unwrap(), [1; 100]);
    }

    #[test]
    fn damaged_files_are_found_out() {
        let mut backup = Backup::new();
        backup.write_file(&info(b"A"), &[1; 200], false).unwrap();
        // The second entry of the list points back
        let list = FIRST_BLOCK * BLOCK_SIZE + 4 + HEADER;
        backup.write(list + 3, FIRST_BLOCK as u8);
        assert_eq!(backup.read_file(b"A"), Err(BackupError::Broken));
    }
}

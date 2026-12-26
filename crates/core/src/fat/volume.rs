//! Files and directories of a FAT16 volume with long names (VFAT)
//!
//! [`Volume`] reads a volume that a guest system may be writing to: whatever does
//! not fit together is an error and never a panic. [`Builder`] fills a volume that
//! has just been formatted.
//!
//! Reference: Microsoft "FAT: General Overview of On-Disk Format" 1.03, with "Long
//! Directory Entries"

use std::collections::{HashMap, HashSet};
use std::ops::Range;

const SECTOR: usize = 512;
/// Bytes of a directory entry
const SLOT: usize = 32;
/// Characters of a long name in each entry
const LONG_CHARS: usize = 13;
/// Longest long name, in UTF-16 units
const MAX_LONG_NAME: usize = 255;
/// End of a chain in the FAT
const END: u16 = 0xFFFF;

pub const READ_ONLY: u8 = 0x01;
const VOLUME_LABEL: u8 = 0x08;
pub const DIRECTORY: u8 = 0x10;
pub const ARCHIVE: u8 = 0x20;
const LONG_NAME: u8 = 0x0F;

/// Code page 850, 80h-FFh. DOS uses it for Western European languages. The
/// letters of code page 437 have the same codes.
const CODE_PAGE_850: &str = "ÇüéâäàåçêëèïîìÄÅÉæÆôöòûùÿÖÜø£Ø×ƒ\
    áíóúñÑªº¿®¬½¼¡«»░▒▓│┤ÁÂÀ©╣║╗╝¢¥┐\
    └┴┬├─┼ãÃ╚╔╩╦╠═╬¤ðÐÊËÈıÍÎÏ┘┌█▄¦Ì▀\
    ÓßÔÒõÕµþÞÚÛÙýÝ¯´\u{AD}±‗¾¶§÷¸°¨·¹³²■\u{A0}";

/// What is wrong with a volume
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FatError {
    /// There is no FAT16 file system
    NotFat16,
    /// Clusters or directories do not fit together. That is also so while the
    /// guest writes them.
    Damaged,
    /// No room for more
    Full,
}

impl std::fmt::Display for FatError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self {
            FatError::NotFat16 => "there is no FAT16 file system",
            FatError::Damaged => "the file system is damaged",
            FatError::Full => "the disk is full",
        })
    }
}

impl std::error::Error for FatError {}

/// Where a directory is
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Dir {
    Root,
    Cluster(u16),
}

/// Date and time of a directory entry, as stored
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct DosTime {
    pub date: u16,
    pub time: u16,
}

/// A file or directory
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Entry {
    /// Long name, or the short one if there is none
    pub name: String,
    pub attributes: u8,
    pub modified: DosTime,
    /// First cluster; 0 for an empty file
    pub cluster: u16,
    pub size: u32,
}

impl Entry {
    pub fn is_directory(&self) -> bool {
        self.attributes & DIRECTORY != 0
    }
}

/// Places of the parts of a FAT16 volume
#[derive(Debug, Clone, PartialEq, Eq)]
struct Layout {
    cluster_bytes: usize,
    fats: Vec<usize>,
    root: Range<usize>,
    data: usize,
    clusters: usize,
}

impl Layout {
    fn of(volume: &[u8]) -> Result<Self, FatError> {
        let boot = volume.get(..SECTOR).ok_or(FatError::NotFat16)?;
        let word = |at: usize| u16::from_le_bytes([boot[at], boot[at + 1]]) as usize;
        let sectors = match word(19) {
            0 => u32::from_le_bytes([boot[32], boot[33], boot[34], boot[35]]) as usize,
            n => n,
        };
        let per_cluster = boot[13] as usize;
        let (reserved, copies, fat_sectors) = (word(14), boot[16] as usize, word(22));
        let root_bytes = (word(17) * SLOT).next_multiple_of(SECTOR);
        let root = (reserved + copies * fat_sectors) * SECTOR;
        let data = root + root_bytes;
        let end = volume.len().min(sectors * SECTOR);
        let valid = boot[510..512] == [0x55, 0xAA]
            && word(11) == SECTOR
            && per_cluster.is_power_of_two()
            && reserved > 0
            && copies > 0
            && data < end;
        if !valid {
            return Err(FatError::NotFat16);
        }
        let cluster_bytes = per_cluster * SECTOR;
        let clusters = (end - data) / cluster_bytes;
        // The number of clusters alone decides which kind of FAT it is
        if !(4085..65525).contains(&clusters) || fat_sectors * SECTOR / 2 < clusters + 2 {
            return Err(FatError::NotFat16);
        }
        Ok(Self {
            cluster_bytes,
            fats: (0..copies)
                .map(|copy| (reserved + copy * fat_sectors) * SECTOR)
                .collect(),
            root: root..data,
            data,
            clusters,
        })
    }

    fn cluster(&self, cluster: u16) -> Result<Range<usize>, FatError> {
        let index = (cluster as usize).checked_sub(2);
        let index = index
            .filter(|i| *i < self.clusters)
            .ok_or(FatError::Damaged)?;
        let start = self.data + index * self.cluster_bytes;
        Ok(start..start + self.cluster_bytes)
    }
}

/// A volume to read
pub struct Volume<'a> {
    bytes: &'a [u8],
    layout: Layout,
}

impl<'a> Volume<'a> {
    pub fn open(bytes: &'a [u8]) -> Result<Self, FatError> {
        let layout = Layout::of(bytes)?;
        Ok(Self { bytes, layout })
    }

    /// Places of the clusters from `first` to the end of the chain
    fn chain(&self, first: u16) -> Result<Vec<Range<usize>>, FatError> {
        let mut places = Vec::new();
        let mut cluster = first;
        loop {
            places.push(self.layout.cluster(cluster)?);
            // More than there are: it goes in a circle
            if places.len() > self.layout.clusters {
                return Err(FatError::Damaged);
            }
            let at = self.layout.fats[0] + cluster as usize * 2;
            cluster = u16::from_le_bytes([self.bytes[at], self.bytes[at + 1]]);
            if cluster >= 0xFFF8 {
                return Ok(places);
            }
        }
    }

    /// Places of the data of a file, in order
    pub fn file_ranges(&self, file: &Entry) -> Result<Vec<Range<usize>>, FatError> {
        let mut left = file.size as usize;
        if left == 0 {
            return Ok(Vec::new());
        }
        let mut places = self.chain(file.cluster)?;
        if places.len() != left.div_ceil(self.layout.cluster_bytes) {
            return Err(FatError::Damaged);
        }
        for place in &mut places {
            place.end = place.start + left.min(self.layout.cluster_bytes);
            left -= place.len();
        }
        Ok(places)
    }

    pub fn read_file(&self, file: &Entry) -> Result<Vec<u8>, FatError> {
        let places = self.file_ranges(file)?;
        let mut data = Vec::with_capacity(file.size as usize);
        for place in places {
            data.extend_from_slice(&self.bytes[place]);
        }
        Ok(data)
    }

    /// Files and directories in a directory, without the volume label and the
    /// entries `.` and `..`
    pub fn read_dir(&self, dir: Dir) -> Result<Vec<Entry>, FatError> {
        let places = match dir {
            Dir::Root => vec![self.layout.root.clone()],
            Dir::Cluster(first) => self.chain(first)?,
        };
        let slots = places
            .into_iter()
            .flat_map(|place| self.bytes[place].as_chunks::<SLOT>().0);
        let mut entries = Vec::new();
        let mut long = LongName::default();
        for slot in slots {
            match slot[0] {
                0x00 => break,
                0xE5 => long = LongName::default(),
                _ if slot[11] & 0x3F == LONG_NAME => long.add(slot),
                _ => {
                    let name = std::mem::take(&mut long).finish(slot);
                    if slot[11] & VOLUME_LABEL != 0 || slot[0] == b'.' {
                        continue;
                    }
                    let word = |at: usize| u16::from_le_bytes([slot[at], slot[at + 1]]);
                    entries.push(Entry {
                        name: name.unwrap_or_else(|| decode_short_name(slot)),
                        attributes: slot[11],
                        modified: DosTime {
                            date: word(24),
                            time: word(22),
                        },
                        cluster: word(26),
                        size: u32::from_le_bytes([slot[28], slot[29], slot[30], slot[31]]),
                    });
                }
            }
        }
        Ok(entries)
    }
}

/// A long name while its entries are read, last part first
#[derive(Default)]
struct LongName {
    parts: Vec<[u16; LONG_CHARS]>,
    /// Number of the entry that must come next
    next: u8,
    checksum: u8,
}

impl LongName {
    fn add(&mut self, slot: &[u8; SLOT]) {
        let number = slot[0] & 0x3F;
        if slot[0] & 0x40 != 0 {
            self.parts.clear();
            self.checksum = slot[13];
        } else if number != self.next || slot[13] != self.checksum {
            *self = Self::default();
            return;
        }
        self.next = number.wrapping_sub(1);
        self.parts.push(LONG_OFFSETS.map(|at| {
            u16::from_le_bytes([slot[at], slot[at + 1]]) //
        }));
    }

    /// The name, if it belongs to the entry `slot`
    fn finish(self, slot: &[u8; SLOT]) -> Option<String> {
        let complete = !self.parts.is_empty() && self.next == 0;
        if !complete || self.checksum != checksum(&slot[..11]) {
            return None;
        }
        let units = self.parts.iter().rev().flatten().copied();
        let units: Vec<u16> = units.take_while(|unit| *unit != 0).collect();
        String::from_utf16(&units).ok().filter(|n| !n.is_empty())
    }
}

/// Places of the characters in an entry for a part of a long name
const LONG_OFFSETS: [usize; LONG_CHARS] = [1, 3, 5, 7, 9, 14, 16, 18, 20, 22, 24, 28, 30];

fn checksum(short: &[u8]) -> u8 {
    let add = |sum: u8, byte: &u8| sum.rotate_right(1).wrapping_add(*byte);
    short.iter().fold(0, add)
}

fn decode_short_name(slot: &[u8; SLOT]) -> String {
    let decode = |bytes: &[u8]| -> String {
        let chars = bytes.iter().map(|&byte| match byte {
            0x80.. => CODE_PAGE_850.chars().nth(byte as usize - 0x80).unwrap(),
            _ => byte as char,
        });
        chars.collect::<String>().trim_end_matches(' ').to_string()
    };
    let mut name = slot[..8].to_vec();
    // E5h stands for a deleted entry
    if name[0] == 0x05 {
        name[0] = 0xE5;
    }
    let (name, extension) = (decode(&name), decode(&slot[8..11]));
    if extension.is_empty() {
        name
    } else {
        format!("{name}.{extension}")
    }
}

/// A character in a short name, or `None` if it cannot be there
fn encode_short(c: char) -> Option<u8> {
    let mut upper = c.to_uppercase();
    let c = upper.next().filter(|_| upper.next().is_none())?;
    match c {
        'A'..='Z' | '0'..='9' => Some(c as u8),
        _ if "$%'-_@~`!(){}^#&".contains(c) => Some(c as u8),
        _ if c.is_ascii() || !c.is_alphanumeric() => None,
        _ => {
            let at = CODE_PAGE_850.chars().position(|other| other == c)?;
            Some(0x80 + at as u8)
        }
    }
}

/// The names of a new directory
#[derive(Default)]
struct ShortNames {
    taken: HashSet<[u8; 11]>,
    /// The next number to try after a `~`
    numbers: HashMap<(Vec<u8>, Vec<u8>), u32>,
}

impl ShortNames {
    /// A short name for `long`, and whether the long name must be stored as well
    fn add(&mut self, long: &str) -> ([u8; 11], bool) {
        let trimmed = long.trim_start_matches('.');
        let (base, extension) = trimmed.rsplit_once('.').unwrap_or((trimmed, ""));
        let mut changed = trimmed.len() != long.len();
        let mut encode = |text: &str| -> Vec<u8> {
            let mut bytes = Vec::new();
            for c in text.chars() {
                match encode_short(c) {
                    Some(byte) => bytes.push(byte),
                    None => {
                        changed = true;
                        if !matches!(c, ' ' | '.') {
                            bytes.push(b'_');
                        }
                    }
                }
            }
            bytes
        };
        let (mut base, mut extension) = (encode(base), encode(extension));
        changed |= base.is_empty() || base.len() > 8 || extension.len() > 3;
        if base.is_empty() {
            base.push(b'_');
        }
        base.truncate(8);
        extension.truncate(3);
        let join = |base: &[u8]| {
            let mut name = [b' '; 11];
            name[..base.len()].copy_from_slice(base);
            name[8..8 + extension.len()].copy_from_slice(&extension);
            name
        };
        let mut name = join(&base);
        if changed || self.taken.contains(&name) {
            changed = true;
            let number = self
                .numbers
                .entry((base.clone(), extension.clone()))
                .or_insert(1);
            loop {
                let tail = format!("~{number}");
                *number += 1;
                let mut numbered = base.clone();
                numbered.truncate(8 - tail.len());
                numbered.extend_from_slice(tail.as_bytes());
                name = join(&numbered);
                if !self.taken.contains(&name) {
                    break;
                }
            }
        }
        self.taken.insert(name);
        // Without a long name, the short one is what the guest shows
        let mut slot = [0; SLOT];
        slot[..11].copy_from_slice(&name);
        (name, changed || decode_short_name(&slot) != long)
    }
}

/// Entries of the directory that `name` takes at most
fn slots_of(name: &str) -> usize {
    1 + name.encode_utf16().count().div_ceil(LONG_CHARS)
}

/// Whether a directory can have an entry with this name
pub fn is_valid_name(name: &str) -> bool {
    !name.is_empty()
        && name != "."
        && name != ".."
        && name.encode_utf16().count() <= MAX_LONG_NAME
        && !name.ends_with([' ', '.'])
        && !name.contains(|c: char| c.is_control() || r#"\/:*?"<>|"#.contains(c))
}

/// Bytes that a directory with these names needs
pub fn directory_size<'a>(names: impl IntoIterator<Item = &'a str>) -> usize {
    // With `.` and `..`, or the volume label in the root directory
    (2 + names.into_iter().map(slots_of).sum::<usize>()) * SLOT
}

/// A file or directory to make
pub struct NewEntry<'a> {
    pub name: &'a str,
    pub attributes: u8,
    pub modified: DosTime,
    /// Size of a file, or [`directory_size`] of a directory
    pub size: usize,
}

/// Where the [`Builder`] has put a file or directory
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Placed {
    /// First cluster; 0 for an empty file
    pub cluster: u16,
    /// Place of the data in the volume
    pub range: Range<usize>,
}

/// Fills a volume that has just been formatted. All files are in one piece.
pub struct Builder<'a> {
    bytes: &'a mut [u8],
    layout: Layout,
    next: usize,
}

impl<'a> Builder<'a> {
    pub fn new(bytes: &'a mut [u8]) -> Result<Self, FatError> {
        let layout = Layout::of(bytes)?;
        Ok(Self {
            bytes,
            layout,
            next: 2,
        })
    }

    /// The volume, for the data of the files
    pub fn bytes(&mut self) -> &mut [u8] {
        self.bytes
    }

    /// Give the volume a label of up to 11 characters. Must come first.
    pub fn set_label(&mut self, label: &str) {
        let mut name = [b' '; 11];
        let bytes = label.chars().filter_map(|c| match c {
            ' ' => Some(b' '),
            _ => encode_short(c),
        });
        for (to, byte) in name.iter_mut().zip(bytes) {
            *to = byte;
        }
        if name[0] == b' ' {
            return;
        }
        self.bytes[43..54].copy_from_slice(&name);
        let slot = &mut self.bytes[self.layout.root.clone()][..SLOT];
        slot[..11].copy_from_slice(&name);
        slot[11] = VOLUME_LABEL;
    }

    fn allocate(&mut self, size: usize) -> Result<Placed, FatError> {
        if size == 0 {
            return Ok(Placed {
                cluster: 0,
                range: 0..0,
            });
        }
        let count = size.div_ceil(self.layout.cluster_bytes);
        let first = self.next;
        if first - 2 + count > self.layout.clusters {
            return Err(FatError::Full);
        }
        self.next += count;
        for cluster in first..self.next {
            let link = match cluster + 1 {
                next if next == self.next => END,
                next => next as u16,
            };
            for fat in &self.layout.fats {
                let at = fat + cluster * 2;
                self.bytes[at..at + 2].copy_from_slice(&link.to_le_bytes());
            }
        }
        let start = self.layout.cluster(first as u16)?.start;
        Ok(Placed {
            cluster: first as u16,
            range: start..start + size,
        })
    }

    /// Fill an empty directory. Its own entries (`.` and `..`) are there already.
    pub fn add_entries(&mut self, dir: Dir, entries: &[NewEntry]) -> Result<Vec<Placed>, FatError> {
        let (mut at, end) = match dir {
            Dir::Root => (self.layout.root.start, self.layout.root.end),
            Dir::Cluster(first) => {
                let start = self.layout.cluster(first)?.start;
                let names = entries.iter().map(|entry| entry.name);
                (start, start + directory_size(names))
            }
        };
        while at < end && self.bytes[at] != 0 {
            at += SLOT;
        }
        let mut names = ShortNames::default();
        let mut placed = Vec::with_capacity(entries.len());
        for entry in entries {
            if !is_valid_name(entry.name) || u32::try_from(entry.size).is_err() {
                return Err(FatError::Damaged);
            }
            let (short, has_long) = names.add(entry.name);
            if at + slots_of(entry.name) * SLOT > end {
                return Err(FatError::Full);
            }
            if has_long {
                at = self.write_long_name(at, entry.name, checksum(&short));
            }
            let place = self.allocate(entry.size)?;
            let directory = entry.attributes & DIRECTORY != 0;
            let size = if directory { 0 } else { entry.size as u32 };
            let slot = make_slot(
                &short,
                entry.attributes,
                entry.modified,
                place.cluster,
                size,
            );
            self.bytes[at..at + SLOT].copy_from_slice(&slot);
            at += SLOT;
            if directory {
                let parent = match dir {
                    Dir::Root => 0,
                    Dir::Cluster(cluster) => cluster,
                };
                let dots = [(b".          ", place.cluster), (b"..         ", parent)];
                for (i, (name, cluster)) in dots.into_iter().enumerate() {
                    let slot = make_slot(name, DIRECTORY, entry.modified, cluster, 0);
                    let at = place.range.start + i * SLOT;
                    self.bytes[at..at + SLOT].copy_from_slice(&slot);
                }
            }
            placed.push(place);
        }
        Ok(placed)
    }

    /// Returns the place after it
    fn write_long_name(&mut self, mut at: usize, name: &str, checksum: u8) -> usize {
        let units: Vec<u16> = name.encode_utf16().collect();
        let count = units.len().div_ceil(LONG_CHARS);
        for number in (1..=count).rev() {
            let slot = &mut self.bytes[at..at + SLOT];
            slot[0] = number as u8 | if number == count { 0x40 } else { 0 };
            slot[11] = LONG_NAME;
            slot[13] = checksum;
            for (i, offset) in LONG_OFFSETS.into_iter().enumerate() {
                // Ends with one 0000h, and FFFFh after that
                let unit = match (number - 1) * LONG_CHARS + i {
                    n if n < units.len() => units[n],
                    n if n == units.len() => 0,
                    _ => 0xFFFF,
                };
                slot[offset..offset + 2].copy_from_slice(&unit.to_le_bytes());
            }
            at += SLOT;
        }
        at
    }
}

fn make_slot(
    name: &[u8; 11],
    attributes: u8,
    modified: DosTime,
    cluster: u16,
    size: u32,
) -> [u8; SLOT] {
    let mut slot = [0; SLOT];
    slot[..11].copy_from_slice(name);
    if slot[0] == 0xE5 {
        slot[0] = 0x05;
    }
    slot[11] = attributes;
    slot[22..24].copy_from_slice(&modified.time.to_le_bytes());
    slot[24..26].copy_from_slice(&modified.date.to_le_bytes());
    slot[26..28].copy_from_slice(&cluster.to_le_bytes());
    slot[28..32].copy_from_slice(&size.to_le_bytes());
    slot
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::fat::{format_fat, Bpb};

    const SECTORS: u32 = 40_000;

    fn blank() -> Vec<u8> {
        let mut volume = vec![0; SECTORS as usize * SECTOR];
        let bpb = Bpb {
            sectors_per_cluster: 4,
            root_entries: 512,
            total_sectors: SECTORS,
            media: 0xF8,
            fat_sectors: 40,
            sectors_per_track: 63,
            heads: 16,
            hidden_sectors: 63,
            drive_number: 0x80,
            volume_serial: 1,
            fs_type: *b"FAT16   ",
        };
        format_fat(&mut volume, &bpb, 16);
        volume
    }

    fn file(name: &str, size: usize) -> NewEntry<'_> {
        NewEntry {
            name,
            attributes: ARCHIVE,
            modified: DosTime {
                date: 0x2345,
                time: 0x6789,
            },
            size,
        }
    }

    #[test]
    fn code_page_has_128_characters() {
        assert_eq!(CODE_PAGE_850.chars().count(), 128);
        assert_eq!(encode_short('å'), Some(0x8F));
        assert_eq!(encode_short('ö'), Some(0x99));
        assert_eq!(encode_short('€'), None);
    }

    #[test]
    fn short_names() {
        let mut names = ShortNames::default();
        for (long, short, has_long) in [
            ("SETUP.EXE", b"SETUP   EXE", false),
            ("readme.txt", b"README  TXT", true),
            ("Program Files", b"PROGRA~1   ", true),
            ("Program Data", b"PROGRA~2   ", true),
            (".profile", b"PROFIL~1   ", true),
            ("archive.tar.gz", b"ARCHIV~1GZ ", true),
            ("a.html", b"A~1     HTM", true),
            ("a+b.txt", b"A_B~1   TXT", true),
            ("README.TXT ", b"README~1TXT", true),
            ("日本", b"__~1       ", true),
        ] {
            assert_eq!(names.add(long), (*short, has_long), "{long}");
        }
        for i in 10..200 {
            let name = names.add(&format!("Program {i}")).0;
            assert!(name[..8].contains(&b'~') && name[8..] == *b"   ");
        }
    }

    #[test]
    fn what_is_built_can_be_read() {
        let mut bytes = blank();
        let mut builder = Builder::new(&mut bytes).unwrap();
        builder.set_label("My folder");
        let long = "En lång mapp med blåbär och ett namn i flera delar";
        let inner = ["A.TXT", "tom fil", "x".repeat(255).leak()];
        let entries = [
            NewEntry {
                attributes: DIRECTORY,
                size: directory_size(inner),
                ..file(long, 0)
            },
            file("ÅÄÖ.DAT", 5000),
        ];
        let placed = builder.add_entries(Dir::Root, &entries).unwrap();
        builder.bytes()[placed[1].range.clone()].fill(0x5A);
        let dir = Dir::Cluster(placed[0].cluster);
        let entries = [file(inner[0], 2048), file(inner[1], 0), file(inner[2], 1)];
        let files = builder.add_entries(dir, &entries).unwrap();
        builder.bytes()[files[0].range.clone()].fill(0xA5);

        let volume = Volume::open(&bytes).unwrap();
        let root = volume.read_dir(Dir::Root).unwrap();
        assert_eq!(root.len(), 2);
        assert_eq!(root[0].name, long);
        assert!(root[0].is_directory());
        assert_eq!(root[1].name, "ÅÄÖ.DAT");
        assert_eq!(root[1].modified, file("", 0).modified);
        assert_eq!(volume.read_file(&root[1]).unwrap(), vec![0x5A; 5000]);
        assert_eq!(volume.file_ranges(&root[1]).unwrap().len(), 3);
        let found = volume.read_dir(Dir::Cluster(root[0].cluster)).unwrap();
        let names: Vec<_> = found.iter().map(|entry| &entry.name[..]).collect();
        assert_eq!(names, inner);
        assert_eq!(volume.read_file(&found[0]).unwrap(), vec![0xA5; 2048]);
        assert!(volume.read_file(&found[1]).unwrap().is_empty());
    }

    #[test]
    fn a_volume_in_disorder_is_an_error() {
        assert!(Volume::open(&[0; 100]).is_err());
        assert!(Volume::open(&vec![0; 1 << 20]).is_err());
        let mut bytes = blank();
        let mut builder = Builder::new(&mut bytes).unwrap();
        let placed = builder.add_entries(Dir::Root, &[file("A", 5000)]).unwrap();
        let first = placed[0].cluster as usize;
        let too_large = builder.add_entries(Dir::Root, &[file("B", 1 << 28)]);
        assert_eq!(too_large, Err(FatError::Full));
        for link in [0u16, 1, first as u16, 0xFFF0, END] {
            // The first cluster of three points at something else
            bytes[SECTOR + first * 2..][..2].copy_from_slice(&link.to_le_bytes());
            let volume = Volume::open(&bytes).unwrap();
            let entry = &volume.read_dir(Dir::Root).unwrap()[0];
            assert_eq!(volume.read_file(entry), Err(FatError::Damaged));
        }
    }
}

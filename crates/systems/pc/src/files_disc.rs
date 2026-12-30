//! Files of the host as a CD
//!
//! A CD can be put in the drive while the guest runs, and DOS and Windows know when that
//! happens. So this is the quickest way to give files to a PC. Only the directories are
//! in memory: the files are read from the host when the guest reads them, and never
//! changed.
//!
//! The disc has two sets of directories for the same files: ISO 9660 with short names
//! for DOS, and Joliet with long names for Windows 95 and later.
//!
//! References: ECMA-119 (ISO 9660), and the Joliet Specification, version 1.

use chrono::{DateTime, Datelike, Local, Timelike};
use emu_core::optical::iso9660::{BLOCK_SIZE, VOLUME_DESCRIPTOR_START};
use emu_core::optical::{Disc, SectorSource};
use std::collections::hash_map::DefaultHasher;
use std::collections::HashSet;
use std::fs::{self, File, Metadata};
use std::hash::{Hash, Hasher};
use std::io::{self, Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::time::SystemTime;

/// More are a mistake, such as a whole drive of the host.
const MAX_ITEMS: usize = 20_000;
/// Folders inside each other
const MAX_DEPTH: usize = 30;
/// Characters of a long name
const LONG_NAME: usize = 64;
/// The tables of the paths have two bytes for the number of a directory.
const MAX_DIRECTORIES: usize = u16::MAX as usize;

enum Contents {
    /// The numbers of what is in it
    Directory(Vec<usize>),
    /// The first block, or 0 for an empty file
    File { size: u32, block: u32 },
}

struct Item {
    long: String,
    short: String,
    path: PathBuf,
    modified: SystemTime,
    contents: Contents,
}

/// The names of the directories
#[derive(Clone, Copy, PartialEq, Eq)]
enum Names {
    Short,
    Long,
}

impl Names {
    /// The name of an item as the disc has it
    fn of(self, item: &Item) -> Vec<u8> {
        let is_file = matches!(item.contents, Contents::File { .. });
        match self {
            Self::Short => {
                let mut name = item.short.clone();
                if is_file {
                    let point = if name.contains('.') { "" } else { "." };
                    name += point;
                    name += ";1";
                }
                name.into_bytes()
            }
            Self::Long => wide(&format!("{}{}", item.long, if is_file { ";1" } else { "" })),
        }
    }
}

fn wide(text: &str) -> Vec<u8> {
    text.encode_utf16().flat_map(u16::to_be_bytes).collect()
}

/// Collects the items of a disc
struct Tree {
    /// The first is the root.
    items: Vec<Item>,
    directories: usize,
    /// What is not on the disc, for the user
    left_out: Vec<String>,
}

impl Tree {
    fn add_folder(&mut self, to: usize, folder: &Path, depth: usize) -> io::Result<()> {
        let mut paths = Vec::new();
        for entry in fs::read_dir(folder)? {
            let entry = entry?;
            // What a link points at can be anywhere.
            if entry.file_type()?.is_symlink() {
                self.leave_out(&entry.path(), "it is a link");
            } else {
                paths.push(entry.path());
            }
        }
        paths.sort();
        self.add_all(to, &paths, depth)
    }

    fn add_all(&mut self, to: usize, paths: &[PathBuf], depth: usize) -> io::Result<()> {
        let mut added = Vec::new();
        let (mut long_names, mut short_names) = (HashSet::new(), HashSet::new());
        for path in paths {
            let metadata = match fs::metadata(path) {
                Ok(metadata) => metadata,
                Err(e) => {
                    self.leave_out(path, &e.to_string());
                    continue;
                }
            };
            let size = u32::try_from(metadata.len());
            let contents = if metadata.is_dir() {
                if depth == MAX_DEPTH || self.directories == MAX_DIRECTORIES {
                    self.leave_out(path, "there are too many folders");
                    continue;
                }
                self.directories += 1;
                Contents::Directory(Vec::new())
            } else if let Ok(size) = size {
                Contents::File { size, block: 0 }
            } else {
                self.leave_out(path, "it is larger than 4 GB");
                continue;
            };
            if self.items.len() > MAX_ITEMS {
                let text = format!("more than {MAX_ITEMS} files do not fit on a disc");
                return Err(io::Error::other(text));
            }
            let name = path.file_name().unwrap_or_default().to_string_lossy();
            let number = self.items.len();
            self.items.push(Item {
                long: long_name(&name, &mut long_names),
                short: short_name(&name, metadata.is_dir(), &mut short_names),
                path: path.clone(),
                modified: modified(&metadata),
                contents,
            });
            added.push(number);
            if metadata.is_dir() {
                if let Err(e) = self.add_folder(number, path, depth + 1) {
                    if self.items.len() > MAX_ITEMS {
                        return Err(e);
                    }
                    self.leave_out(path, &e.to_string());
                }
            }
        }
        self.items[to].contents = Contents::Directory(added);
        Ok(())
    }

    fn leave_out(&mut self, path: &Path, why: &str) {
        let text = format!("{} is not on the disc: {why}", path.display());
        self.left_out.push(text);
    }
}

fn modified(metadata: &Metadata) -> SystemTime {
    metadata.modified().unwrap_or(SystemTime::UNIX_EPOCH)
}

/// A name with a number, if others have the same. `fits` cuts the part before the point
/// and joins it with the number and the end.
fn unique(names: &mut HashSet<String>, mut fits: impl FnMut(&str) -> String) -> String {
    let mut name = fits("");
    let mut number = 1;
    while !names.insert(name.to_uppercase()) {
        name = fits(&format!("~{number}"));
        number += 1;
    }
    name
}

/// The part before the last point, and the end with the point
fn split(name: &str) -> (&str, &str) {
    match name.rfind('.') {
        Some(at) if at > 0 => name.split_at(at),
        _ => (name, ""),
    }
}

/// `text` with at most `length` units of UTF-16
fn cut(text: &str, length: usize) -> &str {
    let mut left = length;
    let end = text.char_indices().find(|(_, c)| {
        let fits = left.checked_sub(c.len_utf16());
        left = fits.unwrap_or(0);
        fits.is_none()
    });
    end.map_or(text, |(at, _)| &text[..at])
}

fn long_name(name: &str, names: &mut HashSet<String>) -> String {
    let is_wrong = |c: char| c.is_control() || r#"*/:;?\"#.contains(c);
    let name = name.replace(is_wrong, "_");
    let (stem, end) = split(&name);
    let end = cut(end, 16);
    // Two for the version of a file
    let room = LONG_NAME - 2 - end.encode_utf16().count();
    unique(names, |number| {
        format!("{}{number}{end}", cut(stem, room - number.len()))
    })
}

/// A name for DOS: eight characters, and three after the point. Names that DOS can have
/// stay as they are, since a program looks for its files by their names.
fn short_name(name: &str, is_directory: bool, names: &mut HashSet<String>) -> String {
    let valid = |text: &str| {
        let text = text.chars().filter(|c| !matches!(c, ' ' | '.'));
        text.map(|c| match c.to_ascii_uppercase() {
            c if c.is_ascii_alphanumeric() || "!#$%&'()-@^_`{}~".contains(c) => c,
            _ => '_',
        })
        .collect::<String>()
    };
    let (stem, end) = if is_directory {
        (name, "")
    } else {
        split(name)
    };
    let (mut stem, end) = (valid(stem), valid(end));
    if stem.is_empty() {
        stem.push('_');
    }
    let end = match cut(&end, 3) {
        "" => String::new(),
        end => format!(".{end}"),
    };
    unique(names, |number| {
        format!("{}{number}{end}", cut(&stem, 8 - number.len()))
    })
}

// --- The disc ---

/// A number with the low byte first, and then with the high byte first
fn both32(v: u32) -> [u8; 8] {
    let mut bytes = [0; 8];
    bytes[..4].copy_from_slice(&v.to_le_bytes());
    bytes[4..].copy_from_slice(&v.to_be_bytes());
    bytes
}

fn both16(v: u16) -> [u8; 4] {
    let [low, high] = v.to_le_bytes();
    [low, high, high, low]
}

/// Date and time of a directory record, with the distance to UTC in quarters of an hour
fn date(time: SystemTime) -> [u8; 7] {
    let time = DateTime::<Local>::from(time);
    let zone = time.offset().local_minus_utc() / (15 * 60);
    [
        (time.year() - 1900).clamp(0, 255) as u8,
        time.month() as u8,
        time.day() as u8,
        time.hour() as u8,
        time.minute() as u8,
        time.second() as u8,
        zone as i8 as u8,
    ]
}

fn record(name: &[u8], block: u32, size: u32, is_directory: bool, date: [u8; 7]) -> Vec<u8> {
    let length = (33 + name.len()).next_multiple_of(2);
    let mut record = vec![length as u8, 0];
    record.extend(both32(block));
    record.extend(both32(size));
    record.extend(date);
    record.extend([if is_directory { 2 } else { 0 }, 0, 0]);
    record.extend(both16(1));
    record.push(name.len() as u8);
    record.extend(name);
    record.resize(length, 0);
    record
}

/// A directory of one of the two sets
struct Directory {
    item: usize,
    /// Place in the list of its parent
    parent: usize,
    /// Everything in it, in the order of the names
    children: Vec<(Vec<u8>, usize)>,
    block: u32,
    size: u32,
}

/// One set of directories, in the order of the path tables: by how deep they are, their
/// parent and their name
struct Directories {
    names: Names,
    list: Vec<Directory>,
    path_table_size: u32,
}

impl Directories {
    fn new(items: &[Item], names: Names) -> Self {
        let mut list: Vec<Directory> = Vec::new();
        let mut next = vec![(0, 0)];
        let mut path_table_size = 0;
        while !next.is_empty() {
            for (item, parent) in std::mem::take(&mut next) {
                let Contents::Directory(children) = &items[item].contents else {
                    continue;
                };
                let children = children
                    .iter()
                    .map(|&child| (names.of(&items[child]), child));
                let mut children: Vec<_> = children.collect();
                children.sort();
                let number = list.len();
                for (name, child) in &children {
                    if matches!(items[*child].contents, Contents::Directory(_)) {
                        next.push((*child, number));
                        path_table_size += 8 + name.len().next_multiple_of(2);
                    }
                }
                // A record does not go over the end of a block. The first two are
                // the directory itself and its parent.
                let mut size = 2 * 34;
                for (name, _) in &children {
                    let length = (33 + name.len()).next_multiple_of(2);
                    if size % BLOCK_SIZE + length > BLOCK_SIZE {
                        size = size.next_multiple_of(BLOCK_SIZE);
                    }
                    size += length;
                }
                list.push(Directory {
                    item,
                    parent,
                    children,
                    block: 0,
                    size: size.next_multiple_of(BLOCK_SIZE) as u32,
                });
            }
        }
        Self {
            names,
            list,
            path_table_size: path_table_size as u32 + 10,
        }
    }

    /// Give the directories their blocks, from `block` on.
    fn place(&mut self, block: &mut u32) {
        for directory in &mut self.list {
            directory.block = *block;
            *block += directory.size / BLOCK_SIZE as u32;
        }
    }

    fn path_table(&self, items: &[Item], is_big: bool) -> Vec<u8> {
        let mut table = Vec::new();
        for (number, directory) in self.list.iter().enumerate() {
            let name = match number {
                0 => vec![0],
                _ => self.names.of(&items[directory.item]),
            };
            table.extend([name.len() as u8, 0]);
            let parent = directory.parent as u16 + 1;
            if is_big {
                table.extend(directory.block.to_be_bytes());
                table.extend(parent.to_be_bytes());
            } else {
                table.extend(directory.block.to_le_bytes());
                table.extend(parent.to_le_bytes());
            }
            table.extend(&name);
            table.resize(table.len().next_multiple_of(2), 0);
        }
        table
    }

    fn records(&self, items: &[Item], number: usize) -> Vec<u8> {
        let directory = &self.list[number];
        let parent = &self.list[directory.parent];
        let special = |name: u8, directory: &Directory| {
            let date = date(items[directory.item].modified);
            record(&[name], directory.block, directory.size, true, date)
        };
        let mut data = special(0, directory);
        data.extend(special(1, parent));
        // The directories inside come one after the other in the list.
        let mut inside = self.list.iter().filter(|other| other.parent == number);
        if number == 0 {
            inside.next();
        }
        for (name, child) in &directory.children {
            let date = date(items[*child].modified);
            let record = match items[*child].contents {
                Contents::File { size, block } => record(name, block, size, false, date),
                Contents::Directory(_) => {
                    let place = inside.next().expect("every directory is in the list");
                    record(name, place.block, place.size, true, date)
                }
            };
            if data.len() % BLOCK_SIZE + record.len() > BLOCK_SIZE {
                data.resize(data.len().next_multiple_of(BLOCK_SIZE), 0);
            }
            data.extend(record);
        }
        data.resize(directory.size as usize, 0);
        data
    }

    /// The volume descriptor. `path_table` is the first block of the two path tables, and
    /// `id` tells discs of the same size apart.
    fn descriptor(
        &self,
        label: &str,
        blocks: u32,
        path_table: u32,
        id: u64,
        date: [u8; 7],
    ) -> Vec<u8> {
        let mut data = vec![0; BLOCK_SIZE];
        let is_long = self.names == Names::Long;
        data[0] = if is_long { 2 } else { 1 };
        data[1..7].copy_from_slice(b"CD001\x01");
        let mut text = |range: std::ops::Range<usize>, text: &str| {
            let place = &mut data[range];
            if is_long {
                let text = text.encode_utf16().chain(std::iter::repeat(0x20));
                for (place, unit) in place.as_chunks_mut::<2>().0.iter_mut().zip(text) {
                    *place = unit.to_be_bytes();
                }
            } else {
                let text = text.bytes().chain(std::iter::repeat(b' '));
                place.iter_mut().zip(text).for_each(|(place, c)| *place = c);
            }
        };
        text(8..40, "");
        text(40..72, label);
        text(190..574, "");
        text(574..702, "HEMULATOR");
        text(702..813, "");
        if is_long {
            // The names have 16 bits, level 3
            data[88..91].copy_from_slice(b"%/E");
        }
        data[80..88].copy_from_slice(&both32(blocks));
        data[120..124].copy_from_slice(&both16(1));
        data[124..128].copy_from_slice(&both16(1));
        data[128..132].copy_from_slice(&both16(BLOCK_SIZE as u16));
        data[132..140].copy_from_slice(&both32(self.path_table_size));
        let second = path_table + self.path_table_blocks();
        data[140..144].copy_from_slice(&path_table.to_le_bytes());
        data[148..152].copy_from_slice(&second.to_be_bytes());
        let root = &self.list[0];
        data[156..190].copy_from_slice(&record(&[0], root.block, root.size, true, date));
        // No dates
        for at in [813, 830, 847, 864] {
            data[at..at + 16].fill(b'0');
        }
        data[881] = 1;
        data[883..891].copy_from_slice(&id.to_le_bytes());
        data
    }

    fn path_table_blocks(&self) -> u32 {
        self.path_table_size.div_ceil(BLOCK_SIZE as u32)
    }
}

/// The contents of the disc: the directories, and files that stay where they are
struct Source {
    start: Vec<u8>,
    /// The first block, the length and the path of each file, in the order of the blocks
    files: Vec<(u32, u32, PathBuf)>,
    blocks: u32,
    /// The file that was read last, since the next access is usually there too
    open: Mutex<Option<(usize, File)>>,
}

impl SectorSource for Source {
    fn len(&self) -> u64 {
        self.blocks as u64 * BLOCK_SIZE as u64
    }

    fn read_at(&self, mut offset: u64, mut data: &mut [u8]) -> io::Result<()> {
        data.fill(0);
        let start = self.start.len() as u64;
        if offset < start {
            let from = &self.start[offset as usize..];
            let length = from.len().min(data.len());
            data[..length].copy_from_slice(&from[..length]);
            data = &mut data[length..];
            offset += length as u64;
        }
        while !data.is_empty() {
            let block = (offset / BLOCK_SIZE as u64) as u32;
            let after = self.files.partition_point(|(first, ..)| *first <= block);
            let Some(number) = after.checked_sub(1) else {
                return Ok(());
            };
            let (first, size, path) = &self.files[number];
            let begin = *first as u64 * BLOCK_SIZE as u64;
            let inside = offset - begin;
            let end = (*size as u64).next_multiple_of(BLOCK_SIZE as u64);
            let Some(left) = end.checked_sub(inside).filter(|left| *left > 0) else {
                return Ok(());
            };
            let length = left.min(data.len() as u64) as usize;
            let (part, rest) = data.split_at_mut(length);
            let used = (*size as u64).saturating_sub(inside).min(length as u64) as usize;
            if used > 0 {
                let mut open = self.open.lock().unwrap_or_else(|e| e.into_inner());
                if open.as_ref().is_none_or(|(other, _)| *other != number) {
                    *open = Some((number, File::open(path)?));
                }
                if let Some((_, file)) = &mut *open {
                    file.seek(SeekFrom::Start(inside))?;
                    file.read_exact(&mut part[..used])?;
                }
            }
            data = rest;
            offset += length as u64;
        }
        Ok(())
    }
}

/// Make a disc of files and folders. If it is a single folder, what is in that one is at the
/// top of the disc. The second result tells what was left out.
pub fn disc_of(paths: &[PathBuf]) -> Result<(Disc, Vec<String>), String> {
    let root = Item {
        long: String::new(),
        short: String::new(),
        path: PathBuf::new(),
        modified: SystemTime::UNIX_EPOCH,
        contents: Contents::Directory(Vec::new()),
    };
    let mut tree = Tree {
        items: vec![root],
        directories: 1,
        left_out: Vec::new(),
    };
    let mut label = "FILES".to_string();
    let added = match paths {
        [folder] if folder.is_dir() => {
            if let Some(name) = folder.file_name() {
                let name = name.to_string_lossy().to_ascii_uppercase();
                let wrong = |c: char| !c.is_ascii_alphanumeric();
                label = cut(&name.replace(wrong, "_"), 11).to_string();
            }
            tree.add_folder(0, folder, 1)
        }
        _ => tree.add_all(0, paths, 1),
    };
    added.map_err(|e| e.to_string())?;
    let Tree {
        mut items,
        left_out,
        ..
    } = tree;
    if items.len() == 1 {
        return Err(left_out
            .into_iter()
            .next()
            .unwrap_or("there are no files".into()));
    }

    // Windows XP says "The parameter is incorrect" for a directory without a date.
    let newest = items.iter().map(|item| item.modified).max();
    items[0].modified = newest.unwrap_or(SystemTime::UNIX_EPOCH);

    let mut hasher = DefaultHasher::new();
    for item in &items {
        (&item.path, item.modified).hash(&mut hasher);
    }
    let mut sets = [Names::Short, Names::Long].map(|names| Directories::new(&items, names));
    // Two volume descriptors and the end of them, two path tables for each set, the
    // directories, and the files
    let mut block = VOLUME_DESCRIPTOR_START + 3;
    let tables = [0, 1].map(|n: usize| {
        let first = block;
        block += 2 * sets[n].path_table_blocks();
        first
    });
    for set in &mut sets {
        set.place(&mut block);
    }
    let first_file = block;
    let mut files = Vec::new();
    for item in &mut items {
        if let Contents::File { size, block: place } = &mut item.contents {
            size.hash(&mut hasher);
            if *size > 0 {
                *place = block;
                files.push((block, *size, item.path.clone()));
                let after = block.checked_add(size.div_ceil(BLOCK_SIZE as u32));
                block = after.ok_or("the files are too large for a disc")?;
            }
        }
    }

    let mut start = vec![0; VOLUME_DESCRIPTOR_START as usize * BLOCK_SIZE];
    let (id, date) = (hasher.finish(), date(items[0].modified));
    for (set, table) in sets.iter().zip(tables) {
        start.extend(set.descriptor(&label, block, table, id, date));
    }
    start.extend(b"\xFFCD001\x01");
    let to_block = |start: &mut Vec<u8>| start.resize(start.len().next_multiple_of(BLOCK_SIZE), 0);
    to_block(&mut start);
    for set in &sets {
        for is_big in [false, true] {
            start.extend(set.path_table(&items, is_big));
            to_block(&mut start);
        }
    }
    for set in &sets {
        for number in 0..set.list.len() {
            start.extend(set.records(&items, number));
        }
    }
    debug_assert_eq!(start.len(), first_file as usize * BLOCK_SIZE);
    let source = Source {
        start,
        files,
        blocks: block,
        open: Mutex::new(None),
    };
    let disc = Disc::from_iso(Box::new(source)).map_err(|e| e.to_string())?;
    Ok((disc, left_out))
}

#[cfg(test)]
mod tests {
    use super::*;
    use emu_core::optical::iso9660::Iso9660;

    /// A new folder with files: their names and contents
    pub(crate) fn folder(name: &str, files: &[(&str, &[u8])]) -> PathBuf {
        let name = format!("hemu-files-disc-{}-{name}", std::process::id());
        let folder = std::env::temp_dir().join(name);
        let _ = fs::remove_dir_all(&folder);
        for (name, contents) in files {
            let path = folder.join(name);
            fs::create_dir_all(path.parent().unwrap()).unwrap();
            fs::write(path, contents).unwrap();
        }
        folder
    }

    /// The names in a directory with their block and size, read as Joliet says
    fn long_names(disc: &Disc, block: u32, size: u32) -> Vec<(String, u32, u32)> {
        let mut found = Vec::new();
        for n in 0..size / BLOCK_SIZE as u32 {
            let data = disc.read_data(block + n).unwrap();
            let mut at = 0;
            while at < data.len() && data[at] != 0 {
                let number = |at: usize| u32::from_le_bytes(data[at..at + 4].try_into().unwrap());
                assert!((1..=12).contains(&data[at + 19]), "a record has no date");
                let name = &data[at + 33..at + 33 + data[at + 32] as usize];
                let units = name
                    .chunks(2)
                    .map(|c| c.iter().fold(0, |v, b| v << 8 | *b as u16));
                let name = String::from_utf16(&units.collect::<Vec<_>>()).unwrap();
                found.push((name, number(at + 2), number(at + 10)));
                at += data[at] as usize;
            }
        }
        found
    }

    #[test]
    fn files_have_short_and_long_names() {
        let large: Vec<u8> = (0..5000u32).map(|n| (n % 251) as u8).collect();
        let dir = folder(
            "names",
            &[
                ("SETUP.EXE", b"MZ"),
                ("DATA-1.CAB", &large),
                ("A long name.with points.txt", b"long"),
                ("A long name.with commas.txt", b"other"),
                ("Bilder/Räksmörgås.png", b"png"),
                ("Bilder/Deep/readme", b"read me"),
                ("empty.dat", b""),
            ],
        );
        let (disc, left_out) = disc_of(std::slice::from_ref(&dir)).unwrap();
        assert_eq!(left_out, [""; 0]);
        let iso = Iso9660::open(&disc).unwrap();
        assert!(iso.volume_id.starts_with("HEMU_FILES"));
        assert_eq!(iso.read_file("SETUP.EXE").unwrap(), b"MZ");
        assert_eq!(iso.read_file("DATA-1.CAB").unwrap(), large);
        // In the order of the names on the host
        assert_eq!(iso.read_file("ALONGNAM.TXT").unwrap(), b"other");
        assert_eq!(iso.read_file("ALONGN~1.TXT").unwrap(), b"long");
        assert_eq!(iso.read_file("BILDER/DEEP/README").unwrap(), b"read me");
        assert_eq!(iso.read_file("BILDER/R_KSM_RG.PNG").unwrap(), b"png");
        assert_eq!(iso.read_file("EMPTY.DAT").unwrap(), b"");

        let joliet = disc.read_data(17).unwrap();
        assert_eq!((joliet[0], &joliet[88..91]), (2, &b"%/E"[..]));
        let number = |at: usize| u32::from_le_bytes(joliet[at..at + 4].try_into().unwrap());
        let root = long_names(&disc, number(158), number(166));
        let find = |list: &[(String, u32, u32)], name: &str| {
            let found = list.iter().find(|(other, ..)| other == name);
            found.unwrap_or_else(|| panic!("{name}: {list:?}")).clone()
        };
        let (_, block, size) = find(&root, "A long name.with points.txt;1");
        assert_eq!(&disc.read_data(block).unwrap()[..size as usize], b"long");
        let (_, block, size) = find(&root, "Bilder");
        find(&long_names(&disc, block, size), "Räksmörgås.png;1");
        fs::remove_dir_all(dir).unwrap();
    }

    /// Directories with more than one block, and path tables that agree with them
    #[test]
    fn many_files_and_folders() {
        let names: Vec<String> = (0..300)
            .map(|n| format!("folder number {}/file {n} with a name.txt", n % 90))
            .collect();
        let files = names.iter().map(|name| (name.as_str(), name.as_bytes()));
        let dir = folder("many", &files.collect::<Vec<_>>());
        let (disc, _) = disc_of(std::slice::from_ref(&dir)).unwrap();
        let iso = Iso9660::open(&disc).unwrap();
        let mut found = Vec::new();
        for folder in iso.read_dir(iso.root()).unwrap() {
            assert!(folder.is_dir);
            for file in iso.read_dir(&folder).unwrap() {
                found.push(String::from_utf8(iso.read(&file).unwrap()).unwrap());
            }
        }
        found.sort();
        let mut expected = names.clone();
        expected.sort();
        assert_eq!(found, expected);

        for descriptor in [16, 17] {
            let volume = disc.read_data(descriptor).unwrap();
            let number = |at: usize| u32::from_le_bytes(volume[at..at + 4].try_into().unwrap());
            let (size, first) = (number(132) as usize, number(140));
            let table: Vec<u8> = (0..size.div_ceil(BLOCK_SIZE) as u32)
                .flat_map(|n| disc.read_data(first + n).unwrap())
                .collect();
            let (mut at, mut count) = (0, 0);
            while at < size {
                // The directory at that block begins with a record of itself.
                let block = u32::from_le_bytes(table[at + 2..at + 6].try_into().unwrap());
                let itself = disc.read_data(block).unwrap();
                assert_eq!(itself[2..6], table[at + 2..at + 6]);
                at += 8 + (table[at] as usize).next_multiple_of(2);
                count += 1;
            }
            assert_eq!((at, count), (size, 91));
        }
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn loose_files_and_folders() {
        let dir = folder(
            "loose",
            &[("a.txt", b"1"), ("b/a.txt", b"2"), ("c/d.txt", b"3")],
        );
        let paths = ["a.txt", "b/a.txt", "c", "gone"].map(|name| dir.join(name));
        let (disc, left_out) = disc_of(&paths).unwrap();
        let iso = Iso9660::open(&disc).unwrap();
        assert_eq!(iso.volume_id, "FILES");
        assert_eq!(iso.read_file("A.TXT").unwrap(), b"1");
        assert_eq!(iso.read_file("A~1.TXT").unwrap(), b"2");
        assert_eq!(iso.read_file("C/D.TXT").unwrap(), b"3");
        // The directory itself, its parent and what was given
        let joliet = disc.read_data(17).unwrap();
        let number = |at: usize| u32::from_le_bytes(joliet[at..at + 4].try_into().unwrap());
        assert_eq!(long_names(&disc, number(158), number(166)).len(), 5);
        assert_eq!(left_out.len(), 1);
        assert!(disc_of(&[dir.join("gone")]).is_err());
        // A file that is not there any more cannot be read, and the rest can.
        fs::remove_file(dir.join("b/a.txt")).unwrap();
        assert!(iso.read_file("A~1.TXT").is_err());
        assert_eq!(iso.read_file("C/D.TXT").unwrap(), b"3");
        fs::remove_dir_all(dir).unwrap();
    }
}

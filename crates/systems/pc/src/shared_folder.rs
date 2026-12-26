//! A folder of the host as a hard disk
//!
//! DOS and Windows need no driver for a hard disk, so the folder becomes one: a
//! FAT16 volume in memory with a copy of the files. When the guest has written to
//! it, [`SharedFolder::sync`] finds what is different and does the same in the
//! folder.
//!
//! The files are the user's own, and a guest can have a damaged file system or
//! format the disk. Therefore:
//!
//! - Files that were in the folder are changed and renamed, but never deleted
//! - A file that changed on both sides is saved under another name
//! - What does not fit together in the file system is left alone, and tried again
//!   later: the guest may be in the middle of writing it

use crate::disk_image::{hard_disk_with_root, MAX_HARD_DISK_MB};
use chrono::{DateTime, Datelike, Local, NaiveDate, TimeZone, Timelike};
use emu_core::fat::volume::{
    directory_size, is_valid_name, Builder, Dir, DosTime, Entry, NewEntry, Volume, ARCHIVE,
    DIRECTORY, READ_ONLY,
};
use std::collections::hash_map::DefaultHasher;
use std::collections::{BTreeMap, HashSet};
use std::fs::{self, File, Metadata};
use std::hash::Hasher;
use std::io::{self, Read};
use std::ops::Range;
use std::path::{Path, PathBuf};
use std::time::SystemTime;

/// Sizes of the disk in MB, and of its clusters
const SIZES: [(u32, usize); 3] = [
    (504, 8 << 10),
    (1023, 16 << 10),
    (MAX_HARD_DISK_MB, 32 << 10),
];
/// Free space that a larger disk is chosen for
const FREE_BYTES: usize = 200 << 20;
/// Entries that the guest can add to the root directory
const FREE_ROOT_ENTRIES: usize = 512;
const MAX_ROOT_ENTRIES: usize = 16_384;
/// Folders inside each other. DOS has 260 characters for a path.
const MAX_DEPTH: usize = 100;
/// The Recycle Bin of the guest, which does not belong in the folder
const RECYCLE_BINS: [&str; 2] = ["RECYCLED", "RECYCLER"];
/// Ending of a file that is being written
const TEMPORARY: &str = ".hemu-tmp";

/// What happened in the folder
#[derive(Debug, Default)]
pub struct SyncReport {
    pub messages: Vec<String>,
    /// New problems. They are told once.
    pub errors: Vec<String>,
}

/// Size and time of a file of the host, by which a change is seen
type Stamp = (u64, Option<SystemTime>);

fn stamp(metadata: &Metadata) -> Stamp {
    (metadata.len(), metadata.modified().ok())
}

/// A file or directory of the host
struct HostEntry {
    /// Name for the guest
    name: String,
    path: PathBuf,
    stamp: Stamp,
    read_only: bool,
    /// Contents of a directory
    children: Option<Vec<HostEntry>>,
}

/// What both sides had when they were last the same
struct Known {
    path: PathBuf,
    directory: bool,
    cluster: u16,
    size: u32,
    modified: DosTime,
    /// Of the contents
    hash: u64,
    stamp: Stamp,
    /// Made by the guest, which may also delete it
    from_guest: bool,
    /// Deleted by the guest, and still in the folder
    gone: bool,
}

/// A file or directory that the guest has
struct GuestEntry {
    entry: Entry,
    /// Path with the names as the guest writes them
    path: String,
}

pub struct SharedFolder {
    root: PathBuf,
    /// By the guest's path in capitals, with `\`. A directory comes before what
    /// is in it.
    known: BTreeMap<String, Known>,
    /// Problems that the user knows about
    reported: HashSet<String>,
}

impl SharedFolder {
    /// Read a folder. Returns it with the image of the disk, and messages about
    /// what is not on it.
    pub fn open(root: &Path) -> Result<(Self, Vec<u8>, Vec<String>), String> {
        let mut folder = Self {
            root: root.to_path_buf(),
            known: BTreeMap::new(),
            reported: HashSet::new(),
        };
        let (image, skipped) = folder.build()?;
        Ok((folder, image, skipped))
    }

    pub fn path(&self) -> &Path {
        &self.root
    }

    /// Make the disk from what is in the folder now
    pub fn build(&mut self) -> Result<(Vec<u8>, Vec<String>), String> {
        let mut scan = Scan::default();
        let entries = scan
            .read(&self.root, 0)
            .map_err(|e| format!("Cannot read {}: {e}", self.root.display()))?;
        let names = entries.iter().map(|entry| &entry.name[..]);
        let root_entries = directory_size(names) / 32;
        let (size_mb, _) = SIZES
            .into_iter()
            .enumerate()
            .find(|(i, (mb, cluster))| {
                let last = i + 1 == SIZES.len();
                // The FATs, the root directory and the rest of the last cylinder
                // take less than 6 MB
                let room = (*mb as usize - 6) << 20;
                let free = if last { 0 } else { FREE_BYTES };
                scan.clusters(*cluster).saturating_add(free) <= room
            })
            .map(|(_, size)| size)
            .filter(|_| root_entries <= MAX_ROOT_ENTRIES)
            .ok_or_else(|| {
                format!(
                    "{} is too large: a disk has room for {MAX_HARD_DISK_MB} MB",
                    self.root.display()
                )
            })?;
        let root_entries = (root_entries + FREE_ROOT_ENTRIES).next_multiple_of(512);
        // The same folder is the same disk
        let mut hasher = DefaultHasher::new();
        hasher.write(self.root.to_string_lossy().as_bytes());
        let serial = hasher.finish() as u32;
        let (mut image, start) =
            hard_disk_with_root(size_mb, root_entries as u16, serial).map_err(|e| e.to_string())?;
        self.known.clear();
        let mut builder = Builder::new(&mut image[start..]).map_err(|e| e.to_string())?;
        let label = self.root.file_name().unwrap_or_default().to_string_lossy();
        builder.set_label(&label);
        self.fill(&mut builder, Dir::Root, "", entries, &mut scan.skipped)?;
        Ok((image, scan.skipped))
    }

    fn fill(
        &mut self,
        builder: &mut Builder,
        dir: Dir,
        parent: &str,
        entries: Vec<HostEntry>,
        skipped: &mut Vec<String>,
    ) -> Result<(), String> {
        let new: Vec<NewEntry> = entries
            .iter()
            .map(|entry| {
                let (kind, size) = match &entry.children {
                    Some(children) => {
                        let names = children.iter().map(|child| &child.name[..]);
                        (DIRECTORY, directory_size(names))
                    }
                    None => (ARCHIVE, entry.stamp.0 as usize),
                };
                NewEntry {
                    name: &entry.name,
                    attributes: kind | if entry.read_only { READ_ONLY } else { 0 },
                    modified: entry.stamp.1.map_or_else(DosTime::default, to_dos_time),
                    size,
                }
            })
            .collect();
        let placed = builder
            .add_entries(dir, &new)
            .map_err(|e| format!("{}: {e}", self.root.display()))?;
        let times: Vec<DosTime> = new.iter().map(|entry| entry.modified).collect();
        for ((entry, place), modified) in entries.into_iter().zip(placed).zip(times) {
            let path = format!("{parent}{}", entry.name);
            let directory = entry.children.is_some();
            let mut hash = 0;
            if !directory {
                let data = &mut builder.bytes()[place.range.clone()];
                if let Err(e) = File::open(&entry.path).and_then(|mut f| f.read_exact(data)) {
                    skipped.push(format!("{} was not read: {e}", entry.path.display()));
                }
                hash = hash_of(data);
            }
            let known = Known {
                path: entry.path,
                directory,
                cluster: place.cluster,
                size: if directory { 0 } else { entry.stamp.0 as u32 },
                modified,
                hash,
                stamp: entry.stamp,
                from_guest: false,
                gone: false,
            };
            self.known.insert(key(&path), known);
            if let Some(children) = entry.children {
                let dir = Dir::Cluster(place.cluster);
                self.fill(builder, dir, &format!("{path}\\"), children, skipped)?;
            }
        }
        Ok(())
    }

    /// Whether the folder has something else than the disk, so that the disk
    /// must be made again to show it
    pub fn is_outdated(&self) -> bool {
        let mut scan = Scan::default();
        let Ok(entries) = scan.read(&self.root, 0) else {
            // Keep what there is if the folder cannot be read
            return false;
        };
        let mut left: BTreeMap<&Path, &Known> = self
            .known
            .values()
            .map(|known| (known.path.as_path(), known))
            .collect();
        fn same(entries: &[HostEntry], left: &mut BTreeMap<&Path, &Known>) -> bool {
            entries.iter().all(|entry| {
                let known = left.remove(entry.path.as_path());
                known.is_some_and(|known| {
                    let children = entry.children.as_deref();
                    known.directory == children.is_some()
                        && !known.gone
                        && (known.directory || known.stamp == entry.stamp)
                        && children.is_none_or(|children| same(children, left))
                })
            })
        }
        !same(&entries, &mut left) || !left.is_empty()
    }

    /// Do what the guest has done on the disk in the folder as well. `changed` has
    /// the parts of the image that were written since the last time. Without an
    /// error everything has been saved. Else it can be tried again.
    pub fn sync(
        &mut self,
        image: &[u8],
        changed: &[Range<usize>],
        report: &mut SyncReport,
    ) -> Result<(), ()> {
        if !self.root.is_dir() {
            let gone = format!("{} is not there any more", self.root.display());
            self.problem(report, gone);
            return Err(());
        }
        let start = partition_start(image);
        let volume = match Volume::open(image.get(start..).unwrap_or_default()) {
            Ok(volume) => volume,
            Err(e) => {
                let error = format!("Nothing is saved in {}: {e}", self.root.display());
                self.problem(report, error);
                return Err(());
            }
        };
        let mut guest = BTreeMap::new();
        let mut visited = HashSet::new();
        // Directories that make no sense say nothing about what is deleted
        read_guest(&volume, Dir::Root, "", &mut visited, &mut guest).map_err(|_| ())?;

        let mut complete = true;
        self.follow_moved_directories(&guest, report);
        for (key, item) in &guest {
            let done = if item.entry.is_directory() {
                self.make_directory(key, item, report)
            } else {
                self.save_file(key, item, &guest, &volume, start, changed, report)
            };
            complete &= done.is_ok();
        }
        self.remove_deleted(&guest, report);
        if complete {
            Ok(())
        } else {
            Err(())
        }
    }

    /// Tell about a problem that is new
    fn problem(&mut self, report: &mut SyncReport, text: String) {
        if self.reported.insert(text.clone()) {
            report.errors.push(text);
        }
    }

    /// Path in the folder for a path of the guest. Its directory is there already.
    fn host_path(&self, path: &str) -> Option<PathBuf> {
        let (parent, name) = match path.rsplit_once('\\') {
            Some((parent, name)) => {
                let known = self.known.get(&key(parent))?;
                (known.path.clone(), name)
            }
            None => (self.root.clone(), path),
        };
        // Nothing that the guest writes leads out of the folder
        let safe = is_valid_name(name) && !is_device(name) && !name.ends_with(TEMPORARY);
        safe.then(|| parent.join(name))
    }

    /// A directory with another name but the same place and the same contents has
    /// been moved.
    fn follow_moved_directories(
        &mut self,
        guest: &BTreeMap<String, GuestEntry>,
        report: &mut SyncReport,
    ) {
        for (new, item) in guest.iter().filter(|(_, item)| item.entry.is_directory()) {
            if self.known.contains_key(new) {
                continue;
            }
            let old = self.known.iter().find(|(old, known)| {
                known.directory
                    && !known.gone
                    && known.cluster == item.entry.cluster
                    && !guest.contains_key(*old)
            });
            let Some((old, known)) = old else { continue };
            // Another directory can have got the same place
            let inside = |dir: &str| format!("{dir}\\");
            let (old, old_path) = (old.clone(), known.path.clone());
            let children: Vec<String> = self
                .known
                .range(inside(&old)..)
                .map(|(key, _)| key.clone())
                .take_while(|key| key.starts_with(&inside(&old)))
                .collect();
            let moved = children.is_empty()
                || children
                    .iter()
                    .any(|child| guest.contains_key(&format!("{new}{}", &child[old.len()..])));
            let Some(new_path) = self.host_path(&item.path).filter(|_| moved) else {
                continue;
            };
            if exists(&new_path) && !same_file(&new_path, &old_path) {
                continue;
            }
            if let Err(e) = fs::rename(&old_path, &new_path) {
                let text = format!("{} was not renamed: {e}", old_path.display());
                self.problem(report, text);
                continue;
            }
            report.messages.push(format!(
                "Renamed {} to {}",
                old_path.display(),
                new_path.display()
            ));
            for child in children.into_iter().chain([old.clone()]) {
                let mut known = self.known.remove(&child).unwrap();
                if let Ok(rest) = known.path.strip_prefix(&old_path) {
                    known.path = match rest.as_os_str().is_empty() {
                        true => new_path.clone(),
                        false => new_path.join(rest),
                    };
                }
                let child = format!("{new}{}", &child[old.len()..]);
                self.known.insert(child, known);
            }
        }
    }

    fn make_directory(
        &mut self,
        key: &str,
        item: &GuestEntry,
        report: &mut SyncReport,
    ) -> Result<(), ()> {
        if let Some(known) = self.known.get_mut(key).filter(|known| known.directory) {
            known.cluster = item.entry.cluster;
            known.gone = false;
            // The user may have deleted it
            return fs::create_dir_all(&known.path).map_err(|_| ());
        }
        let Some(path) = self.host_path(&item.path) else {
            self.problem(report, format!("{} cannot be saved", item.path));
            return Err(());
        };
        let was_there = is_real_directory(&path);
        if !was_there {
            if let Err(e) = fs::create_dir(&path) {
                self.problem(report, format!("{} was not made: {e}", path.display()));
                return Err(());
            }
        }
        let known = Known {
            path,
            directory: true,
            cluster: item.entry.cluster,
            size: 0,
            modified: item.entry.modified,
            hash: 0,
            stamp: (0, None),
            from_guest: !was_there,
            gone: false,
        };
        self.known.insert(key.to_string(), known);
        Ok(())
    }

    #[allow(clippy::too_many_arguments)]
    fn save_file(
        &mut self,
        key: &str,
        item: &GuestEntry,
        guest: &BTreeMap<String, GuestEntry>,
        volume: &Volume,
        start: usize,
        changed: &[Range<usize>],
        report: &mut SyncReport,
    ) -> Result<(), ()> {
        let entry = &item.entry;
        // An error here is often a file that the guest is still writing
        let places = volume.file_ranges(entry).map_err(|_| ())?;
        if let Some(known) = self.known.get(key) {
            let written = places.iter().any(|place| {
                let place = place.start + start..place.end + start;
                changed
                    .iter()
                    .any(|range| range.start < place.end && place.start < range.end)
            });
            let same = !known.gone
                && !known.directory
                && !written
                && (known.cluster, known.size, known.modified)
                    == (entry.cluster, entry.size, entry.modified);
            if same {
                return Ok(());
            }
        }
        let data = volume.read_file(entry).map_err(|_| ())?;
        let hash = hash_of(&data);
        let now = |path: &Path| fs::symlink_metadata(path).ok().map(|m| stamp(&m));

        if !self.known.contains_key(key) {
            // Renamed or moved: the same data in the same place
            let old = self.known.iter().find(|(old, known)| {
                !known.directory
                    && !known.gone
                    && entry.size != 0
                    && (known.cluster, known.size, known.hash) == (entry.cluster, entry.size, hash)
                    && !guest.contains_key(*old)
            });
            let old = old.map(|(old, known)| (old.clone(), known.path.clone(), known.stamp));
            if let (Some((old, from, stamp)), Some(to)) = (old, self.host_path(&item.path)) {
                let free = !exists(&to) || same_file(&to, &from);
                if free && now(&from) == Some(stamp) && fs::rename(&from, &to).is_ok() {
                    report
                        .messages
                        .push(format!("Renamed {} to {}", from.display(), to.display()));
                    let mut known = self.known.remove(&old).unwrap();
                    known.path = to;
                    known.modified = entry.modified;
                    self.known.insert(key.to_string(), known);
                    return Ok(());
                }
            }
        }

        let known = self.known.get(key).filter(|known| !known.directory);
        let mut from_guest = known.is_none_or(|known| known.from_guest);
        let target = match known {
            Some(known) if known.hash == hash && known.size == entry.size => {
                let known = self.known.get_mut(key).unwrap();
                known.cluster = entry.cluster;
                known.modified = entry.modified;
                known.gone = false;
                return Ok(());
            }
            Some(known) => {
                let host = now(&known.path);
                let unchanged = host.is_none() || host == Some(known.stamp);
                Some((known.path.clone(), unchanged))
            }
            None => self.host_path(&item.path).map(|path| {
                let free = !exists(&path);
                (path, free)
            }),
        };
        let Some((mut path, free)) = target else {
            self.problem(report, format!("{} cannot be saved", item.path));
            return Err(());
        };
        let has_same = |path: &Path| {
            let regular = fs::symlink_metadata(path).is_ok_and(|m| m.is_file());
            regular && fs::read(path).is_ok_and(|other| other == data)
        };
        if !free && has_same(&path) {
            from_guest = false;
        } else {
            if !free {
                // Both have changed it. The one of the user stays as it is.
                let other = other_name(&path);
                self.problem(
                    report,
                    format!(
                        "{} was changed on both sides. The one from the PC is {}",
                        path.display(),
                        other.display()
                    ),
                );
                path = other;
                from_guest = true;
            }
            if let Err(e) = write_file(&path, &data, entry.modified) {
                self.problem(report, format!("{} was not saved: {e}", path.display()));
                return Err(());
            }
            report.messages.push(format!("Saved {}", path.display()));
        }
        let known = Known {
            directory: false,
            cluster: entry.cluster,
            size: entry.size,
            modified: entry.modified,
            hash,
            stamp: now(&path).unwrap_or_default(),
            from_guest,
            gone: false,
            path,
        };
        self.known.insert(key.to_string(), known);
        Ok(())
    }

    fn remove_deleted(&mut self, guest: &BTreeMap<String, GuestEntry>, report: &mut SyncReport) {
        let deleted: Vec<String> = self
            .known
            .iter()
            .filter(|(key, known)| !known.gone && !guest.contains_key(*key))
            .map(|(key, _)| key.clone())
            .collect();
        // What is in a directory goes before it
        for key in deleted.into_iter().rev() {
            let known = self.known.get_mut(&key).unwrap();
            let removed = if !known.from_guest {
                false
            } else if known.directory {
                fs::remove_dir(&known.path).is_ok()
            } else {
                let host = fs::symlink_metadata(&known.path);
                host.is_ok_and(|m| stamp(&m) == known.stamp) && fs::remove_file(&known.path).is_ok()
            };
            if removed {
                report
                    .messages
                    .push(format!("Deleted {}", known.path.display()));
                self.known.remove(&key);
            } else {
                known.gone = true;
            }
        }
    }
}

/// Reads the folder
#[derive(Default)]
struct Scan {
    /// Sizes of the files and directories
    sizes: Vec<usize>,
    total: usize,
    skipped: Vec<String>,
}

impl Scan {
    /// Bytes on a disk with clusters of this size
    fn clusters(&self, cluster: usize) -> usize {
        let sizes = self.sizes.iter();
        sizes.map(|size| size.next_multiple_of(cluster)).sum()
    }

    fn read(&mut self, dir: &Path, depth: usize) -> io::Result<Vec<HostEntry>> {
        let mut entries = Vec::new();
        let mut names = HashSet::new();
        let mut files: Vec<_> = fs::read_dir(dir)?.collect::<Result<_, _>>()?;
        files.sort_by_key(|file| file.file_name());
        for file in files {
            let path = file.path();
            let name = file.file_name().to_string_lossy().into_owned();
            // Left from a file that could not be written
            if name.ends_with(TEMPORARY) {
                continue;
            }
            let mut skip = |why: &str| {
                let text = format!("{} is not on the disk: {why}", path.display());
                self.skipped.push(text);
            };
            // Not of what a link points at, which can be anywhere
            let metadata = match file.metadata() {
                Ok(metadata) => metadata,
                Err(e) => {
                    skip(&e.to_string());
                    continue;
                }
            };
            let name: String = name
                .chars()
                .map(|c| match c {
                    _ if c.is_control() || r#"\/:*?"<>|"#.contains(c) => '_',
                    _ => c,
                })
                .collect();
            if !is_valid_name(&name) {
                skip("DOS cannot have this name");
                continue;
            }
            if !names.insert(key(&name)) {
                skip("another file has the same name");
                continue;
            }
            let children = if metadata.is_dir() {
                if depth == MAX_DEPTH {
                    skip("it is too deep");
                    continue;
                }
                match self.read(&path, depth + 1) {
                    Ok(children) => Some(children),
                    Err(e) => {
                        let text = format!("{} is not on the disk: {e}", path.display());
                        self.skipped.push(text);
                        continue;
                    }
                }
            } else if !metadata.is_file() {
                skip("it is a link or a device");
                continue;
            } else if let Err(e) = File::open(&path) {
                skip(&e.to_string());
                continue;
            } else {
                None
            };
            let size = match &children {
                Some(children) => directory_size(children.iter().map(|child| &child.name[..])),
                None => metadata.len() as usize,
            };
            self.sizes.push(size);
            self.total = self.total.saturating_add(size);
            entries.push(HostEntry {
                name,
                read_only: children.is_none() && metadata.permissions().readonly(),
                stamp: stamp(&metadata),
                path,
                children,
            });
            // No need to go on in a folder that is much too large
            if self.total > (MAX_HARD_DISK_MB as usize) << 20 {
                break;
            }
        }
        Ok(entries)
    }
}

/// All files and directories of the guest by [`key`]
fn read_guest(
    volume: &Volume,
    dir: Dir,
    parent: &str,
    visited: &mut HashSet<u16>,
    guest: &mut BTreeMap<String, GuestEntry>,
) -> Result<(), emu_core::fat::volume::FatError> {
    use emu_core::fat::volume::FatError;
    for entry in volume.read_dir(dir)? {
        if dir == Dir::Root && RECYCLE_BINS.contains(&&entry.name.to_uppercase()[..]) {
            continue;
        }
        let path = format!("{parent}{}", entry.name);
        let inside = entry.is_directory().then_some(entry.cluster);
        guest.insert(
            key(&path),
            GuestEntry {
                entry,
                path: path.clone(),
            },
        );
        if let Some(cluster) = inside {
            // Also a directory that is inside itself
            if !visited.insert(cluster) {
                return Err(FatError::Damaged);
            }
            let dir = Dir::Cluster(cluster);
            read_guest(volume, dir, &format!("{path}\\"), visited, guest)?;
        }
    }
    Ok(())
}

/// Where the volume of the first partition starts in the image
fn partition_start(image: &[u8]) -> usize {
    let entry = image.get(0x1BE + 8..0x1BE + 12);
    let lba = entry.map_or(0, |b| u32::from_le_bytes(b.try_into().unwrap()));
    lba as usize * 512
}

/// DOS does not tell capitals from small letters
fn key(path: &str) -> String {
    path.to_uppercase()
}

fn hash_of(data: &[u8]) -> u64 {
    let mut hasher = DefaultHasher::new();
    hasher.write(data);
    hasher.finish()
}

fn exists(path: &Path) -> bool {
    fs::symlink_metadata(path).is_ok()
}

fn is_real_directory(path: &Path) -> bool {
    fs::symlink_metadata(path).is_ok_and(|m| m.is_dir())
}

/// Whether two names are the same file, when only capitals differ
fn same_file(a: &Path, b: &Path) -> bool {
    a.to_string_lossy().to_uppercase() == b.to_string_lossy().to_uppercase()
        && matches!((fs::canonicalize(a), fs::canonicalize(b)), (Ok(a), Ok(b)) if a == b)
}

/// Whether Windows takes the name for a device, as `COM1.TXT`
fn is_device(name: &str) -> bool {
    let base = name.split('.').next().unwrap_or(name).trim_end();
    let base = base.to_uppercase();
    let numbered = |prefix| {
        let number = base.strip_prefix(prefix);
        number.is_some_and(|n: &str| n.chars().count() == 1 && n != "0")
    };
    ["CON", "PRN", "AUX", "NUL"].contains(&&base[..]) || numbered("COM") || numbered("LPT")
}

/// `name (PC).txt`, or with a number if there is one
fn other_name(path: &Path) -> PathBuf {
    let stem = path.file_stem().unwrap_or_default().to_string_lossy();
    let extension = path.extension().map(|e| e.to_string_lossy());
    let extension = extension.map_or(String::new(), |e| format!(".{e}"));
    (1..)
        .map(|n| {
            let number = if n == 1 {
                String::new()
            } else {
                format!(" {n}")
            };
            path.with_file_name(format!("{stem} (PC{number}){extension}"))
        })
        .find(|path| !exists(path))
        .unwrap()
}

/// Write a file with the time that it has on the disk. The old one is there until
/// the new one is complete.
fn write_file(path: &Path, data: &[u8], modified: DosTime) -> io::Result<()> {
    let mut temporary = path.as_os_str().to_owned();
    temporary.push(TEMPORARY);
    let temporary = PathBuf::from(temporary);
    let written = fs::write(&temporary, data).and_then(|()| {
        if let Some(time) = from_dos_time(modified) {
            // Only the time is wrong without it
            let file = File::options().write(true).open(&temporary)?;
            let _ = file.set_modified(time);
        }
        fs::rename(&temporary, path)
    });
    written.inspect_err(|_| {
        let _ = fs::remove_file(&temporary);
    })
}

/// The PC has the local time
fn to_dos_time(time: SystemTime) -> DosTime {
    let time = DateTime::<Local>::from(time);
    let year = time.year().clamp(1980, 2107) - 1980;
    DosTime {
        date: (year as u16) << 9 | (time.month() as u16) << 5 | (time.day() as u16),
        time: (time.hour() as u16) << 11 | (time.minute() as u16) << 5 | (time.second() as u16 / 2),
    }
}

fn from_dos_time(DosTime { date, time }: DosTime) -> Option<SystemTime> {
    let [date, time] = [date as u32, time as u32];
    let day = NaiveDate::from_ymd_opt(1980 + (date >> 9) as i32, date >> 5 & 15, date & 31)?;
    let time = day.and_hms_opt(time >> 11, time >> 5 & 63, (time & 31) * 2)?;
    Some(Local.from_local_datetime(&time).earliest()?.into())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A folder of its own for each test, deleted at the end
    struct TestFolder(PathBuf);

    impl TestFolder {
        fn new(name: &str) -> Self {
            let dir = std::env::temp_dir();
            let dir = dir.join(format!("hemu-folder-{name}-{}", std::process::id()));
            let _ = fs::remove_dir_all(&dir);
            fs::create_dir_all(&dir).unwrap();
            Self(dir)
        }

        fn write(&self, name: &str, text: &str) {
            let path = self.0.join(name);
            fs::create_dir_all(path.parent().unwrap()).unwrap();
            fs::write(path, text).unwrap();
        }

        /// Everything in the folder: paths and texts, in order
        fn list(&self) -> Vec<String> {
            fn add(root: &Path, dir: &Path, list: &mut Vec<String>) {
                for entry in fs::read_dir(dir).unwrap() {
                    let path = entry.unwrap().path();
                    let name = path.strip_prefix(root).unwrap().to_string_lossy();
                    let name = name.replace('\\', "/");
                    if path.is_dir() {
                        list.push(format!("{name}/"));
                        add(root, &path, list);
                    } else {
                        let text = fs::read_to_string(&path).unwrap();
                        list.push(format!("{name}={text}"));
                    }
                }
            }
            let mut list = Vec::new();
            add(&self.0, &self.0, &mut list);
            list.sort();
            list
        }

        fn open(&self) -> (SharedFolder, Vec<u8>) {
            let (folder, image, skipped) = SharedFolder::open(&self.0).unwrap();
            assert!(skipped.is_empty(), "{skipped:?}");
            (folder, image)
        }
    }

    impl Drop for TestFolder {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    /// Save everything on the disk
    fn sync_image(folder: &mut SharedFolder, image: &[u8], report: &mut SyncReport) -> bool {
        let all = 0..image.len();
        folder
            .sync(image, std::slice::from_ref(&all), report)
            .is_ok()
    }

    /// Let the guest have `files` on the disk instead, and save that. They get
    /// their places on the disk in the order of the names.
    fn sync(folder: &mut SharedFolder, files: &[(&str, &str)]) -> (SyncReport, bool) {
        static NUMBER: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
        let number = NUMBER.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        let guest = TestFolder::new(&format!("guest{number}"));
        for (name, text) in files {
            guest.write(name, text);
        }
        let image = guest.open().1;
        let mut report = SyncReport::default();
        let saved = sync_image(folder, &image, &mut report);
        (report, saved)
    }

    #[test]
    fn sizes_have_the_clusters_that_are_counted_with() {
        for (mb, cluster) in SIZES {
            let (image, start) = hard_disk_with_root(mb, 512, 0).unwrap();
            assert_eq!(image[start + 13] as usize * 512, cluster);
            assert_eq!(partition_start(&image), start);
            assert!(image.len() > (mb as usize - 5) << 20);
        }
    }

    #[test]
    fn dos_time_is_local_time() {
        let time = DosTime {
            date: 45 << 9 | 7 << 5 | 14,
            time: 13 << 11 | 37 << 5 | 21,
        };
        assert_eq!(to_dos_time(from_dos_time(time).unwrap()), time);
        assert!(from_dos_time(DosTime::default()).is_none());
    }

    #[test]
    fn device_names() {
        for name in ["con", "Com1.txt", "LPT9", "nul .x", "aux.tar.gz"] {
            assert!(is_device(name), "{name}");
        }
        for name in ["console", "com", "com10", "com0", "LPTX1", "a.con"] {
            assert!(!is_device(name), "{name}");
        }
    }

    #[test]
    fn the_guest_changes_makes_and_renames_files() {
        let dir = TestFolder::new("changes");
        dir.write("a.txt", "one");
        dir.write("b.txt", "two");
        dir.write("c.txt", "three");
        dir.write("same.txt", "same");
        let (mut folder, image) = dir.open();
        // Nothing is different
        let mut report = SyncReport::default();
        assert!(sync_image(&mut folder, &image, &mut report));
        assert!(report.messages.is_empty() && !folder.is_outdated());

        let files = [
            ("a.txt", "ONE!"),
            ("bb long name.txt", "two"),
            ("c.txt", "three"),
            ("new/deep/d.txt", "four"),
            ("same.txt", "same"),
        ];
        let (report, saved) = sync(&mut folder, &files);
        assert!(saved && report.errors.is_empty(), "{report:?}");
        assert_eq!(report.messages.len(), 3, "{report:?}");
        let expected = [
            "a.txt=ONE!",
            "bb long name.txt=two",
            "c.txt=three",
            "new/",
            "new/deep/",
            "new/deep/d.txt=four",
            "same.txt=same",
        ];
        assert_eq!(dir.list(), expected);
        assert!(!folder.is_outdated());
        let (report, _) = sync(&mut folder, &files);
        assert!(report.messages.is_empty(), "{report:?}");
    }

    #[test]
    fn a_renamed_directory_keeps_its_files() {
        let dir = TestFolder::new("directory");
        dir.write("dir/sub/a.txt", "one");
        dir.write("dir/b.txt", "two");
        let (mut folder, _) = dir.open();
        let files = [("map/sub/a.txt", "one"), ("map/b.txt", "changed")];
        let (report, saved) = sync(&mut folder, &files);
        assert!(saved && report.errors.is_empty(), "{report:?}");
        let expected = ["map/", "map/b.txt=changed", "map/sub/", "map/sub/a.txt=one"];
        assert_eq!(dir.list(), expected);
        assert!(!folder.is_outdated());
    }

    #[test]
    fn files_of_the_user_are_not_deleted() {
        let dir = TestFolder::new("delete");
        dir.write("mine/a.txt", "one");
        let (mut folder, _) = dir.open();
        let mine = ("mine/a.txt", "one");
        sync(&mut folder, &[mine, ("temp/x.tmp", "x")]);
        assert!(dir.list().contains(&"temp/x.tmp=x".to_string()));
        // What the guest has made is its own
        sync(&mut folder, &[]);
        assert_eq!(dir.list(), ["mine/", "mine/a.txt=one"]);
        assert!(folder.is_outdated());
        // A program that saves by deleting the old file
        sync(&mut folder, &[("mine/a.txt", "new")]);
        assert_eq!(dir.list(), ["mine/", "mine/a.txt=new"]);
        // Another directory in the place of a deleted one
        sync(&mut folder, &[("other/b.txt", "two")]);
        let expected = ["mine/", "mine/a.txt=new", "other/", "other/b.txt=two"];
        assert_eq!(dir.list(), expected);
        // The Recycle Bin stays on the disk
        sync(&mut folder, &[("RECYCLED/DC0.TXT", "two")]);
        assert_eq!(dir.list(), ["mine/", "mine/a.txt=new"]);
    }

    #[test]
    fn changes_on_both_sides_are_both_kept() {
        let dir = TestFolder::new("both");
        dir.write("a.txt", "one");
        let (mut folder, _) = dir.open();
        dir.write("a.txt", "of the user");
        dir.write("b.txt", "of the user");
        assert!(folder.is_outdated());
        let files = [("A.TXT", "of the PC"), ("b.txt", "of the PC")];
        let (report, saved) = sync(&mut folder, &files);
        assert!(saved);
        assert_eq!(report.errors.len(), 2, "{report:?}");
        let expected = [
            "a (PC).txt=of the PC",
            "a.txt=of the user",
            "b (PC).txt=of the PC",
            "b.txt=of the user",
        ];
        assert_eq!(dir.list(), expected);
        let (report, _) = sync(&mut folder, &files);
        assert!(report.errors.is_empty() && report.messages.is_empty());
    }

    #[test]
    fn a_damaged_disk_changes_nothing() {
        let dir = TestFolder::new("damaged");
        dir.write("a.txt", "one");
        dir.write("dir/b.txt", "two");
        let (mut folder, image) = dir.open();
        let mut report = SyncReport::default();
        let blank = vec![0; image.len()];
        assert!(!sync_image(&mut folder, &blank, &mut report));
        assert!(!sync_image(&mut folder, &blank, &mut report));
        assert_eq!(report.errors.len(), 1, "told once: {report:?}");
        // Links of all files gone, as when the FAT is not written yet
        let mut halfway = image.clone();
        halfway[partition_start(&image) + 512 + 4..][..200].fill(0);
        assert!(!sync_image(&mut folder, &halfway, &mut report));
        assert_eq!(dir.list(), ["a.txt=one", "dir/", "dir/b.txt=two"]);
    }

    #[test]
    fn names_that_are_not_safe_stay_out_of_the_folder() {
        let dir = TestFolder::new("names");
        dir.write("a.txt", "one");
        let (mut folder, image) = dir.open();
        // The long name of the file, in the root directory after the label
        let start = partition_start(&image);
        let long = image[start..]
            .windows(12)
            .position(|w| w == [0x41, b'a', 0, b'.', 0, b't', 0, b'x', 0, b't', 0, 0x0F])
            .unwrap();
        for name in ["../x", "..\\xy", "a:b.t"] {
            let mut image = image.clone();
            let slot = &mut image[start + long..][..32];
            for (i, c) in name.bytes().enumerate() {
                slot[1 + i * 2] = c;
            }
            let mut report = SyncReport::default();
            assert!(!sync_image(&mut folder, &image, &mut report));
            assert_eq!(report.errors.len(), 1, "{report:?}");
        }
        assert_eq!(dir.list(), ["a.txt=one"]);
        assert!(!dir.0.parent().unwrap().join("x").exists());
    }

    #[test]
    fn what_cannot_be_on_the_disk_is_told() {
        let dir = TestFolder::new("skipped");
        dir.write("a.txt", "one");
        #[cfg(unix)]
        {
            dir.write("A.TXT", "two");
            std::os::unix::fs::symlink("/", dir.0.join("link")).unwrap();
        }
        let (folder, _, skipped) = SharedFolder::open(&dir.0).unwrap();
        assert_eq!(skipped.len(), if cfg!(unix) { 2 } else { 0 });
        assert_eq!(folder.known.len(), 1);
        assert!(!folder.is_outdated());
        assert!(SharedFolder::open(&dir.0.join("missing")).is_err());
    }
}

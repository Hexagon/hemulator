//! The games and projects in the folders that the user has chosen, and a small picture
//! of each one that has been played.
//!
//! Nothing is copied, changed or downloaded. What a file is for is found from its
//! contents once, and kept in the data folder until the file changes.

use crate::archive::{self, GAME_EXTENSIONS};
use crate::hemu_project::{is_project, HemuProject};
use crate::loader;
use crate::rom_detect::SystemType;
use crate::storage;
use emu_core::optical::cue::CueSheet;
use emu_core::types::Frame;
use png::{BitDepth, ColorType, Decoder, Encoder};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::collections::{HashMap, HashSet};
use std::fs::{self, File};
use std::io::{self, BufReader, Read};
use std::path::{Path, PathBuf};
use std::sync::mpsc::{self, Receiver, Sender};
use std::thread;
use std::time::UNIX_EPOCH;

/// Folders in folders are searched this deep.
const MAX_DEPTH: usize = 8;
/// Of a larger file only the start is read to see what it is.
const MAX_READ: u64 = 64 << 20;
const HEAD_SIZE: u64 = 2 << 20;
/// Height of the saved pictures
const PICTURE_HEIGHT: usize = 180;
const MAX_PICTURE_WIDTH: usize = 480;
const CACHE_FILE: &str = "library.json";
/// Raised when more files are recognized, so that those without a system are read again
const DETECTION: u32 = 1;
const PICTURES: &str = "library";

/// A file that can be opened
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Game {
    pub path: PathBuf,
    /// For the user
    pub name: String,
    pub system: Option<SystemType>,
}

/// What a search has found
#[derive(Debug, PartialEq, Eq)]
pub enum Found {
    /// One of the files that were asked for, which is still there
    Recent(Game),
    /// A file in the folder with this number
    InFolder(usize, Game),
    /// The folder with this number cannot be read.
    NoFolder(usize),
}

/// What was found out about a file, and how the file was then
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
struct Known {
    size: u64,
    changed: u64,
    /// Id of the system. `None` for a file that is not for any.
    system: Option<String>,
    /// The [`DETECTION`] that found it
    #[serde(default)]
    detection: u32,
}

/// Look for games in another thread. The recent files come first, then what is in the
/// folders. The search ends when the receiver is dropped.
pub fn search(recent: Vec<PathBuf>, folders: Vec<PathBuf>) -> Receiver<Found> {
    let (sender, receiver) = mpsc::channel();
    let search = move || {
        let cache = storage::data_dir().join(CACHE_FILE);
        let text = fs::read(&cache).unwrap_or_default();
        // A damaged list is only made again.
        let known = serde_json::from_slice(&text).unwrap_or_default();
        let mut search = Search {
            found: sender,
            known,
            used: HashMap::new(),
        };
        let done = search.run(recent, &folders);
        if done.is_ok() && search.used != search.known {
            let saved = serde_json::to_vec(&search.used).map_err(io::Error::from);
            if let Err(e) = saved.and_then(|text| storage::write_atomic(&cache, &text)) {
                eprintln!("Warning: {} was not saved: {e}", cache.display());
            }
        }
    };
    if let Err(e) = thread::Builder::new().name("library".into()).spawn(search) {
        eprintln!("Warning: The library was not searched: {e}");
    }
    receiver
}

/// Nobody waits for the result any more.
struct Dropped;

struct Search {
    found: Sender<Found>,
    known: HashMap<String, Known>,
    /// Those of `known` that are still true, and the new ones
    used: HashMap<String, Known>,
}

impl Search {
    fn run(&mut self, recent: Vec<PathBuf>, folders: &[PathBuf]) -> Result<(), Dropped> {
        for path in recent {
            // The user has opened it, so it is a game whatever it looks like.
            if archive::size(&path).is_ok() {
                let system = self.system_of(&path);
                self.send(Found::Recent(game(path, system)))?;
            }
        }
        let mut seen = HashSet::new();
        for (number, folder) in folders.iter().enumerate() {
            if self.folder(number, folder, 0, &mut seen)?.is_err() {
                self.send(Found::NoFolder(number))?;
            }
        }
        Ok(())
    }

    fn send(&self, found: Found) -> Result<(), Dropped> {
        self.found.send(found).map_err(|_| Dropped)
    }

    fn folder(
        &mut self,
        number: usize,
        folder: &Path,
        depth: usize,
        seen: &mut HashSet<PathBuf>,
    ) -> Result<io::Result<()>, Dropped> {
        // Also ends a circle of links
        let is_new = fs::canonicalize(folder).map(|real| seen.insert(real));
        match is_new {
            Ok(true) => {}
            Ok(false) => return Ok(Ok(())),
            Err(e) => return Ok(Err(e)),
        }
        let entries = match fs::read_dir(folder) {
            Ok(entries) => entries,
            Err(e) => return Ok(Err(e)),
        };
        let is_hidden = |path: &PathBuf| {
            let name = path.file_name().unwrap_or_default();
            name.to_string_lossy().starts_with('.')
        };
        let paths = entries.filter_map(|entry| Some(entry.ok()?.path()));
        let mut paths: Vec<_> = paths.filter(|path| !is_hidden(path)).collect();
        paths.sort_by_cached_key(|path| path.to_string_lossy().to_lowercase());
        let (folders, mut files): (Vec<_>, Vec<_>) =
            paths.into_iter().partition(|path| path.is_dir());
        leave_out_parts(&mut files);
        for path in files {
            if let Some(system) = self.system_of(&path) {
                self.send(Found::InFolder(number, game(path, Some(system))))?;
            }
        }
        if depth < MAX_DEPTH {
            for folder in folders {
                // One that cannot be read is no reason to leave out the others.
                let _ = self.folder(number, &folder, depth + 1, seen)?;
            }
        }
        Ok(Ok(()))
    }

    fn system_of(&mut self, path: &Path) -> Option<SystemType> {
        let info = fs::metadata(archive_or_file(path)).ok()?;
        let changed = info.modified().ok();
        let changed = changed.and_then(|time| time.duration_since(UNIX_EPOCH).ok());
        let changed = changed.map_or(0, |time| time.as_secs());
        let key = path.to_string_lossy().into_owned();
        let known = self.known.get(&key);
        let known = known.filter(|known| known.size == info.len() && known.changed == changed);
        let known = known.filter(|k| k.system.is_some() || k.detection == DETECTION);
        let known = known.cloned().unwrap_or_else(|| Known {
            size: info.len(),
            changed,
            system: detect(path).map(|system| system.id().to_string()),
            detection: DETECTION,
        });
        let system = known.system.as_deref().and_then(SystemType::from_name);
        self.used.insert(key, known);
        system
    }
}

fn game(path: PathBuf, system: Option<SystemType>) -> Game {
    let name = path.file_stem().unwrap_or_default();
    Game {
        name: name.to_string_lossy().into_owned(),
        path,
        system,
    }
}

fn extension(path: &Path) -> String {
    let extension = path.extension().unwrap_or_default();
    extension.to_string_lossy().to_lowercase()
}

/// The file itself, or the archive that it is in
fn archive_or_file(path: &Path) -> &Path {
    let mut parents = path.ancestors();
    parents.find(|path| path.is_file()).unwrap_or(path)
}

/// Leave out files that are no games of their own: the tracks of a disc, and the data
/// beside a program for DOS.
fn leave_out_parts(files: &mut Vec<PathBuf>) {
    let name_of = |path: &Path| {
        let name = path.file_name().unwrap_or_default();
        name.to_string_lossy().to_lowercase()
    };
    let sheets = files.iter().filter(|path| extension(path) == "cue");
    let mut tracks = HashSet::new();
    for text in sheets.filter_map(|sheet| fs::read(sheet).ok()) {
        if let Ok(sheet) = CueSheet::parse(&String::from_utf8_lossy(&text)) {
            let files = sheet.files.iter();
            tracks.extend(files.map(|file| name_of(Path::new(&file.name.replace('\\', "/")))));
        }
    }
    files.retain(|path| !tracks.contains(&name_of(path)));

    let is_program = |path: &PathBuf| matches!(extension(path).as_str(), "exe" | "com");
    if files.iter().any(|path| is_program(path) && !is_game(path)) {
        files.retain(|path| !matches!(extension(path).as_str(), "bin" | "rom" | "car" | "sc"));
    }
}

/// The start of a file, or all of it
fn head(path: &Path, size: u64) -> io::Result<Vec<u8>> {
    let mut data = Vec::new();
    File::open(path)?.take(size).read_to_end(&mut data)?;
    Ok(data)
}

/// Whether a file with this name is a game. Some endings have other uses too.
fn is_game(path: &Path) -> bool {
    let extension = extension(path);
    match extension.as_str() {
        // Every ROM starts with addresses that have zeros in them, and Markdown has none.
        "md" => head(path, 0x1000).is_ok_and(|head| head.contains(&0)),
        // Those for DOS are parts of something larger, more often than not.
        "exe" | "com" => head(path, 8)
            .is_ok_and(|head| head.starts_with(b"PS-X EXE") || head.starts_with(&[0xFF, 0xFF])),
        "zip" => true,
        extension => GAME_EXTENSIONS.contains(&extension),
    }
}

/// The system that a file is for
fn detect(path: &Path) -> Option<SystemType> {
    if is_project(path) {
        let project = HemuProject::load(path).ok()?;
        return SystemType::from_name(&project.system);
    }
    if archive_or_file(path) == path && !is_game(path) {
        return None;
    }
    let path = loader::choices(path, None).ok()?.swap_remove(0);
    let size = archive::size(&path).ok()?;
    let data = if size <= MAX_READ {
        archive::read(&path).ok()?
    } else {
        // Too large to unpack only to see what it is
        head(&path, HEAD_SIZE).unwrap_or_default()
    };
    loader::system_of(&data, &path, None).ok()
}

fn picture_path(game: &Path) -> PathBuf {
    let hash = Sha256::digest(game.to_string_lossy().as_bytes());
    let name: String = hash.iter().take(16).map(|b| format!("{b:02x}")).collect();
    let folder = storage::data_dir().join(PICTURES);
    folder.join(name).with_extension("png")
}

/// Keep a small copy of the picture of a game or project. One without anything in it is
/// left out, and the last one stays.
pub fn save_picture(game: &Path, frame: &Frame, pixel_aspect: f64) -> io::Result<()> {
    let Some((width, height, pixels)) = small_picture(frame, pixel_aspect) else {
        return Ok(());
    };
    let path = picture_path(game);
    fs::create_dir_all(path.parent().unwrap_or(Path::new("")))?;
    let mut data = Vec::new();
    let mut encoder = Encoder::new(&mut data, width as u32, height as u32);
    encoder.set_color(ColorType::Rgb);
    encoder.set_depth(BitDepth::Eight);
    encoder.write_header()?.write_image_data(&pixels)?;
    storage::write_atomic(&path, &data)
}

/// Width, height and RGB pixels of the picture of a game or project, from the last time
pub fn picture(game: &Path) -> Option<(usize, usize, Vec<u8>)> {
    let file = File::open(picture_path(game)).ok()?;
    let mut reader = Decoder::new(BufReader::new(file)).read_info().ok()?;
    let info = reader.info();
    let (width, height) = (info.width as usize, info.height as usize);
    let is_ours = info.color_type == ColorType::Rgb && info.bit_depth == BitDepth::Eight;
    if !is_ours || width > MAX_PICTURE_WIDTH || height > PICTURE_HEIGHT {
        return None;
    }
    let mut pixels = vec![0; width * height * 3];
    reader.next_frame(&mut pixels).ok()?;
    Some((width, height, pixels))
}

/// Delete the pictures of all games.
pub fn delete_pictures() -> io::Result<()> {
    match fs::remove_dir_all(storage::data_dir().join(PICTURES)) {
        Err(e) if e.kind() != io::ErrorKind::NotFound => Err(e),
        _ => Ok(()),
    }
}

/// The picture with square pixels. Each pixel is the mean of those it covers.
fn small_picture(frame: &Frame, pixel_aspect: f64) -> Option<(usize, usize, Vec<u8>)> {
    let (from_width, from_height) = (frame.width as usize, frame.height as usize);
    let color = |pixel: &u32| pixel & 0xFF_FFFF;
    let first = color(frame.pixels.first()?);
    if frame.pixels.iter().all(|pixel| color(pixel) == first) {
        return None;
    }
    let height = PICTURE_HEIGHT;
    let aspect = from_width as f64 * pixel_aspect / from_height as f64;
    let width = (height as f64 * aspect).round() as usize;
    let width = width.clamp(1, MAX_PICTURE_WIDTH);
    let covered = |at: usize, size: usize, from: usize| {
        let start = at * from / size;
        start..((at + 1) * from / size).max(start + 1)
    };
    let mut pixels = Vec::with_capacity(width * height * 3);
    for y in 0..height {
        for x in 0..width {
            let (mut sum, mut count) = ([0; 3], 0);
            for from_y in covered(y, height, from_height) {
                for from_x in covered(x, width, from_width) {
                    let pixel = frame.pixels[from_y * from_width + from_x].to_be_bytes();
                    for (sum, part) in sum.iter_mut().zip(&pixel[1..]) {
                        *sum += u32::from(*part);
                    }
                    count += 1;
                }
            }
            pixels.extend(sum.map(|sum| (sum / count) as u8));
        }
    }
    Some((width, height, pixels))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::storage::test_dir;

    fn found_in(folder: &Path) -> Vec<(String, Option<SystemType>)> {
        let (found, receiver) = mpsc::channel();
        let (known, used) = Default::default();
        let mut search = Search { found, known, used };
        assert!(search.run(Vec::new(), &[folder.to_path_buf()]).is_ok());
        // The second time what is known is used.
        let first = std::mem::take(&mut search.used);
        search.known.clone_from(&first);
        assert!(search.run(Vec::new(), &[folder.to_path_buf()]).is_ok());
        assert_eq!(search.used, first);
        drop(search);
        let mut games = receiver.iter().map(|found| match found {
            Found::InFolder(0, game) => (game.name, game.system),
            other => panic!("{other:?}"),
        });
        let half: Vec<_> = games.by_ref().collect();
        let (first, second) = half.split_at(half.len() / 2);
        assert_eq!(first, second);
        first.to_vec()
    }

    #[test]
    fn games_are_found_and_other_files_are_not() {
        let folder = tempfile::tempdir().unwrap();
        let write = |name: &str, data: &[u8]| {
            let path = folder.path().join(name);
            fs::create_dir_all(path.parent().unwrap()).unwrap();
            fs::write(path, data).unwrap();
        };
        let mut nes = b"NES\x1A\x01\x01".to_vec();
        nes.resize(16 + 0x6000, 0);
        write("b/Game.nes", &nes);
        write("a.gg", &[0; 0x8000]);
        write("README.md", b"# Not a game");
        write("notes.txt", b"text");
        write(".hidden/c.nes", &nes);
        write(
            "disc/x.cue",
            b"FILE \"x.bin\" BINARY\n  TRACK 01 MODE2/2352\n    INDEX 01 00:00:00\n",
        );
        write("disc/x.bin", &[0; 2352]);
        write("dos/RUN.EXE", b"MZ program");
        write("dos/DATA.BIN", &[0; 4096]);
        let project = br#"{"version": 2, "system": "snes", "mounts": {}}"#;
        write("My game.hemu", project);
        let expected = [
            ("a", SystemType::GameGear),
            ("My game", SystemType::SNES),
            ("Game", SystemType::NES),
            ("x", SystemType::PS1),
        ];
        let expected = expected.map(|(name, system)| (name.to_string(), Some(system)));
        assert_eq!(found_in(folder.path()), expected);
    }

    /// What an earlier version could not use is looked at again.
    #[test]
    fn unknown_files_are_read_again_by_a_new_version() {
        let dir = test_dir("library-detection");
        let path = dir.join("a.chd");
        let disc = include_bytes!("../../../../test_roms/chd/saturn.chd");
        fs::write(&path, disc).unwrap();
        let (found, _receiver) = mpsc::channel();
        let (known, used) = Default::default();
        let mut search = Search { found, known, used };
        assert_eq!(search.system_of(&path), Some(SystemType::Saturn));
        search.known = std::mem::take(&mut search.used);
        for (detection, expected) in [(0, Some(SystemType::Saturn)), (DETECTION, None)] {
            for known in search.known.values_mut() {
                (known.system, known.detection) = (None, detection);
            }
            assert_eq!(search.system_of(&path), expected);
        }
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn a_missing_folder_is_reported() {
        let folder = tempfile::tempdir().unwrap();
        let (found, receiver) = mpsc::channel();
        let (known, used) = Default::default();
        let mut search = Search { found, known, used };
        let missing = folder.path().join("missing");
        assert!(search.run(vec![missing.join("a.nes")], &[missing]).is_ok());
        drop(search);
        let found: Vec<_> = receiver.iter().collect();
        assert_eq!(found, [Found::NoFolder(0)]);
    }

    #[test]
    fn pictures_get_square_pixels() {
        let mut frame = Frame::new(320, 400);
        assert!(small_picture(&frame, 1.0).is_none());
        frame.pixels[..320 * 200].fill(0xFFFF_8000);
        let (width, height, pixels) = small_picture(&frame, 5.0 / 3.0).unwrap();
        assert_eq!((width, height), (240, 180));
        assert_eq!(pixels[..3], [0xFF, 0x80, 0]);
        assert_eq!(pixels[pixels.len() - 3..], [0; 3]);
    }
}

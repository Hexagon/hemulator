//! Games in zip archives, without unpacking them first.
//!
//! A file in an archive has a path of its own: the archive as if it were a
//! folder, such as `roms/game.zip/disk 1.d64`. Mount points, projects and the
//! recent files use these paths like any other. [`read`] takes both kinds.
//!
//! An archive is never written to. What a game saves to a disk in it goes to a
//! copy of that disk in the `saves` folder, which is used from then on.

use crate::storage;
use emu_core::optical::cue::CueSheet;
use emu_core::optical::disc::{resolve_case_insensitive, FileSource};
use emu_core::optical::{chd, Disc, DiscError, SectorSource};
use std::fs::{self, File};
use std::io::{self, BufReader, Read, Write};
use std::path::{Component, Path, PathBuf};
use zip::ZipArchive;

/// Files that are games or media of a system, for a file that is opened
/// without a mount point
pub const GAME_EXTENSIONS: [&str; 58] = [
    "nes", "unf", "unif", "gb", "gbc", "gba", "agb", "nds", "a26", "a52", "a78", "car", "xex",
    "atr", "xfd", "obx", "com", "exe", "smc", "sfc", "z64", "n64", "v64", "sms", "gg", "sg", "sc",
    "col", "mx1", "mx2", "cas", "dsk", "di1", "md", "gen", "smd", "pce", "sgx", "prg", "p00",
    "t64", "d64", "g64", "tap", "crt", "ch8", "c8", "gw", "mgw", "cue", "chd", "iso", "img", "ima",
    "vhd", "bin", "rom", "s16",
];

/// No image that a system can use is larger; protects against zip bombs.
const MAX_FILE_SIZE: u64 = 4 << 30;
/// Enough of a file to see what it is, and for the first sector of a disc
const HEAD_SIZE: u64 = 0x1000;

/// Whether a file is a zip archive, by its name
pub fn is_archive(path: &Path) -> bool {
    has_extension(path, "zip") && path.is_file()
}

/// The archive and the name in it, if the path leads into one
fn split(path: &Path) -> Option<(&Path, String)> {
    if !path
        .ancestors()
        .skip(1)
        .any(|parent| has_extension(parent, "zip"))
        || path.exists()
    {
        return None;
    }
    let archive = path.ancestors().skip(1).find(|parent| parent.exists())?;
    let name = path.strip_prefix(archive).ok()?.components();
    let name: Vec<_> = name
        .map(|part| part.as_os_str().to_string_lossy())
        .collect();
    is_archive(archive).then(|| (archive, name.join("/")))
}

/// The archive that a file is in
pub fn archive_of(path: &Path) -> Option<&Path> {
    split(path).map(|(archive, _)| archive)
}

/// The folder that a file is in. For a file in an archive, that of the archive.
pub fn folder(path: &Path) -> &Path {
    let file = split(path).map_or(path, |(archive, _)| archive);
    file.parent().unwrap_or(Path::new(""))
}

/// Read a file, also one in an archive.
pub fn read(path: &Path) -> io::Result<Vec<u8>> {
    let Some((archive, name)) = split(path) else {
        return fs::read(path);
    };
    let mut archive = Archive::open(archive)?;
    let entry = archive.find(&name)?;
    match fs::read(entry.saved_copy()) {
        Err(e) if e.kind() == io::ErrorKind::NotFound => archive.read(&entry),
        saved => saved,
    }
}

/// The contents of a file in an archive before a game saved to it. `None` if
/// that is what [`read`] gives.
pub fn read_original(path: &Path) -> Option<Vec<u8>> {
    let (archive, name) = split(path)?;
    let mut archive = Archive::open(archive).ok()?;
    let entry = archive.find(&name).ok()?;
    let is_changed = entry.saved_copy().exists();
    is_changed.then(|| archive.read(&entry).ok())?
}

/// Where to write a changed medium: the file itself, or the copy of one that is
/// in an archive.
pub fn save_path(path: &Path) -> io::Result<PathBuf> {
    let Some((archive, name)) = split(path) else {
        return Ok(path.to_path_buf());
    };
    Ok(Archive::open(archive)?.find(&name)?.saved_copy())
}

/// Size of a file, also one in an archive
pub fn size(path: &Path) -> io::Result<u64> {
    let size_of = |path: &Path| {
        let metadata = fs::metadata(path)?;
        if metadata.is_dir() {
            return Err(io::Error::other("this is a folder"));
        }
        Ok(metadata.len())
    };
    let Some((archive, name)) = split(path) else {
        return size_of(path);
    };
    let entry = Archive::open(archive)?.find(&name)?;
    match size_of(&entry.saved_copy()) {
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(entry.size),
        size => size,
    }
}

/// Whether a file is a CHD, whatever its name is. Also for one in an archive
pub fn is_chd(path: &Path) -> bool {
    let head = || {
        let saved = save_path(path)?;
        let mut head = Vec::new();
        match (File::open(saved), split(path)) {
            (Err(_), Some((archive, name))) => {
                let mut archive = Archive::open(archive)?;
                let entry = archive.find(&name)?;
                archive.head(&entry)
            }
            (file, _) => file?.take(HEAD_SIZE).read_to_end(&mut head).map(|_| head),
        }
    };
    head().is_ok_and(|head| chd::is_chd(&head))
}

/// Copy a file, also one in an archive, without holding all of it in memory.
pub fn copy_to(path: &Path, target: &mut dyn Write) -> io::Result<()> {
    let mut file = File::open(save_path(path)?);
    if let (Err(_), Some((archive, name))) = (&file, split(path)) {
        let mut archive = Archive::open(archive)?;
        let index = archive.find(&name)?.index;
        let entry = archive.zip.by_index(index)?;
        io::copy(&mut entry.take(MAX_FILE_SIZE), target)?;
        return Ok(());
    }
    io::copy(
        file.as_mut().map_err(|e| io::Error::from(e.kind()))?,
        target,
    )?;
    Ok(())
}

/// The files of a CUE sheet: the names in it, and where they are. A file that is
/// missing has a path too, unless the sheet is in an archive.
pub fn tracks(path: &Path, sheet: &[u8]) -> Result<Vec<(String, PathBuf)>, String> {
    let sheet = CueSheet::parse(&String::from_utf8_lossy(sheet)).map_err(|e| e.to_string())?;
    let mut names: Vec<String> = Vec::new();
    for file in sheet.files {
        if !names.contains(&file.name) {
            names.push(file.name);
        }
    }
    let Some((archive_path, sheet_name)) = split(path) else {
        let folder = path.parent().unwrap_or(Path::new(""));
        let find = |name: String| {
            let file = resolve_case_insensitive(folder, &name);
            (name, file)
        };
        return Ok(names.into_iter().map(find).collect());
    };
    let mut archive = Archive::open(archive_path).map_err(|e| e.to_string())?;
    let sheet = archive.find(&sheet_name).map_err(|e| e.to_string())?;
    let entries = archive.entries();
    let find = |name: String| {
        let entry = entries.iter().find(|entry| sheet.refers_to(&name, entry));
        let entry = entry.ok_or_else(|| format!("{name} is not in the archive"))?;
        Ok((name, archive_path.join(&entry.name)))
    };
    names.into_iter().map(find).collect()
}

/// The files in an archive that have one of the extensions, in the order of
/// their numbers: disk 2 comes before disk 10. If there is none, the error says
/// what is there instead.
pub fn files(path: &Path, extensions: &[&str]) -> Result<Vec<PathBuf>, String> {
    let mut archive = Archive::open(path).map_err(|e| e.to_string())?;
    let mut entries = archive.entries();
    let is_only = entries.len() == 1;
    let is_archive = |entry: &Entry| has_extension(Path::new(&entry.name), "zip");
    let has_archives = entries.iter().any(is_archive);
    let mut has_dos_program = false;
    entries.retain(|entry| {
        let extension = entry.extension();
        let is_wanted = extensions.contains(&extension.as_str());
        match extension.as_str() {
            "zip" => false,
            // Also the extension of Markdown. Every ROM starts with addresses
            // that have zeros in them.
            "md" => is_wanted && archive.head(entry).is_ok_and(|head| head.contains(&0)),
            "exe" | "com" => {
                let head = archive.head(entry).unwrap_or_default();
                let is_game = head.starts_with(b"PS-X EXE") || head.starts_with(&[0xFF, 0xFF]);
                has_dos_program |= !is_game;
                is_wanted && is_game
            }
            _ => is_wanted || is_only,
        }
    });
    // The tracks of a disc belong to its CUE sheet.
    let sheets: Vec<_> = entries
        .iter()
        .filter(|entry| entry.extension() == "cue")
        .cloned()
        .collect();
    for sheet in sheets {
        let text = archive.read(&sheet).map_err(|e| e.to_string())?;
        let Ok(parsed) = CueSheet::parse(&String::from_utf8_lossy(&text)) else {
            continue;
        };
        let is_track = |entry: &Entry| parsed.files.iter().any(|f| sheet.refers_to(&f.name, entry));
        entries.retain(|entry| !is_track(entry));
    }
    if has_dos_program {
        // Data of the program, more likely than a game
        entries.retain(|entry| !matches!(entry.extension().as_str(), "bin" | "rom" | "car" | "sc"));
    }
    if entries.is_empty() {
        return Err(if has_dos_program {
            "it holds a program for DOS. Unpack it, and mount the folder as a hard drive of a PC"
        } else if has_archives {
            "it holds other archives. Unpack it first, and open one of them"
        } else {
            "there is no file in the archive that fits"
        }
        .into());
    }
    entries.sort_by_cached_key(|entry| sort_key(&entry.name));
    // By components, for the separators of the platform
    let full_path = |entry: Entry| path.join(entry.name.split('/').collect::<PathBuf>());
    Ok(entries.into_iter().map(full_path).collect())
}

/// Open the disc image at `path`, whose contents are `data`. A disc in an
/// archive is unpacked to files that the system deletes when they are closed.
pub fn open_disc(path: &Path, data: &[u8]) -> Result<Disc, DiscError> {
    let unpack = |source: &mut dyn Read, _| {
        let mut file = tempfile::tempfile()?;
        io::copy(source, &mut file)?;
        Ok(Box::new(FileSource::new(file)?) as Box<dyn SectorSource>)
    };
    disc(path, data, unpack)
}

/// A disc of which only the start of each track can be read. Quick, also for a
/// disc in an archive.
pub fn peek_disc(path: &Path, data: &[u8]) -> Result<Disc, DiscError> {
    if chd::is_chd(data) && split(path).is_some() {
        // Its start is not that of a track.
        return Disc::from_image(Box::new(data.to_vec()));
    }
    disc(path, data, |source, len| {
        let mut head = Vec::new();
        source.take(HEAD_SIZE).read_to_end(&mut head)?;
        Ok(Box::new(Head { head, len }))
    })
}

fn disc(
    path: &Path,
    data: &[u8],
    mut source: impl FnMut(&mut dyn Read, u64) -> io::Result<Box<dyn SectorSource>>,
) -> Result<Disc, DiscError> {
    let Some((archive, name)) = split(path) else {
        return Disc::open(path);
    };
    let failed = |e: io::Error| DiscError::Io(e.to_string());
    if !has_extension(path, "cue") {
        return Disc::from_image(source(&mut &*data, data.len() as u64).map_err(failed)?);
    }
    let mut archive = Archive::open(archive).map_err(failed)?;
    let sheet = archive.find(&name).map_err(failed)?;
    let entries = archive.entries();
    Disc::from_cue(&String::from_utf8_lossy(data), |track| {
        let entry = entries.iter().find(|entry| sheet.refers_to(track, entry));
        let entry = entry.ok_or_else(|| io::Error::new(io::ErrorKind::NotFound, "not found"))?;
        let mut file = archive.zip.by_index(entry.index)?;
        source(&mut (&mut file).take(MAX_FILE_SIZE), entry.size)
    })
}

/// The start of a track
struct Head {
    head: Vec<u8>,
    len: u64,
}

impl SectorSource for Head {
    fn len(&self) -> u64 {
        self.len
    }
    fn read_at(&self, offset: u64, buf: &mut [u8]) -> io::Result<()> {
        self.head.read_at(offset, buf)
    }
}

struct Archive {
    zip: ZipArchive<BufReader<File>>,
}

#[derive(Clone)]
struct Entry {
    index: usize,
    /// With `/` between the folders, whatever the archive has
    name: String,
    size: u64,
    crc32: u32,
}

impl Archive {
    fn open(path: &Path) -> io::Result<Self> {
        let zip = ZipArchive::new(BufReader::new(File::open(path)?))?;
        Ok(Self { zip })
    }

    /// The files, without those that systems add by themselves
    fn entries(&mut self) -> Vec<Entry> {
        let count = self.zip.len();
        let entry = |index| {
            let file = self.zip.by_index_raw(index).ok()?;
            let raw = String::from_utf8_lossy(file.name_raw()).replace('\\', "/");
            let name = match file.name() {
                Ok(name) => name.replace('\\', "/"),
                Err(_) => raw,
            };
            // A path that leads out of the archive, or that a path cannot hold
            let parts = Path::new(&name).components();
            let is_plain = parts
                .clone()
                .all(|part| matches!(part, Component::Normal(_)));
            let is_hidden = name
                .split('/')
                .any(|p| p.starts_with('.') || p == "__MACOSX");
            let is_file = !file.is_dir() && !name.ends_with('/');
            (is_file && is_plain && !is_hidden).then(|| Entry {
                index,
                name,
                size: file.size(),
                crc32: file.crc32(),
            })
        };
        (0..count).filter_map(entry).collect()
    }

    fn find(&mut self, name: &str) -> io::Result<Entry> {
        let mut entries = self.entries().into_iter();
        let entry = entries.find(|entry| entry.name == name);
        entry.ok_or_else(|| {
            let message = format!("{name} is not in the archive");
            io::Error::new(io::ErrorKind::NotFound, message)
        })
    }

    fn read(&mut self, entry: &Entry) -> io::Result<Vec<u8>> {
        let too_large = || io::Error::new(io::ErrorKind::OutOfMemory, "the file is too large");
        let size = usize::try_from(entry.size).map_err(|_| too_large())?;
        if entry.size > MAX_FILE_SIZE {
            return Err(too_large());
        }
        let mut data = Vec::new();
        data.try_reserve_exact(size).map_err(|_| too_large())?;
        // One byte more, to reach the end, where the checksum is checked
        let file = self.zip.by_index(entry.index)?;
        file.take(entry.size + 1).read_to_end(&mut data)?;
        if data.len() != size {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "the archive is damaged",
            ));
        }
        Ok(data)
    }

    fn head(&mut self, entry: &Entry) -> io::Result<Vec<u8>> {
        let mut head = Vec::new();
        let file = self.zip.by_index(entry.index)?;
        file.take(HEAD_SIZE).read_to_end(&mut head)?;
        Ok(head)
    }
}

impl Entry {
    fn extension(&self) -> String {
        let extension = Path::new(&self.name).extension().unwrap_or_default();
        extension.to_string_lossy().to_lowercase()
    }

    /// Whether `file` in this CUE sheet is the other entry: in the same folder,
    /// and in upper or lower case
    fn refers_to(&self, file: &str, other: &Entry) -> bool {
        let parts = |name: &str| {
            let (folder, file) = name.rsplit_once(['/', '\\']).unwrap_or(("", name));
            (folder.to_string(), file.to_lowercase())
        };
        parts(&other.name) == (parts(&self.name).0, parts(file).1)
    }

    /// Where changes are saved. The name is for the user, and the checksum
    /// makes it the same disk in every archive.
    fn saved_copy(&self) -> PathBuf {
        let path = Path::new(&self.name);
        let stem = path.file_stem().unwrap_or_default().to_string_lossy();
        let is_safe = |c: char| c.is_alphanumeric() || " -_()".contains(c);
        let stem = stem.chars().take(60);
        let stem: String = stem.map(|c| if is_safe(c) { c } else { '_' }).collect();
        let name = format!("{stem} {:08x}.{}", self.crc32, self.extension());
        storage::data_dir().join("saves").join("zip").join(name)
    }
}

fn has_extension(path: &Path, extension: &str) -> bool {
    path.extension()
        .is_some_and(|e| e.eq_ignore_ascii_case(extension))
}

/// Lower case, with numbers filled up so that they sort by value
fn sort_key(name: &str) -> String {
    let mut key = String::new();
    let mut digits = String::new();
    for c in name.to_lowercase().chars().chain([' ']) {
        if c.is_ascii_digit() {
            digits.push(c);
            continue;
        }
        if !digits.is_empty() {
            key += &format!("{digits:0>12}");
            digits.clear();
        }
        key.push(c);
    }
    key
}

/// Write an archive with these files.
#[cfg(test)]
pub(crate) fn write_zip(path: &Path, files: &[(&str, &[u8])]) {
    let mut zip = zip::ZipWriter::new(File::create(path).unwrap());
    for (name, data) in files {
        zip.start_file(*name, zip::write::SimpleFileOptions::default())
            .unwrap();
        zip.write_all(data).unwrap();
    }
    zip.finish().unwrap();
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::storage::test_dir;

    /// Names of the files that can be opened
    fn names(path: &Path, extensions: &[&str]) -> Result<Vec<String>, String> {
        let name = |file: PathBuf| {
            let name = file.strip_prefix(path).unwrap().to_string_lossy();
            name.replace('\\', "/")
        };
        Ok(files(path, extensions)?.into_iter().map(name).collect())
    }

    #[test]
    fn games_are_told_from_other_files() {
        let dir = test_dir("archive-games");
        let zip = dir.join("a.ZIP");
        let games = |files: &[(&str, &[u8])]| {
            write_zip(&zip, files);
            names(&zip, &GAME_EXTENSIONS)
        };
        let found = games(&[
            ("Disk 10.d64", b"x"),
            ("Disk 2.d64", b"x"),
            ("README.md", b"# Text"),
            ("game.md", &[0, 0xFF, 0, 0]),
            ("__MACOSX/Disk 2.d64", b"x"),
            (".hidden.nes", b"x"),
            ("../out.nes", b"x"),
            ("windows\\b.NES", b"x"),
        ]);
        let expected = ["disk 2.d64", "disk 10.d64", "game.md", "windows/b.nes"];
        assert_eq!(found.unwrap().join("|").to_lowercase(), expected.join("|"));

        let dos = [("GAME.EXE", &b"MZ"[..]), ("DATA.BIN", b"x")];
        assert!(games(&dos).unwrap_err().contains("DOS"));
        let playstation = [("GAME.EXE", &b"PS-X EXE"[..])];
        assert_eq!(games(&playstation).unwrap(), ["GAME.EXE"]);
        let archives = [("a.zip", &b"PK"[..]), ("b.zip", b"PK")];
        assert!(games(&archives).unwrap_err().contains("other archives"));
        assert!(games(&[("a.txt", b"x"), ("b.txt", b"x")]).is_err());
        // The extension does not matter if there is no other file.
        assert_eq!(games(&[("game", b"x")]).unwrap(), ["game"]);
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn tracks_are_part_of_their_disc() {
        let dir = test_dir("archive-disc");
        let zip = dir.join("a.zip");
        let sheet = b"FILE \"track 1.bin\" BINARY\n TRACK 01 MODE1/2048\n INDEX 01 00:00:00\n\
                      FILE \"track 2.bin\" BINARY\n TRACK 02 AUDIO\n INDEX 01 00:00:00\n";
        let data: Vec<u8> = (0..2048 * 20).map(|i| (i / 2048) as u8).collect();
        write_zip(
            &zip,
            &[
                ("cd/game.cue", sheet),
                ("cd/Track 1.bin", &data),
                ("cd/Track 2.bin", &[7; 2352 * 3]),
                ("other.bin", b"x"),
            ],
        );
        let found = names(&zip, &["cue", "bin"]).unwrap();
        assert_eq!(found, ["cd/game.cue", "other.bin"]);

        let path = zip.join("cd").join("game.cue");
        let sheet = read(&path).unwrap();
        let disc = open_disc(&path, &sheet).unwrap();
        assert_eq!(disc.leadout(), 23);
        assert_eq!(disc.read_data(19).unwrap(), [19; 2048]);
        assert_eq!(disc.read_sector(22).unwrap().0, [7; 2352]);
        // The same disc, with only the start of the tracks
        let peeked = peek_disc(&path, &sheet).unwrap();
        assert_eq!(peeked.tracks(), disc.tracks());
        assert_eq!(peeked.read_data(1).unwrap(), [1; 2048]);
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn paths_into_an_archive() {
        let dir = test_dir("archive-paths");
        let zip = dir.join("a.zip");
        write_zip(&zip, &[("b/c.nes", b"game")]);
        let inside = zip.join("b").join("c.nes");
        assert_eq!(read(&inside).unwrap(), b"game");
        assert_eq!(folder(&inside), dir);
        assert_eq!(folder(&zip), dir);
        assert!(read(&zip.join("d.nes")).is_err());
        assert!(read_original(&inside).is_none());
        assert_ne!(save_path(&inside).unwrap(), inside);

        // A folder can have such a name too.
        let file = dir.join("folder.zip").join("c.nes");
        fs::create_dir(dir.join("folder.zip")).unwrap();
        fs::write(&file, b"file").unwrap();
        assert_eq!(read(&file).unwrap(), b"file");
        assert_eq!(save_path(&file).unwrap(), file);
        assert_eq!(folder(&file), dir.join("folder.zip"));
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn a_damaged_file_is_an_error() {
        let dir = test_dir("archive-damaged");
        let zip = dir.join("a.zip");
        write_zip(&zip, &[("c.nes", &[5; 1000])]);
        let mut data = fs::read(&zip).unwrap();
        data[36] ^= 0x55;
        fs::write(&zip, data).unwrap();
        assert!(read(&zip.join("c.nes")).is_err());
        fs::remove_dir_all(dir).unwrap();
    }
}

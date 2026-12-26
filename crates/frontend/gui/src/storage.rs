//! Where the user's files are, and writing them so that nothing is lost when
//! something goes wrong.

use std::ffi::OsString;
use std::fs::{self, File, OpenOptions};
use std::io::{self, Seek, SeekFrom, Write};
use std::ops::Range;
use std::path::{Path, PathBuf};
use std::sync::OnceLock;

/// Environment variable that names the folder for [`data_dir`]
const DATA_DIR_VARIABLE: &str = "HEMU_DATA_DIR";

/// The Windows installer puts this file next to the program
/// (packaging/windows/installed.txt)
const INSTALLED_MARKER: &str = "installed.txt";

/// The folder with config.json, `saves` and `screenshots`: the one named by the
/// environment variable, else the one of the program (a portable copy), else the
/// user's own (an installed copy), else the current one. The first that can be
/// written to is used for as long as the program runs.
pub fn data_dir() -> &'static Path {
    static DIR: OnceLock<PathBuf> = OnceLock::new();
    DIR.get_or_init(|| {
        let program = std::env::current_exe().ok();
        first_writable([
            folder_from_variable(DATA_DIR_VARIABLE),
            program.as_deref().and_then(portable_dir),
            user_data_dir(),
        ])
        .unwrap_or_else(working_dir)
    })
}

/// The folder of the program, unless an installer put it there: its folder can
/// often be written to as well, but belongs to the installer.
fn portable_dir(program: &Path) -> Option<PathBuf> {
    let dir = program.parent()?;
    (!dir.join(INSTALLED_MARKER).exists()).then(|| dir.to_path_buf())
}

pub fn working_dir() -> PathBuf {
    std::env::current_dir().unwrap_or_else(|_| PathBuf::from("."))
}

/// The first of the folders that can be created and written to
fn first_writable(folders: impl IntoIterator<Item = Option<PathBuf>>) -> Option<PathBuf> {
    folders
        .into_iter()
        .flatten()
        .find(|dir| fs::create_dir_all(dir).is_ok() && is_writable(dir))
}

/// An absolute path in an environment variable
fn folder_from_variable(name: &str) -> Option<PathBuf> {
    let dir = PathBuf::from(std::env::var_os(name)?);
    dir.is_absolute().then_some(dir)
}

/// Where programs keep the data of the user on this platform
fn user_data_dir() -> Option<PathBuf> {
    if cfg!(windows) {
        return Some(folder_from_variable("APPDATA")?.join("Hemulator"));
    }
    let home = folder_from_variable("HOME");
    if cfg!(target_os = "macos") {
        return Some(home?.join("Library/Application Support/Hemulator"));
    }
    let data = folder_from_variable("XDG_DATA_HOME").or_else(|| Some(home?.join(".local/share")));
    Some(data?.join("hemulator"))
}

fn with_suffix(path: &Path, suffix: &str) -> PathBuf {
    let mut name = path.file_name().map_or_else(OsString::new, OsString::from);
    name.push(suffix);
    path.with_file_name(name)
}

/// Replace the file at `path`. If that fails halfway, the old file is still
/// there. Missing folders are created.
pub fn write_atomic(path: &Path, contents: &[u8]) -> io::Result<()> {
    replace(path, |mut file| file.write_all(contents))
}

/// Like [`write_atomic`], for contents that `write` makes.
pub fn replace(path: &Path, write: impl FnOnce(&File) -> io::Result<()>) -> io::Result<()> {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)?;
    }
    let tmp = with_suffix(path, ".hemu-tmp");
    File::create(&tmp)
        .and_then(|file| write(&file))
        .and_then(|()| fs::rename(&tmp, path))
        .inspect_err(|_| {
            let _ = fs::remove_file(&tmp);
        })
}

/// Save an image of which only `ranges` differ from the file. Falls back to
/// [`write_atomic`] when the file is missing or has another size.
pub fn write_ranges(path: &Path, image: &[u8], ranges: &[Range<usize>]) -> io::Result<()> {
    let same_size = fs::metadata(path).is_ok_and(|m| m.len() == image.len() as u64);
    if !same_size {
        return write_atomic(path, image);
    }
    let mut file = OpenOptions::new().write(true).open(path)?;
    for range in ranges {
        file.seek(SeekFrom::Start(range.start as u64))?;
        file.write_all(&image[range.clone()])?;
    }
    Ok(())
}

/// Rename a file that cannot be read to `<name>.broken` (or `.broken2`, ...),
/// so that a new file does not overwrite it. Returns the new path.
pub fn set_aside(path: &Path) -> io::Result<PathBuf> {
    let target = (1..)
        .map(|n| match n {
            1 => with_suffix(path, ".broken"),
            n => with_suffix(path, &format!(".broken{n}")),
        })
        .find(|p| !p.exists())
        .expect("unlimited names");
    fs::rename(path, &target)?;
    Ok(target)
}

/// Whether files can be created in `dir`
fn is_writable(dir: &Path) -> bool {
    let probe = dir.join(format!(".hemu-probe-{}", std::process::id()));
    let writable = fs::write(&probe, []).is_ok();
    let _ = fs::remove_file(&probe);
    writable
}

#[cfg(test)]
pub(crate) fn test_dir(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("hemu-{name}-{}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).unwrap();
    dir
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn atomic_write_replaces_and_leaves_no_temporary_file() {
        let dir = test_dir("atomic");
        let path = dir.join("new").join("a.img");
        write_atomic(&path, b"one").unwrap();
        write_atomic(&path, b"two").unwrap();
        assert_eq!(fs::read(&path).unwrap(), b"two");
        assert_eq!(fs::read_dir(path.parent().unwrap()).unwrap().count(), 1);
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn data_goes_to_the_first_folder_that_can_be_written_to() {
        let dir = test_dir("data");
        let file = dir.join("file");
        fs::write(&file, []).unwrap();
        let new = dir.join("user").join("hemulator");
        // Nothing can be created below a file, not even by the superuser
        let folders = [None, Some(file.join("x")), Some(new.clone()), Some(dir)];
        let [_, _, _, Some(dir)] = folders.clone() else {
            unreachable!()
        };
        assert_eq!(first_writable(folders), Some(new.clone()));
        assert_eq!(fs::read_dir(&new).unwrap().count(), 0);
        assert_eq!(first_writable([None, Some(file.join("x"))]), None);
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn an_installed_copy_does_not_keep_data_with_the_program() {
        let dir = test_dir("installed");
        let program = dir.join("hemu.exe");
        assert_eq!(portable_dir(&program), Some(dir.clone()));
        fs::write(dir.join(INSTALLED_MARKER), []).unwrap();
        assert_eq!(portable_dir(&program), None);
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn ranges_change_only_their_bytes() {
        let dir = test_dir("ranges");
        let path = dir.join("a.img");
        fs::write(&path, b"abcdefgh").unwrap();
        write_ranges(&path, b"ABCDEFGH", &[1..3, 7..8]).unwrap();
        assert_eq!(fs::read(&path).unwrap(), b"aBCdefgH");
        // Another size: the whole image is written.
        fs::write(&path, b"abc").unwrap();
        write_ranges(&path, b"ABCDEFGH", &[1..2, 2..3]).unwrap();
        assert_eq!(fs::read(&path).unwrap(), b"ABCDEFGH");
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn broken_files_are_all_kept() {
        let dir = test_dir("broken");
        let path = dir.join("config.json");
        for text in ["first", "second"] {
            fs::write(&path, text).unwrap();
            set_aside(&path).unwrap();
        }
        assert!(!path.exists());
        assert_eq!(fs::read(dir.join("config.json.broken")).unwrap(), b"first");
        assert_eq!(
            fs::read(dir.join("config.json.broken2")).unwrap(),
            b"second"
        );
        fs::remove_dir_all(dir).unwrap();
    }
}

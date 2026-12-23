//! Writing the user's files so that nothing is lost when something goes wrong.

use std::ffi::OsString;
use std::fs::{self, OpenOptions};
use std::io::{self, Seek, SeekFrom, Write};
use std::ops::Range;
use std::path::{Path, PathBuf};

fn with_suffix(path: &Path, suffix: &str) -> PathBuf {
    let mut name = path.file_name().map_or_else(OsString::new, OsString::from);
    name.push(suffix);
    path.with_file_name(name)
}

/// Replace the file at `path`. If that fails halfway, the old file is still
/// there. Missing folders are created.
pub fn write_atomic(path: &Path, contents: &[u8]) -> io::Result<()> {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)?;
    }
    let tmp = with_suffix(path, ".hemu-tmp");
    fs::write(&tmp, contents)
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
pub fn is_writable(dir: &Path) -> bool {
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

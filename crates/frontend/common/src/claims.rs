//! Which machine may write to a file. A disk image that two machines write to would be
//! destroyed, so the first one that opens a file claims it. The claim is a lock on a file
//! of its own in the folder for temporary files, which another Hemulator sees too, and
//! which the operating system releases if the program ends without doing it.

use crate::archive;
use emu_core::disk_storage::content_hash;
use std::fs::{self, File, TryLockError};
use std::path::{Path, PathBuf};

/// The right to write to a file, until this is dropped
#[derive(Debug)]
pub struct Claim {
    /// None where the system cannot lock files. Then there is no protection.
    lock: Option<(File, PathBuf)>,
}

impl Claim {
    /// None if another machine has the file
    pub fn new(path: &Path) -> Option<Self> {
        let folder = std::env::temp_dir().join("hemulator-locks");
        let name = format!("{:016x}", content_hash(&identity(path)));
        let lock_path = folder.join(name);
        let open = || {
            fs::create_dir_all(&folder)?;
            File::options()
                .write(true)
                .create(true)
                .truncate(false)
                .open(&lock_path)
        };
        loop {
            let Ok(file) = open() else {
                return Some(Self { lock: None });
            };
            match file.try_lock() {
                // The last owner can have removed it after it was opened here.
                Ok(()) if !lock_path.exists() => continue,
                Ok(()) => {
                    let lock = Some((file, lock_path));
                    return Some(Self { lock });
                }
                Err(TryLockError::WouldBlock) => return None,
                Err(TryLockError::Error(_)) => return Some(Self { lock: None }),
            }
        }
    }
}

impl Drop for Claim {
    fn drop(&mut self) {
        if let Some((_file, path)) = &self.lock {
            // While it is still locked
            let _ = fs::remove_file(path);
        }
    }
}

/// The same bytes for all paths to a file, which does not have to exist
fn identity(path: &Path) -> Vec<u8> {
    let path = archive::save_path(path).unwrap_or_else(|_| path.to_path_buf());
    let real = fs::canonicalize(&path).or_else(|_| {
        let folder = fs::canonicalize(path.parent().unwrap_or(Path::new(".")))?;
        Ok::<_, std::io::Error>(folder.join(path.file_name().unwrap_or_default()))
    });
    let real = real.unwrap_or(path);
    real.into_os_string().into_encoded_bytes()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::storage::test_dir;

    #[test]
    fn a_file_belongs_to_the_first_until_it_is_done() {
        let dir = test_dir("claims");
        let path = dir.join("disk.img");
        // Also before the file is there
        let first = Claim::new(&path).unwrap();
        assert!(Claim::new(&path).is_none());
        fs::write(&path, b"data").unwrap();
        assert!(Claim::new(&dir.join(".").join("disk.img")).is_none());
        assert!(Claim::new(&dir.join("other.img")).is_some());
        drop(first);
        for _ in 0..2 {
            assert!(Claim::new(&path).is_some());
        }
        fs::remove_dir_all(dir).unwrap();
    }
}

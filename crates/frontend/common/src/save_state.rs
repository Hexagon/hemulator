//! Save states of a game: one file for each slot, in the folder of the game.

use crate::storage;
use base64::{engine::general_purpose::STANDARD as BASE64, Engine};
use serde::Deserialize;
use sha2::{Digest, Sha256};
use std::collections::{HashMap, HashSet};
use std::fs::{self, File};
use std::io::{self, ErrorKind};
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime};

/// Save slots per game
pub const SAVE_SLOTS: usize = 5;

/// Battery RAM of a game, in its folder in [`GameSaves::saves_dir`]
pub const SAVE_RAM_FILE: &str = "saveram.srm";

/// Folder with what the hard disks of a PC held when its states were saved,
/// in the pieces that were written over since
const PIECES_DIR: &str = "disk";

/// Up to version 0.0.40-3 all slots were in this file.
const OLD_FILE: &str = "states.json";

#[derive(Deserialize)]
struct OldSlot {
    /// Base64
    data: String,
    /// Seconds since 1970
    timestamp: u64,
}

#[derive(Deserialize)]
struct OldFile {
    slots: HashMap<u8, OldSlot>,
}

/// The folder with everything that is saved for a game
pub struct GameSaves {
    dir: PathBuf,
}

impl GameSaves {
    /// Those of the game with a hash
    pub fn of(rom_hash: &str) -> Self {
        Self::in_dir(Self::saves_dir().join(rom_hash))
    }

    fn in_dir(dir: PathBuf) -> Self {
        let saves = Self { dir };
        if let Err(e) = saves.split_old_file() {
            eprintln!("Save states in {} not read: {e}", saves.dir.display());
        }
        saves
    }

    /// Calculate SHA256 hash of ROM data
    pub fn rom_hash(rom_data: &[u8]) -> String {
        let mut hasher = Sha256::new();
        hasher.update(rom_data);
        hasher
            .finalize()
            .iter()
            .map(|b| format!("{b:02x}"))
            .collect()
    }

    /// Get the saves directory path
    pub fn saves_dir() -> PathBuf {
        storage::data_dir().join("saves")
    }

    fn slot_path(&self, slot: u8) -> PathBuf {
        self.dir.join(format!("state{slot}.json"))
    }

    fn slots() -> std::ops::RangeInclusive<u8> {
        1..=SAVE_SLOTS as u8
    }

    /// Give each slot of the old file a file of its own. The old one is kept
    /// under another name.
    fn split_old_file(&self) -> io::Result<()> {
        let path = self.dir.join(OLD_FILE);
        let contents = match fs::read(&path) {
            Err(e) if e.kind() == ErrorKind::NotFound => return Ok(()),
            contents => contents?,
        };
        let Ok(old) = serde_json::from_slice::<OldFile>(&contents) else {
            let kept = storage::set_aside(&path)?;
            eprintln!("Damaged save states moved to {}", kept.display());
            return Ok(());
        };
        for (slot, state) in old.slots {
            let path = self.slot_path(slot);
            let Ok(data) = BASE64.decode(&state.data) else {
                eprintln!("Save state {slot} is damaged");
                continue;
            };
            if !path.exists() {
                storage::write_atomic(&path, &data)?;
                let time = SystemTime::UNIX_EPOCH + Duration::from_secs(state.timestamp);
                File::options()
                    .write(true)
                    .open(&path)?
                    .set_modified(time)?;
            }
        }
        fs::rename(&path, self.dir.join(format!("{OLD_FILE}.old")))
    }

    /// Take over what was saved under another hash of the same game, where the
    /// game has nothing of its own. The old files are kept.
    pub fn adopt(from: &str, to: &str) -> io::Result<()> {
        if !Self::saves_dir().join(from).is_dir() {
            return Ok(());
        }
        let (from, to) = (Self::of(from), Self::of(to));
        let states = Self::slots().map(|slot| (from.slot_path(slot), to.slot_path(slot)));
        let save_ram = [&from, &to].map(|saves| saves.dir.join(SAVE_RAM_FILE));
        for (from, to) in states.chain([save_ram.into()]) {
            if from.exists() && !to.exists() {
                copy(&from, &to)?;
            }
        }
        Ok(())
    }

    /// When each slot was saved, for those that are used
    pub fn times(&self) -> [Option<SystemTime>; SAVE_SLOTS] {
        std::array::from_fn(|i| {
            let file = fs::metadata(self.slot_path(i as u8 + 1)).ok()?;
            file.modified().ok()
        })
    }

    pub fn save(&self, slot: u8, state: &[u8]) -> io::Result<()> {
        storage::write_atomic(&self.slot_path(slot), state)
    }

    /// The states of all slots that are used
    pub fn states(&self) -> Vec<Vec<u8>> {
        let slots = Self::slots();
        slots
            .filter_map(|slot| fs::read(self.slot_path(slot)).ok())
            .collect()
    }

    fn pieces_dir(&self) -> PathBuf {
        self.dir.join(PIECES_DIR)
    }

    /// Keep a piece of a hard disk that a save state of a PC needs
    pub fn store_piece(&self, name: &str, data: &[u8]) -> io::Result<()> {
        let path = self.pieces_dir().join(name);
        if path.exists() {
            return Ok(());
        }
        storage::write_atomic(&path, data)
    }

    pub fn piece(&self, name: &str) -> Option<Vec<u8>> {
        fs::read(self.pieces_dir().join(name)).ok()
    }

    /// Remove the pieces that no state needs any more
    pub fn keep_only_pieces(&self, needed: &HashSet<String>) {
        let Ok(files) = fs::read_dir(self.pieces_dir()) else {
            return;
        };
        for file in files.flatten() {
            if !needed.contains(file.file_name().to_string_lossy().as_ref()) {
                let _ = fs::remove_file(file.path());
            }
        }
    }

    pub fn load(&self, slot: u8) -> Result<Vec<u8>, String> {
        fs::read(self.slot_path(slot)).map_err(|e| match e.kind() {
            ErrorKind::NotFound => format!("slot {slot} is empty"),
            _ => e.to_string(),
        })
    }
}

/// Copy a file with its time.
fn copy(from: &Path, to: &Path) -> io::Result<()> {
    storage::write_atomic(to, &fs::read(from)?)?;
    let time = fs::metadata(from)?.modified()?;
    File::options().write(true).open(to)?.set_modified(time)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn seconds(time: Option<SystemTime>) -> Option<u64> {
        let time = time?.duration_since(SystemTime::UNIX_EPOCH).unwrap();
        Some(time.as_secs())
    }

    #[test]
    fn test_rom_hash() {
        let hash = GameSaves::rom_hash(b"test rom data");
        assert_eq!(hash.len(), 64);
        assert_eq!(hash, GameSaves::rom_hash(b"test rom data"));
    }

    #[test]
    fn pieces_of_a_hard_disk_are_kept_until_no_state_needs_them() {
        let dir = storage::test_dir("pieces");
        let saves = GameSaves::in_dir(dir.join("pc"));
        assert!(saves.states().is_empty());
        saves.save(2, b"two").unwrap();
        saves.save(4, b"four").unwrap();
        assert_eq!(saves.states(), [b"two".to_vec(), b"four".to_vec()]);

        assert_eq!(saves.piece("0-a"), None);
        saves.keep_only_pieces(&HashSet::new());
        saves.store_piece("0-a", b"first").unwrap();
        saves.store_piece("0-b", b"second").unwrap();
        // What is there is not written again
        saves.store_piece("0-a", b"other").unwrap();
        assert_eq!(saves.piece("0-a"), Some(b"first".to_vec()));

        saves.keep_only_pieces(&HashSet::from(["0-b".to_string()]));
        assert_eq!(saves.piece("0-a"), None);
        assert_eq!(saves.piece("0-b"), Some(b"second".to_vec()));
        // The states are not pieces
        assert_eq!(saves.states().len(), 2);
        fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn slots_are_saved_apart() {
        let dir = storage::test_dir("slots");
        let saves = GameSaves::in_dir(dir.join("game"));
        assert_eq!(saves.times(), [None; SAVE_SLOTS]);
        assert!(saves.load(3).unwrap_err().contains("empty"));
        saves.save(3, b"\x00\xFF three").unwrap();
        saves.save(5, b"five").unwrap();
        fs::write(saves.slot_path(5), "damaged").unwrap();
        assert_eq!(saves.load(3).unwrap(), b"\x00\xFF three");
        let used = saves.times().map(|time| time.is_some());
        assert_eq!(used, [false, false, true, false, true]);
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn the_file_of_older_versions_is_split() {
        let dir = storage::test_dir("old-states");
        let old = |time: u64, data: &[u8]| serde_json::json!({"data": BASE64.encode(data), "timestamp": time, "rom_hash": "x"});
        let slots = serde_json::json!({"slots": {"1": old(1000, b"one"), "4": old(2000, b"four")}});
        fs::write(dir.join(OLD_FILE), slots.to_string()).unwrap();
        let newer = b"saved since then";
        fs::write(dir.join("state4.json"), newer).unwrap();

        let saves = GameSaves::in_dir(dir.clone());
        assert_eq!(saves.load(1).unwrap(), b"one");
        assert_eq!(seconds(saves.times()[0]), Some(1000));
        assert_eq!(saves.load(4).unwrap(), newer);
        assert!(!dir.join(OLD_FILE).exists() && dir.join("states.json.old").exists());

        fs::write(dir.join(OLD_FILE), "{ damaged").unwrap();
        let saves = GameSaves::in_dir(dir.clone());
        assert_eq!(saves.load(1).unwrap(), b"one");
        assert!(dir.join("states.json.broken").exists());
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn saves_of_another_hash_fill_only_what_is_missing() {
        let (from, to) = ("test_adopt_from", "test_adopt_to");
        let dirs = [from, to].map(|hash| GameSaves::saves_dir().join(hash));
        dirs.iter().for_each(|dir| drop(fs::remove_dir_all(dir)));
        GameSaves::adopt(from, to).unwrap();
        assert!(!dirs[1].exists());

        let old = GameSaves::of(from);
        old.save(1, b"old 1").unwrap();
        old.save(2, b"old 2").unwrap();
        fs::write(dirs[0].join(SAVE_RAM_FILE), b"old").unwrap();
        let own = GameSaves::of(to);
        own.save(1, b"own 1").unwrap();
        GameSaves::adopt(from, to).unwrap();
        assert_eq!(own.load(1).unwrap(), b"own 1");
        assert_eq!(own.load(2).unwrap(), b"old 2");
        assert_eq!(own.times()[1], old.times()[1]);
        assert_eq!(fs::read(dirs[1].join(SAVE_RAM_FILE)).unwrap(), b"old");

        fs::write(dirs[1].join(SAVE_RAM_FILE), b"own").unwrap();
        GameSaves::adopt(from, to).unwrap();
        assert_eq!(fs::read(dirs[1].join(SAVE_RAM_FILE)).unwrap(), b"own");
        dirs.iter().for_each(|dir| fs::remove_dir_all(dir).unwrap());
    }
}

use crate::storage;
use base64::{engine::general_purpose::STANDARD as BASE64, Engine};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::collections::HashMap;
use std::fs;
use std::io::ErrorKind;
use std::path::{Path, PathBuf};

/// Maximum number of save slots per game
pub const MAX_SAVE_SLOTS: u8 = 5;

/// Battery RAM of a game, in its folder in [`GameSaves::saves_dir`]
pub const SAVE_RAM_FILE: &str = "saveram.srm";

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SaveSlot {
    pub data: String, // Base64 encoded save state data
    pub timestamp: u64,
    #[serde(default)]
    pub rom_hash: Option<String>, // Hash of the ROM this state was saved with
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct GameSaves {
    pub slots: HashMap<u8, SaveSlot>, // Slots 1-5
}

/// Why save states could not be read
#[derive(Debug, thiserror::Error)]
pub enum LoadError {
    #[error("the save states of this game are damaged: {0}")]
    Damaged(serde_json::Error),
    #[error("cannot read the save states of this game: {0}")]
    Unreadable(std::io::Error),
}

impl GameSaves {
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
        let mut path = std::env::current_exe()
            .ok()
            .and_then(|p| p.parent().map(|p| p.to_path_buf()))
            .unwrap_or_else(|| PathBuf::from("."));
        path.push("saves");
        path
    }

    /// Get the path to a game's save file
    pub fn game_save_path(rom_hash: &str) -> PathBuf {
        let mut path = Self::saves_dir();
        path.push(rom_hash);
        path.push("states.json");
        path
    }

    /// Take over what was saved under another hash of the same game, where the
    /// game has nothing of its own. The old files are kept.
    pub fn adopt(from: &str, to: &str) -> Result<(), Box<dyn std::error::Error>> {
        let dir = |hash| Self::saves_dir().join(hash);
        if !dir(from).is_dir() {
            return Ok(());
        }
        let save_ram = dir(to).join(SAVE_RAM_FILE);
        if !save_ram.exists() {
            match fs::read(dir(from).join(SAVE_RAM_FILE)) {
                Ok(data) => storage::write_atomic(&save_ram, &data)?,
                Err(e) if e.kind() == ErrorKind::NotFound => {}
                Err(e) => return Err(e.into()),
            }
        }
        let mut saves = Self::load(to)?;
        let own = saves.slots.len();
        for (slot, mut state) in Self::load(from)?.slots {
            state.rom_hash = Some(to.to_string());
            saves.slots.entry(slot).or_insert(state);
        }
        if saves.slots.len() > own {
            saves.save(to)?;
        }
        Ok(())
    }

    /// Load the saves of a game from disk. Without a file it has none yet.
    pub fn load(rom_hash: &str) -> Result<Self, LoadError> {
        Self::load_file(&Self::game_save_path(rom_hash))
    }

    fn load_file(path: &Path) -> Result<Self, LoadError> {
        match fs::read(path) {
            Ok(contents) => serde_json::from_slice(&contents).map_err(LoadError::Damaged),
            Err(e) if e.kind() == ErrorKind::NotFound => Ok(Self::default()),
            Err(e) => Err(LoadError::Unreadable(e)),
        }
    }

    /// Like [`Self::load`], to add a state to the file. A damaged file is kept
    /// under another name.
    pub fn load_for_saving(rom_hash: &str) -> std::io::Result<Self> {
        Self::load_file_for_saving(&Self::game_save_path(rom_hash))
    }

    fn load_file_for_saving(path: &Path) -> std::io::Result<Self> {
        match Self::load_file(path) {
            Ok(saves) => Ok(saves),
            Err(LoadError::Damaged(e)) => {
                let kept = storage::set_aside(path)?;
                eprintln!("Damaged save states ({e}) moved to {}", kept.display());
                Ok(Self::default())
            }
            Err(LoadError::Unreadable(e)) => Err(e),
        }
    }

    /// Save the game saves to disk
    pub fn save(&self, rom_hash: &str) -> Result<(), Box<dyn std::error::Error>> {
        let contents = serde_json::to_string_pretty(self)?;
        storage::write_atomic(&Self::game_save_path(rom_hash), contents.as_bytes())?;
        Ok(())
    }

    /// Save state data to a specific slot (1-MAX_SAVE_SLOTS)
    pub fn save_slot(
        &mut self,
        slot: u8,
        data: &[u8],
        rom_hash: &str,
    ) -> Result<(), Box<dyn std::error::Error>> {
        if !(1..=MAX_SAVE_SLOTS).contains(&slot) {
            return Err(format!("Slot must be between 1 and {}", MAX_SAVE_SLOTS).into());
        }

        let encoded = BASE64.encode(data);
        let timestamp = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)?
            .as_secs();

        self.slots.insert(
            slot,
            SaveSlot {
                data: encoded,
                timestamp,
                rom_hash: Some(rom_hash.to_string()), // Store ROM hash for verification
            },
        );

        self.save(rom_hash)?;
        Ok(())
    }

    /// Load state data from a specific slot (1-MAX_SAVE_SLOTS)
    /// Verifies that the ROM hash matches if present in the save slot
    pub fn load_slot(
        &self,
        slot: u8,
        current_rom_hash: &str,
    ) -> Result<Vec<u8>, Box<dyn std::error::Error>> {
        if !(1..=MAX_SAVE_SLOTS).contains(&slot) {
            return Err(format!("Slot must be between 1 and {}", MAX_SAVE_SLOTS).into());
        }

        match self.slots.get(&slot) {
            Some(save_slot) => {
                // Verify ROM hash if present in save slot
                if let Some(ref saved_hash) = save_slot.rom_hash {
                    if saved_hash != current_rom_hash {
                        return Err(
                            "ROM hash mismatch: save state was created with a different ROM"
                                .to_string()
                                .into(),
                        );
                    }
                }

                let decoded = BASE64.decode(&save_slot.data)?;
                Ok(decoded)
            }
            None => Err(format!("No save data in slot {}", slot).into()),
        }
    }

    /// Check if a slot has data
    #[cfg(test)]
    pub fn has_slot(&self, slot: u8) -> bool {
        self.slots.contains_key(&slot)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_rom_hash() {
        let rom_data = b"test rom data";
        let hash = GameSaves::rom_hash(rom_data);
        assert_eq!(hash.len(), 64); // SHA256 produces 64 hex characters
                                    // Hash should be consistent
        assert_eq!(hash, GameSaves::rom_hash(rom_data));
    }

    #[test]
    fn test_save_load_slot() {
        let mut saves = GameSaves::default();
        let test_data = b"test save state data";
        let rom_hash = "test_hash_12345";

        // Create temporary test directory
        let test_dir = std::env::temp_dir().join("hemulator_test_saves");
        let _test_path = test_dir.join(rom_hash).join("states.json");

        // Manually save
        saves
            .save_slot(1, test_data, rom_hash)
            .expect("Failed to save");

        // Load from the same hash
        let loaded = GameSaves::load(rom_hash).unwrap();
        let decoded = loaded.load_slot(1, rom_hash).expect("Failed to load slot");

        assert_eq!(decoded, test_data);
        assert!(loaded.has_slot(1));
        assert!(!loaded.has_slot(2));

        // Clean up
        if test_dir.exists() {
            fs::remove_dir_all(&test_dir).unwrap();
        }
    }

    #[test]
    fn test_slot_validation() {
        let saves = GameSaves::default();
        let rom_hash = "test_hash";

        // Test invalid slots
        assert!(saves.load_slot(0, rom_hash).is_err());
        assert!(saves.load_slot(6, rom_hash).is_err());

        // Test valid slot that's empty
        assert!(saves.load_slot(3, rom_hash).is_err());
    }

    #[test]
    fn test_base64_encoding() {
        let mut saves = GameSaves::default();
        let test_data = b"\x00\x01\x02\xFF\xFE\xFD"; // Binary data
        let rom_hash = "test_binary_hash";

        saves.save_slot(2, test_data, rom_hash).unwrap();
        let loaded = GameSaves::load(rom_hash).unwrap();
        let decoded = loaded.load_slot(2, rom_hash).unwrap();

        assert_eq!(decoded, test_data);

        // Clean up
        let test_dir = std::env::temp_dir().join("hemulator_test_saves");
        if test_dir.exists() {
            fs::remove_dir_all(&test_dir).unwrap();
        }
    }

    #[test]
    fn saves_of_another_hash_fill_only_what_is_missing() {
        let (from, to) = ("test_adopt_from", "test_adopt_to");
        let dirs = [from, to].map(|hash| GameSaves::saves_dir().join(hash));
        dirs.iter().for_each(|dir| drop(fs::remove_dir_all(dir)));
        GameSaves::adopt(from, to).unwrap();
        assert!(!dirs[1].exists());

        let mut old = GameSaves::default();
        old.save_slot(1, b"old 1", from).unwrap();
        old.save_slot(2, b"old 2", from).unwrap();
        fs::write(dirs[0].join(SAVE_RAM_FILE), b"old").unwrap();
        GameSaves::default().save_slot(1, b"own 1", to).unwrap();
        GameSaves::adopt(from, to).unwrap();
        let saves = GameSaves::load(to).unwrap();
        assert_eq!(saves.load_slot(1, to).unwrap(), b"own 1");
        assert_eq!(saves.load_slot(2, to).unwrap(), b"old 2");
        assert_eq!(fs::read(dirs[1].join(SAVE_RAM_FILE)).unwrap(), b"old");

        fs::write(dirs[1].join(SAVE_RAM_FILE), b"own").unwrap();
        GameSaves::adopt(from, to).unwrap();
        assert_eq!(fs::read(dirs[1].join(SAVE_RAM_FILE)).unwrap(), b"own");
        dirs.iter().for_each(|dir| fs::remove_dir_all(dir).unwrap());
    }

    #[test]
    fn test_rom_hash_verification() {
        let mut saves = GameSaves::default();
        let test_data = b"test state data";
        let rom_hash1 = "original_rom_hash";
        let rom_hash2 = "different_rom_hash";

        // Save with one ROM hash
        saves.save_slot(1, test_data, rom_hash1).unwrap();

        // Try to load with different ROM hash - should fail
        let loaded = GameSaves::load(rom_hash1).unwrap();
        let result = loaded.load_slot(1, rom_hash2);
        assert!(result.is_err());
        assert!(result
            .unwrap_err()
            .to_string()
            .contains("ROM hash mismatch"));

        // Load with correct ROM hash - should succeed
        let result = loaded.load_slot(1, rom_hash1);
        assert!(result.is_ok());
        assert_eq!(result.unwrap(), test_data);

        // Clean up
        let test_dir = std::env::temp_dir().join("hemulator_test_saves");
        if test_dir.exists() {
            fs::remove_dir_all(&test_dir).unwrap();
        }
    }

    #[test]
    fn damaged_file_is_kept_when_saving() {
        let dir = storage::test_dir("states");
        let path = dir.join("states.json");
        assert!(GameSaves::load_file(&path).unwrap().slots.is_empty());
        fs::write(&path, "{ damaged").unwrap();
        assert!(matches!(
            GameSaves::load_file(&path),
            Err(LoadError::Damaged(_))
        ));
        let saves = GameSaves::load_file_for_saving(&path).unwrap();
        assert!(saves.slots.is_empty());
        assert_eq!(
            fs::read(dir.join("states.json.broken")).unwrap(),
            b"{ damaged"
        );
        fs::remove_dir_all(dir).unwrap();
    }
}

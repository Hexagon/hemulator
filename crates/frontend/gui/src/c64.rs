//! Commodore 64: finding its ROMs, and keyboard and joysticks
//!
//! The keyboard of the host is both the C64's keyboard and, through the
//! controller bindings, a joystick. Joystick keys must not type at the same
//! time, so they go to one of the two.

use crate::input::{PadState, PlayerBindings, VirtualButton as V};
use crate::window_backend::{string_to_key, Key};
use emu_c64::keyboard::SPACE_BUTTON;
use emu_c64::{media, C64System, ExpansionKind, Model};
use emu_core::System;
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};

const ROMS: [&str; 4] = ["KERNAL", "BASIC", "Characters", "Drive"];
/// Folders next to a game in which ROMs are looked for
const ROM_FOLDERS: [&str; 5] = ["", "roms", "bios", "C64", "DRIVES"];
/// Larger files are no ROMs
const MAX_ROM_SIZE: u64 = 0x4000;

/// What the keys that are bound to the first joystick do
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub enum JoystickKeys {
    /// They type while a program waits for a line of text, and are a joystick
    /// otherwise
    #[default]
    Automatic,
    Joystick,
    Type,
}

impl JoystickKeys {
    pub const ALL: [Self; 3] = [Self::Automatic, Self::Joystick, Self::Type];

    pub fn name(self) -> &'static str {
        match self {
            Self::Automatic => "Automatic",
            Self::Joystick => "Joystick",
            Self::Type => "Type",
        }
    }
}

/// Settings in the "Machine" section
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Config {
    pub model: Model,
    pub expansion: ExpansionKind,
    pub input: InputConfig,
    pub has_freeze_button: bool,
    /// The freeze button was pressed.
    pub freeze: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct InputConfig {
    /// The first player's joystick is in port 1. Most games use port 2.
    pub swapped: bool,
    pub keys: JoystickKeys,
}

impl InputConfig {
    /// Whether the keys bound to the joystick are one at the moment
    pub fn is_joystick(&self, sys: &C64System) -> bool {
        match self.keys {
            JoystickKeys::Automatic => !sys.is_waiting_for_text(),
            JoystickKeys::Joystick => true,
            JoystickKeys::Type => false,
        }
    }
}

impl Config {
    pub fn of(sys: &C64System, input: InputConfig) -> Self {
        Self {
            model: sys.model(),
            expansion: sys.expansion(),
            input,
            has_freeze_button: sys.has_freeze_button(),
            freeze: false,
        }
    }

    /// Make the changes that the user has chosen.
    pub fn apply(&self, sys: &mut C64System) {
        if self.model != sys.model() {
            sys.set_model(self.model);
        }
        if self.expansion != sys.expansion() {
            sys.set_expansion(self.expansion);
        }
        if self.freeze {
            sys.press_freeze();
        }
    }
}

/// A new machine with its media
pub struct Loaded {
    pub system: C64System,
    /// Mount points and files
    pub mounts: Vec<(String, String)>,
    pub message: String,
}

/// Build a machine for a program, disk, tape or cartridge. The ROMs come from
/// the current machine, or from files near the program or near `rom_file`.
pub fn load(
    data: &[u8],
    path: &str,
    rom_file: Option<&str>,
    current: Option<&mut C64System>,
) -> Result<Loaded, String> {
    let extension = Path::new(path).extension().unwrap_or_default();
    let point = media::mount_point(data, &extension.to_string_lossy())
        .ok_or("not a file for the C64".to_string())?;
    let mut loaded = Loaded {
        system: C64System::new(),
        mounts: Vec::new(),
        message: String::new(),
    };
    match current {
        Some(current) if current.has_system_roms() => {
            // The current machine keeps its ROMs if the file is refused.
            C64System::new()
                .mount(point, data)
                .map_err(|e| e.to_string())?;
            loaded.system = C64System::with_model(current.model());
            loaded.system.take_roms(current);
        }
        _ => {
            for near in rom_file.into_iter().chain([path]) {
                mount_roms(&mut loaded, near);
            }
        }
    }
    loaded
        .system
        .mount(point, data)
        .map_err(|e| e.to_string())?;
    loaded.mounts.push((point.to_string(), path.to_string()));
    loaded.message = if loaded.system.has_system_roms() || point == "Cartridge" {
        format!("C64: {point} loaded")
    } else {
        "C64: KERNAL, BASIC and character ROM not found. Put them next to the program, or \
         mount them in the Mounts section"
            .to_string()
    };
    if point == "Disk" && !loaded.system.is_mounted("Drive") {
        loaded
            .message
            .push_str(". Without a 1541 ROM only the first program of the disk is loaded");
    }
    Ok(loaded)
}

/// Mount the ROMs that are in the folder of a file and in some folders in it.
fn mount_roms(loaded: &mut Loaded, near: &str) {
    let folder = Path::new(near).parent().unwrap_or(Path::new(""));
    let mut files: Vec<PathBuf> = ROM_FOLDERS
        .iter()
        .map(|name| match folder.join(name) {
            path if path.as_os_str().is_empty() => PathBuf::from("."),
            path => path,
        })
        .filter_map(|folder| std::fs::read_dir(folder).ok())
        .flat_map(|entries| entries.flatten().map(|entry| entry.path()))
        .filter(|path| {
            let info = std::fs::metadata(path);
            info.is_ok_and(|i| i.is_file() && matches!(i.len(), 0x1000 | 0x2000 | MAX_ROM_SIZE))
        })
        .collect();
    // Among versions of the same ROM, the last name is usually the newest
    files.sort();
    for path in files.into_iter().rev() {
        let Ok(data) = std::fs::read(&path) else {
            continue;
        };
        if let Some(id) = media::identify_rom(&data).filter(|id| ROMS.contains(id)) {
            if !loaded.system.is_mounted(id) && loaded.system.mount(id, &data).is_ok() {
                let path = path.to_string_lossy().to_string();
                loaded.mounts.push((id.to_string(), path));
            }
        }
    }
}

/// Keys of the first player's joystick, which do not type while they are one
pub fn joystick_keys(bindings: &PlayerBindings) -> Vec<Key> {
    [V::Up, V::Down, V::Left, V::Right, V::A, V::B]
        .iter()
        .filter_map(|button| bindings.keys.get(button))
        .flatten()
        .filter_map(|name| string_to_key(name))
        .collect()
}

/// Feed one player's joystick for a frame.
pub fn apply(sys: &mut C64System, player: usize, pad: &PadState, config: InputConfig) {
    let bits = [V::Up, V::Down, V::Left, V::Right, V::A];
    let state = bits
        .iter()
        .enumerate()
        .fold(0, |state, (n, &b)| state | (pad.pressed(b) as u8) << n);
    let port = player ^ config.swapped as usize;
    sys.set_controller(port, state);
    // Many games have a second button on the space bar
    if player == 0 {
        sys.key_event(SPACE_BUTTON, pad.pressed(V::B));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn roms_are_found_by_their_contents() {
        let folder = std::env::temp_dir().join(format!("hemulator-c64-{}", std::process::id()));
        std::fs::create_dir_all(folder.join("roms")).unwrap();
        let mut basic = vec![0; 0x2000];
        basic[4..12].copy_from_slice(b"CBMBASIC");
        std::fs::write(folder.join("roms").join("anything.rom"), basic).unwrap();
        std::fs::write(folder.join("other.bin"), vec![0; 0x2000]).unwrap();
        let program = folder.join("game.prg").to_string_lossy().to_string();
        let loaded = load(&[1, 8, 0, 0], &program, None, None).unwrap();
        let ids: Vec<&str> = loaded.mounts.iter().map(|m| m.0.as_str()).collect();
        assert_eq!(ids, ["BASIC", "Program"]);
        assert!(!loaded.system.has_system_roms());
        assert!(loaded.message.contains("ROM not found"));
        assert!(load(b"?", "readme.txt", None, None).is_err());
        std::fs::remove_dir_all(folder).unwrap();
    }
}

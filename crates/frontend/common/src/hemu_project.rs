//! The `.hemu` project file: which system, its media and its settings.
//!
//! This is only the format. `project.rs` turns a file into a running system
//! and back.

use crate::display_filter::DisplayFilter;
use crate::settings::InputConfig;
use crate::storage;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::fs;
use std::io;
use std::path::{Component, Path, PathBuf};

/// Newest format this program knows. Raise it when an older version would
/// misread a file; new optional fields do not need it.
pub const VERSION: u32 = 2;

#[derive(Debug, thiserror::Error)]
pub enum ProjectError {
    #[error("{0}")]
    Io(#[from] io::Error),
    #[error("not a valid project file ({0})")]
    Format(#[from] serde_json::Error),
}

/// Display settings (window size and CRT filter)
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct DisplaySettings {
    /// Size of the window in pixels
    pub window_width: usize,
    pub window_height: usize,
    #[serde(default)]
    pub display_filter: DisplayFilter,
}

/// What [`HemuProject::stream`] can be
pub mod stream {
    pub const AUTOMATIC: &str = "automatic";
    pub const H264: &str = "h264";
    pub const EXACT: &str = "exact";
    pub const ALL: [&str; 3] = [AUTOMATIC, H264, EXACT];
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct HemuProject {
    /// See [`VERSION`]
    pub version: u32,
    /// Target system (e.g., "pc", "nes", "gameboy")
    pub system: String,
    /// Mount point ID (e.g., "BIOS", "FloppyA", "Cartridge") and file, absolute
    /// or relative to the project file
    #[serde(default)]
    pub mounts: BTreeMap<String, String>,
    /// Without it the window and the filter stay as they are.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub display: Option<DisplaySettings>,
    /// Input settings used instead of those in `config.json`
    #[serde(skip_serializing_if = "Option::is_none")]
    pub input: Option<InputConfig>,
    /// How Hemulator Server sends the picture, one of [`stream`]. Anything else, also from a
    /// newer version, is kept and means the same as nothing: automatic.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub stream: Option<String>,
    /// Settings of the machine by the ids of [`emu_core::options`]. Version 1 had
    /// other structures here, see `machine.rs`.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub machine: BTreeMap<String, serde_json::Value>,

    // Only in files of version 1, which described the PC with these
    #[serde(default, skip_serializing)]
    pub boot_priority: Option<String>,
    #[serde(default, skip_serializing)]
    pub cpu_model: Option<String>,
    #[serde(default, skip_serializing)]
    pub memory_kb: Option<u32>,
    #[serde(default, skip_serializing)]
    pub video_mode: Option<String>,
}

impl HemuProject {
    pub fn new(system: &str) -> Self {
        Self {
            version: VERSION,
            system: system.to_string(),
            mounts: BTreeMap::new(),
            display: None,
            input: None,
            stream: None,
            boot_priority: None,
            cpu_model: None,
            memory_kb: None,
            video_mode: None,
            machine: BTreeMap::new(),
        }
    }

    pub fn load(path: &Path) -> Result<Self, ProjectError> {
        Ok(serde_json::from_str(&fs::read_to_string(path)?)?)
    }

    pub fn save(&self, path: &Path) -> Result<(), ProjectError> {
        let contents = serde_json::to_vec_pretty(self)?;
        Ok(storage::write_atomic(path, &contents)?)
    }
}

/// `path` as it is written in a project in the folder `dir`: relative, so that
/// the folder can be moved, unless the two have nothing in common.
pub fn relative_path(path: &Path, dir: &Path) -> String {
    let path = absolute(path);
    let dir = absolute(dir);
    let common = path
        .components()
        .zip(dir.components())
        .take_while(|(a, b)| a == b)
        .count();
    let is_shared = path
        .components()
        .take(common)
        .any(|c| matches!(c, Component::Normal(_)));
    if !is_shared {
        return path.to_string_lossy().into_owned();
    }
    let up = dir.components().skip(common).map(|_| "..".into());
    let down = path
        .components()
        .skip(common)
        .map(|c| c.as_os_str().to_string_lossy().into_owned());
    // Windows reads "/" too, so the file works on every platform.
    up.chain(down).collect::<Vec<String>>().join("/")
}

/// Whether a file is a project, by its name
pub fn is_project(path: &Path) -> bool {
    let extension = path.extension().unwrap_or_default();
    extension.eq_ignore_ascii_case("hemu")
}

/// Absolute and without `.` and `..`
pub fn absolute(path: &Path) -> PathBuf {
    let full = std::path::absolute(path).unwrap_or_else(|_| path.to_path_buf());
    let mut clean = PathBuf::new();
    for component in full.components() {
        match component {
            Component::CurDir => {}
            Component::ParentDir => {
                clean.pop();
            }
            other => clean.push(other),
        }
    }
    // `..` after a symbolic link leads elsewhere.
    if full.exists() && !clean.exists() {
        return full;
    }
    clean
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_saved_project_is_read_back() {
        let dir = storage::test_dir("hemu-file");
        let file = dir.join("a.hemu");
        let mut project = HemuProject::new("pc");
        project.mounts.insert("FloppyA".into(), "disk.img".into());
        project.machine.insert("memory_kb".into(), "512".into());
        project.save(&file).unwrap();

        let loaded = HemuProject::load(&file).unwrap();
        assert_eq!(loaded.version, VERSION);
        assert_eq!(loaded.system, "pc");
        assert_eq!(loaded.mounts, project.mounts);
        assert_eq!(loaded.display, project.display);
        assert_eq!(loaded.machine, project.machine);

        fs::write(&file, "{").unwrap();
        assert!(matches!(
            HemuProject::load(&file),
            Err(ProjectError::Format(_))
        ));
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn only_version_and_system_are_required() {
        let project: HemuProject =
            serde_json::from_str(r#"{"version": 1, "system": "nes"}"#).unwrap();
        assert!(
            project.mounts.is_empty() && project.display.is_none() && project.machine.is_empty()
        );
    }

    #[cfg(unix)]
    #[test]
    fn paths_are_relative_to_the_project() {
        let relative = |path: &str| relative_path(Path::new(path), Path::new("/home/me/games"));
        assert_eq!(relative("/home/me/games/a.nes"), "a.nes");
        assert_eq!(relative("/home/me/games/x/../roms/a.nes"), "roms/a.nes");
        assert_eq!(relative("/home/me/disks/c.img"), "../disks/c.img");
        assert_eq!(relative("/mnt/c.img"), "/mnt/c.img");
    }
}

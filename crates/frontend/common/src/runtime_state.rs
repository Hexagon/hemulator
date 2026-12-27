//! What the running machine was started from: its project, media and settings.

use crate::system::EmulatorSystem;
use crate::{c64, display_filter, machine, project, settings, settings::Settings};
use std::collections::{BTreeMap, HashMap, HashSet};
use std::path::PathBuf;

/// Runtime state for tracking currently loaded project and mounts
pub struct RuntimeState {
    /// Currently loaded .hemu project file path (if any)
    pub current_project_path: Option<PathBuf>,
    /// What the project had for the options that were turned off when it was
    /// opened, because the user has not let it reach the local network
    pub closed_local_network: machine::Values,
    /// Current mount points (mount_id -> file_path)
    /// This is runtime-only and not persisted to config.json
    pub current_mounts: HashMap<String, String>,
    /// Project-specific input override (when using per-project config)
    /// None means using global config.json settings
    pub input_override: Option<settings::InputConfig>,
    /// How keyboard and controllers are connected to a C64
    pub c64_input: c64::InputConfig,
    /// Filter of the open project, instead of the one in config.json
    pub display_filter: Option<display_filter::DisplayFilter>,
    /// Files of the open project that could not be mounted. They are kept when
    /// it is saved.
    pub missing_mounts: BTreeMap<String, String>,
    /// Files that could not be saved while running
    pub failed_saves: HashSet<String>,
    /// The system reported an error, and the user has done nothing about it yet
    pub stopped: bool,
}

impl RuntimeState {
    pub fn new() -> Self {
        Self {
            current_project_path: None,
            closed_local_network: machine::Values::new(),
            current_mounts: HashMap::new(),
            input_override: None,
            c64_input: c64::InputConfig::default(),
            display_filter: None,
            missing_mounts: BTreeMap::new(),
            failed_saves: HashSet::new(),
            stopped: false,
        }
    }

    pub fn set_mount(&mut self, mount_id: String, path: String) {
        self.failed_saves.remove(&path);
        if !project::is_own_save(&path) {
            self.missing_mounts.remove(&mount_id);
        }
        self.current_mounts.insert(mount_id, path);
    }

    /// Forget the files of media that are no longer in the system.
    pub fn drop_unmounted(&mut self, sys: &EmulatorSystem) {
        self.current_mounts.retain(|id, _| sys.is_mounted(id));
    }

    pub fn get_mount(&self, mount_id: &str) -> Option<&String> {
        self.current_mounts.get(mount_id)
    }

    /// Forget the media and the project of the last system.
    pub fn clear_mounts(&mut self) {
        self.current_mounts.clear();
        self.leave_project();
    }

    /// What runs from now on does not belong to the open project.
    pub fn leave_project(&mut self) {
        self.current_project_path = None;
        self.closed_local_network.clear();
        self.input_override = None;
        self.display_filter = None;
        self.missing_mounts.clear();
    }

    /// Input settings in use
    pub fn input<'a>(&'a self, settings: &'a Settings) -> &'a settings::InputConfig {
        self.input_override.as_ref().unwrap_or(&settings.input)
    }

    /// Display filter in use
    pub fn display_filter(&self, settings: &Settings) -> display_filter::DisplayFilter {
        self.display_filter.unwrap_or(settings.display_filter)
    }
}

impl Default for RuntimeState {
    fn default() -> Self {
        Self::new()
    }
}

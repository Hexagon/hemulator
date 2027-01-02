//! What the running machine was started from: its project, media and settings.

use crate::claims::Claim;
use crate::system::EmulatorSystem;
use crate::{c64, display_filter, machine, project, settings, settings::Settings};
use std::collections::{BTreeMap, HashMap, HashSet};
use std::path::{Path, PathBuf};

/// Runtime state for tracking currently loaded project and mounts
pub struct RuntimeState {
    /// Currently loaded .hemu project file path (if any)
    pub current_project_path: Option<PathBuf>,
    /// What the project had for the options that were turned off when it was
    /// opened, because the user has not let it reach the local network
    pub closed_options: machine::Values,
    /// What the project has that this computer cannot do, such as a virtual processor.
    /// It is kept when the project is saved, for computers that can.
    pub not_here: machine::Values,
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
    /// How the server sends the picture, see [`crate::hemu_project::HemuProject::stream`]
    pub stream: Option<String>,
    /// Files of the open project that could not be mounted. They are kept when
    /// it is saved.
    pub missing_mounts: BTreeMap<String, String>,
    /// Files that could not be saved while running
    pub failed_saves: HashSet<String>,
    /// Files in `current_mounts` by mount point, with the right to write to them or None
    /// if another machine has it
    claims: HashMap<String, (String, Option<Claim>)>,
    /// The system reported an error, and the user has done nothing about it yet
    pub stopped: bool,
}

impl RuntimeState {
    pub fn new() -> Self {
        Self {
            current_project_path: None,
            closed_options: machine::Values::new(),
            not_here: machine::Values::new(),
            current_mounts: HashMap::new(),
            input_override: None,
            c64_input: c64::InputConfig::default(),
            display_filter: None,
            stream: None,
            missing_mounts: BTreeMap::new(),
            failed_saves: HashSet::new(),
            claims: HashMap::new(),
            stopped: false,
        }
    }

    pub fn set_mount(&mut self, mount_id: String, path: String) {
        self.failed_saves.remove(&path);
        if !project::is_own_save(&path) {
            self.missing_mounts.remove(&mount_id);
        }
        // The file has been read again, so it can be claimed again.
        if !self.may_write(&mount_id) {
            self.claims.remove(&mount_id);
        }
        self.current_mounts.insert(mount_id, path);
    }

    /// Claim the files that have been mounted since the last call. Returns the mount
    /// points whose file belongs to another machine.
    pub fn claim_files(&mut self) -> Vec<String> {
        let mounts = &self.current_mounts;
        self.claims
            .retain(|id, (path, _)| mounts.get(id) == Some(path));
        let mut taken = Vec::new();
        for (id, path) in mounts {
            if !self.claims.contains_key(id) {
                let claim = Claim::new(Path::new(path));
                if claim.is_none() {
                    taken.push(id.clone());
                }
                self.claims.insert(id.clone(), (path.clone(), claim));
            }
        }
        taken
    }

    /// Whether what the machine writes to a mounted file is saved, after
    /// [`Self::claim_files`]
    pub fn may_write(&self, mount_id: &str) -> bool {
        let claim = self.claims.get(mount_id);
        claim.is_some_and(|(_, claim)| claim.is_some())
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
        self.closed_options.clear();
        self.not_here.clear();
        self.input_override = None;
        self.display_filter = None;
        self.stream = None;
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

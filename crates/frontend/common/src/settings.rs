use crate::display_filter::DisplayFilter;
use crate::input::{builtin_system_bindings, default_pad_bindings, PlayerBindings, VirtualButton};
use crate::keys::{key_to_string, Key};
use crate::machine::Permission;
use crate::storage;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::HashMap;
use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::{Path, PathBuf};

/// Scaling mode for emulator display
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
pub enum ScalingMode {
    /// Original size: 1:1 pixel mapping, centered
    Original,
    /// Fit to window: Scale to fit maintaining aspect ratio
    #[default]
    Fit,
    /// Stretch: Fill entire window, ignoring aspect ratio
    Stretch,
}

impl ScalingMode {
    pub fn name(&self) -> &str {
        match self {
            ScalingMode::Original => "Original",
            ScalingMode::Fit => "Fit",
            ScalingMode::Stretch => "Stretch",
        }
    }
}

/// What is drawn around the picture
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
pub enum PictureFrame {
    #[default]
    None,
    WoodTv,
    Monitor,
    Arcade,
    Handheld,
}

impl PictureFrame {
    pub const ALL: [Self; 5] = [
        Self::None,
        Self::WoodTv,
        Self::Monitor,
        Self::Arcade,
        Self::Handheld,
    ];

    pub fn name(self) -> &'static str {
        match self {
            Self::None => "None",
            Self::WoodTv => "Wooden TV",
            Self::Monitor => "Computer monitor",
            Self::Arcade => "Arcade machine",
            Self::Handheld => "Handheld console",
        }
    }
}

/// The panel to the left of the picture
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
pub enum SidePanel {
    Hidden,
    Machine,
    SaveStates,
    Debugger,
    Input,
    /// The user has not chosen, or a later version has
    #[default]
    #[serde(other)]
    Unset,
}

/// Which parts of the panel for the machine are open
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Panels {
    pub metrics: bool,
    pub machine: bool,
    pub controller: bool,
    pub mounts: bool,
}

impl Panels {
    fn any(self) -> bool {
        self.metrics || self.machine || self.controller || self.mounts
    }
}

impl Default for Panels {
    fn default() -> Self {
        Self {
            metrics: false,
            machine: true,
            controller: false,
            mounts: true,
        }
    }
}

/// Standard controller button mapping (for NES, SNES, GB, etc.)
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct KeyMapping {
    pub a: String,
    pub b: String,
    #[serde(default = "default_empty_string")]
    pub x: String, // For SNES and future systems
    #[serde(default = "default_empty_string")]
    pub y: String, // For SNES and future systems
    #[serde(default = "default_empty_string")]
    pub l: String, // For SNES shoulder buttons
    #[serde(default = "default_empty_string")]
    pub r: String, // For SNES shoulder buttons
    pub select: String,
    pub start: String,
    pub up: String,
    pub down: String,
    pub left: String,
    pub right: String,
}

fn default_empty_string() -> String {
    String::new()
}

impl Default for KeyMapping {
    fn default() -> Self {
        Self {
            a: "Z".to_string(),
            b: "X".to_string(),
            x: "A".to_string(),
            y: "S".to_string(),
            l: "Q".to_string(),
            r: "W".to_string(),
            select: "LeftShift".to_string(),
            start: "Enter".to_string(),
            up: "Up".to_string(),
            down: "Down".to_string(),
            left: "Left".to_string(),
            right: "Right".to_string(),
        }
    }
}

impl KeyMapping {
    /// Default mapping for Player 2
    pub fn player2_default() -> Self {
        Self {
            a: "U".to_string(),
            b: "O".to_string(),
            x: "Y".to_string(),
            y: "H".to_string(),
            l: "T".to_string(),
            r: "R".to_string(),
            select: "RightShift".to_string(),
            start: "P".to_string(), // P key (single key on right side)
            up: "I".to_string(),
            down: "K".to_string(),
            left: "J".to_string(),
            right: "L".to_string(),
        }
    }

    /// No keys, as for players 3 to 5 until the user chooses some
    pub fn unmapped() -> Self {
        Self {
            a: String::new(),
            b: String::new(),
            x: String::new(),
            y: String::new(),
            l: String::new(),
            r: String::new(),
            select: String::new(),
            start: String::new(),
            up: String::new(),
            down: String::new(),
            left: String::new(),
            right: String::new(),
        }
    }
}

/// Players that can have keys and gamepads: a multitap of the PC Engine has five.
pub const PLAYERS: usize = 5;

/// Input configuration for all players
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct InputConfig {
    #[serde(default)]
    pub player1: KeyMapping,
    #[serde(default)]
    pub player2: KeyMapping,
    #[serde(default)]
    pub player3: KeyMapping,
    #[serde(default)]
    pub player4: KeyMapping,
    /// Files from before there were five players do not have it.
    #[serde(default = "KeyMapping::unmapped")]
    pub player5: KeyMapping,
    /// Host modifier key for switching to host mode (function keys) in PC emulation
    /// Default: RightCtrl
    #[serde(default = "default_host_modifier")]
    pub host_modifier: String,

    /// Key and gamepad bindings on top of the per-player keyboard mappings
    /// above (see [`InputConfig::resolve`]).
    #[serde(default)]
    pub bindings: InputBindings,

    /// Mouse sensitivity multiplier (default: 1.0)
    #[serde(default = "default_mouse_sensitivity")]
    pub mouse_sensitivity: f32,

    /// Enable mouse input for systems that support it (default: true)
    #[serde(default = "default_mouse_enabled")]
    pub mouse_enabled: bool,
}

fn default_host_modifier() -> String {
    "RightCtrl".to_string()
}

fn default_mouse_enabled() -> bool {
    true
}

fn default_mouse_sensitivity() -> f32 {
    1.0
}

impl Default for InputConfig {
    fn default() -> Self {
        Self {
            player1: KeyMapping::default(),
            player2: KeyMapping::player2_default(),
            player3: KeyMapping::unmapped(),
            player4: KeyMapping::unmapped(),
            player5: KeyMapping::unmapped(),
            host_modifier: default_host_modifier(),
            bindings: InputBindings::default(),
            mouse_sensitivity: default_mouse_sensitivity(),
            mouse_enabled: default_mouse_enabled(),
        }
    }
}

/// User binding overrides. Stored as differences from the built-in
/// defaults, so new defaults reach users who never changed a button.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct InputBindings {
    /// Use gamepads (default: true)
    #[serde(default = "default_true")]
    pub gamepad_enabled: bool,
    /// Analog dead zone, 0.0..1.0 of full deflection (default: 0.25)
    #[serde(default = "default_deadzone")]
    pub deadzone: f32,
    /// Overrides for all systems, per player (index 0 = player 1)
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub all: Vec<PlayerBindings>,
    /// Overrides per system id ("nes", "n64", …), per player
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub systems: BTreeMap<String, Vec<PlayerBindings>>,
}

fn default_true() -> bool {
    true
}

fn default_deadzone() -> f32 {
    0.25
}

impl Default for InputBindings {
    fn default() -> Self {
        Self {
            gamepad_enabled: true,
            deadzone: default_deadzone(),
            all: Vec::new(),
            systems: BTreeMap::new(),
        }
    }
}

/// Where a binding change is stored
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum BindingScope {
    AllSystems,
    System(String),
}

impl InputBindings {
    /// Mutable override set for `scope`/`player`, created on demand
    pub fn overrides_mut(&mut self, scope: &BindingScope, player: usize) -> &mut PlayerBindings {
        let list = match scope {
            BindingScope::AllSystems => &mut self.all,
            BindingScope::System(id) => self.systems.entry(id.clone()).or_default(),
        };
        if list.len() <= player {
            list.resize(player + 1, PlayerBindings::default());
        }
        &mut list[player]
    }

    /// Drop all user overrides for `scope`/`player`
    pub fn reset(&mut self, scope: &BindingScope, player: usize) {
        let list = match scope {
            BindingScope::AllSystems => Some(&mut self.all),
            BindingScope::System(id) => self.systems.get_mut(id),
        };
        if let Some(list) = list {
            if let Some(b) = list.get_mut(player) {
                *b = PlayerBindings::default();
            }
        }
    }
}

impl InputConfig {
    /// Keyboard mapping of a player (0-4)
    pub fn key_mapping(&self, player: usize) -> &KeyMapping {
        match player {
            0 => &self.player1,
            1 => &self.player2,
            2 => &self.player3,
            3 => &self.player4,
            _ => &self.player5,
        }
    }

    /// Whether a player has bound `key` in `system`
    pub fn uses_key(&self, system: Option<&str>, key: Key) -> bool {
        let key = key_to_string(key);
        (0..PLAYERS).any(|player| {
            let bindings = self.resolve(system, player);
            bindings.keys.values().flatten().any(|bound| *bound == key)
        })
    }

    /// Effective bindings of `player` (0-4) for `system`. Layers, later wins
    /// per virtual button and device kind:
    /// 1. keyboard mapping (`player1`..`player5`) + default gamepad layout
    /// 2. user overrides for all systems (`bindings.all`)
    /// 3. built-in defaults for the system (e.g. N64 layout)
    /// 4. user overrides for the system (`bindings.systems`)
    pub fn resolve(&self, system: Option<&str>, player: usize) -> PlayerBindings {
        let km = self.key_mapping(player);
        let mut b = PlayerBindings::default();
        for (vb, key) in [
            (VirtualButton::A, &km.a),
            (VirtualButton::B, &km.b),
            (VirtualButton::X, &km.x),
            (VirtualButton::Y, &km.y),
            (VirtualButton::L, &km.l),
            (VirtualButton::R, &km.r),
            (VirtualButton::Select, &km.select),
            (VirtualButton::Start, &km.start),
            (VirtualButton::Up, &km.up),
            (VirtualButton::Down, &km.down),
            (VirtualButton::Left, &km.left),
            (VirtualButton::Right, &km.right),
        ] {
            if !key.is_empty() {
                b.keys.insert(vb, vec![key.clone()]);
            }
        }
        b.pad = default_pad_bindings();
        if let Some(o) = self.bindings.all.get(player) {
            b.overlay(o);
        }
        if let Some(sys) = system {
            b.overlay(&builtin_system_bindings(sys, player));
            if let Some(o) = self.bindings.systems.get(sys).and_then(|l| l.get(player)) {
                b.overlay(o);
            }
        }
        b
    }
}

/// The library shows all of them, and the menu the first ones.
const MAX_RECENT_FILES: usize = 24;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Settings {
    // Input configuration supporting multiple players
    #[serde(default)]
    pub input: InputConfig,

    #[serde(default = "default_window_width")]
    pub window_width: usize,
    #[serde(default = "default_window_height")]
    pub window_height: usize,
    #[serde(default)]
    pub recent_files: Vec<String>, // List of recently opened ROM files (max MAX_RECENT_FILES)
    #[serde(default)]
    pub display_filter: DisplayFilter,
    #[serde(default = "default_emulation_speed", skip_serializing)] // Runtime only, not saved
    pub emulation_speed: f64, // Speed multiplier: 0.0 (pause), 0.25, 0.5, 1.0, 2.0, 10.0
    #[serde(default = "default_volume")]
    pub volume: u8, // Percent
    #[serde(default)]
    pub muted: bool,
    #[serde(default)]
    pub scaling_mode: ScalingMode, // How to scale emulator display
    #[serde(default)]
    pub picture_frame: PictureFrame,
    #[serde(default)]
    pub panels: Panels,
    #[serde(default)]
    pub side_panel: SidePanel,
    /// The inspector is to the right of the picture, not below it.
    #[serde(default)]
    pub inspector_beside: bool,
    /// Size of the texts and controls of the window in percent
    #[serde(default = "default_interface_size")]
    pub interface_size: u16,
    /// Where to look for games
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub library_folders: Vec<String>,
    /// Open the machines of the last time at the start
    #[serde(default = "default_reopen_machines")]
    pub reopen_machines: bool,
    /// Emulated 3D cards draw with the graphics card of this computer
    #[serde(default = "default_use_gpu")]
    pub use_gpu: bool,
    #[serde(default)]
    pub square_pixels: bool, // Ignore the shape of the pixels on the original screen
    #[serde(default, skip_serializing)] // Runtime only, not saved
    pub fullscreen: bool, // Fullscreen state
    #[serde(default, skip_serializing)] // Runtime only, not saved
    pub fullscreen_with_gui: bool, // Fullscreen with GUI overlay
    #[serde(default = "default_log_rate_limit")]
    pub log_rate_limit: usize, // Maximum logs per second per category (default: 60)
    /// Settings of the machines by system, for the games to come
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub machine: BTreeMap<String, BTreeMap<String, String>>,
    /// Projects whose machines may reach this computer and its local network:
    /// those where the user turned that on here. A project cannot give itself
    /// the permission, since it may come from someone else.
    #[serde(default, skip_serializing_if = "BTreeSet::is_empty")]
    pub local_network_projects: BTreeSet<String>,
    /// Projects whose machines may use the bridge, in the same way
    #[serde(default, skip_serializing_if = "BTreeSet::is_empty")]
    pub bridge_projects: BTreeSet<String>,
    /// Whether the projects from before `local_network_projects` existed are in it
    #[serde(default)]
    pub local_network_checked: bool,
    #[serde(default, flatten, skip_serializing_if = "HashMap::is_empty")]
    pub extra: HashMap<String, Value>,
}

fn default_log_rate_limit() -> usize {
    60 // Default: 60 logs per second per category
}

fn default_window_width() -> usize {
    1100
}

fn default_window_height() -> usize {
    700
}

fn default_volume() -> u8 {
    100
}

fn default_interface_size() -> u16 {
    100
}

fn default_reopen_machines() -> bool {
    true
}

fn default_use_gpu() -> bool {
    true
}

fn default_emulation_speed() -> f64 {
    1.0 // Normal speed
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            input: InputConfig::default(),
            window_width: default_window_width(),
            window_height: default_window_height(),
            recent_files: Vec::new(),
            display_filter: DisplayFilter::default(),
            emulation_speed: 1.0,
            volume: default_volume(),
            muted: false,
            scaling_mode: ScalingMode::default(),
            picture_frame: PictureFrame::default(),
            panels: Panels::default(),
            side_panel: SidePanel::default(),
            library_folders: Vec::new(),
            reopen_machines: default_reopen_machines(),
            use_gpu: default_use_gpu(),
            inspector_beside: false,
            interface_size: default_interface_size(),
            square_pixels: false,
            fullscreen: false,
            fullscreen_with_gui: false,
            log_rate_limit: 60, // Default: 60 logs per second
            machine: BTreeMap::new(),
            local_network_projects: BTreeSet::new(),
            bridge_projects: BTreeSet::new(),
            local_network_checked: false,
            extra: HashMap::new(),
        }
    }
}

/// A project file as it is named in the list of permissions: the file itself,
/// whichever way leads to it
fn project_key(project: &Path) -> String {
    let path = fs::canonicalize(project).unwrap_or_else(|_| project.to_path_buf());
    path.to_string_lossy().into_owned()
}

impl Settings {
    /// The panel to begin with. A small window from an earlier version keeps its
    /// room for the picture, unless parts of the panel were open there.
    pub fn side_panel_at_start(&self) -> SidePanel {
        let was_open = self.panels != Panels::default() && self.panels.any();
        match self.side_panel {
            SidePanel::Unset if was_open || self.window_width >= 900 => SidePanel::Machine,
            SidePanel::Unset => SidePanel::Hidden,
            panel => panel,
        }
    }

    /// Whether the user has given the machine of the project the permission
    pub fn allows(&self, permission: Permission, project: &Path) -> bool {
        let projects = match permission {
            Permission::LocalNetwork => &self.local_network_projects,
            Permission::Bridge => &self.bridge_projects,
        };
        projects.contains(&project_key(project))
    }

    /// The user turned it on for the machine of the project.
    pub fn allow(&mut self, permission: Permission, project: &Path) {
        let projects = match permission {
            Permission::LocalNetwork => &mut self.local_network_projects,
            Permission::Bridge => &mut self.bridge_projects,
        };
        projects.insert(project_key(project));
    }

    /// config.json next to the saves
    pub fn config_path() -> PathBuf {
        storage::data_dir().join("config.json")
    }

    /// Load settings from config.json. Without a file they are the defaults. If the
    /// file cannot be used, it is kept as config.json.broken and the message says so.
    pub fn load() -> (Self, Option<String>) {
        let path = Self::config_path();
        // Older versions kept the file in the current directory.
        let old = storage::working_dir().join("config.json");
        let (mut settings, problem) = match Self::import(&path, &old) {
            Some(settings) => (settings, None),
            None => Self::load_from(&path),
        };
        settings.keep_earlier_local_network();
        (settings, problem)
    }

    /// Before the permission existed, a project reached the local network if
    /// it said so. The projects that the user had open here then keep that:
    /// they ran that way already. Done once.
    fn keep_earlier_local_network(&mut self) {
        if !std::mem::replace(&mut self.local_network_checked, true) {
            let recent = self.recent_files.clone();
            for file in recent.iter().filter(|file| file.ends_with(".hemu")) {
                self.allow(Permission::LocalNetwork, Path::new(file));
            }
        }
    }

    /// Settings of `old` if there is no file at `path` yet. The file at `old` may
    /// belong to another program, so it is left alone.
    fn import(path: &Path, old: &Path) -> Option<Self> {
        if path.exists() {
            return None;
        }
        let json: Value = serde_json::from_slice(&fs::read(old).ok()?).ok()?;
        json.get("input")?.get("player1")?;
        serde_json::from_value(json).ok()
    }

    fn load_from(path: &Path) -> (Self, Option<String>) {
        let problem = match fs::read(path) {
            Ok(contents) => match serde_json::from_slice(&contents) {
                Ok(settings) => return (settings, None),
                Err(e) => e.to_string(),
            },
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return (Self::default(), None),
            Err(e) => e.to_string(),
        };
        let kept = match storage::set_aside(path) {
            Ok(kept) => format!("The old file is {}", kept.display()),
            Err(e) => format!("The old file could not be kept: {e}"),
        };
        let message = format!("config.json cannot be read ({problem}). Using defaults. {kept}");
        (Self::default(), Some(message))
    }

    /// Save settings to config.json immediately
    pub fn save(&self) -> Result<(), Box<dyn std::error::Error>> {
        self.save_to(&Self::config_path())
    }

    fn save_to(&self, path: &Path) -> Result<(), Box<dyn std::error::Error>> {
        let contents = serde_json::to_string_pretty(self)?;
        storage::write_atomic(path, contents.as_bytes())?;
        Ok(())
    }

    /// Add a file to the recent files list
    pub fn add_recent_file(&mut self, file_path: String) {
        // Remove the file if it already exists (to move it to the front)
        self.recent_files.retain(|f| f != &file_path);

        // Add to the front
        self.recent_files.insert(0, file_path);

        self.recent_files.truncate(MAX_RECENT_FILES);
    }

    /// Get the list of recent files
    pub fn get_recent_files(&self) -> &[String] {
        &self.recent_files
    }

    /// Clear all recent files
    pub fn clear_recent_files(&mut self) {
        self.recent_files.clear();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::input::PadInput;

    #[test]
    fn earlier_projects_keep_the_local_network() {
        let mut settings = Settings {
            recent_files: vec!["/games/a.hemu".into(), "/games/b.nes".into()],
            ..Default::default()
        };
        settings.keep_earlier_local_network();
        assert!(settings.allows(Permission::LocalNetwork, Path::new("/games/a.hemu")));
        assert_eq!(settings.local_network_projects.len(), 1);
        // Only once: what is opened later has to be allowed by the user
        settings.recent_files.push("/games/c.hemu".into());
        settings.keep_earlier_local_network();
        assert!(!settings.allows(Permission::LocalNetwork, Path::new("/games/c.hemu")));
    }

    #[test]
    fn the_graphics_card_draws_unless_the_user_has_turned_it_off() {
        let load = |json| serde_json::from_str::<Settings>(json).unwrap();
        assert!(Settings::default().use_gpu);
        assert!(load("{}").use_gpu);
        assert!(!load(r#"{"use_gpu":false}"#).use_gpu);
        let off = Settings {
            use_gpu: false,
            ..Default::default()
        };
        assert!(!load(&serde_json::to_string(&off).unwrap()).use_gpu);
    }

    #[test]
    fn test_resolve_layers() {
        let mut cfg = InputConfig::default();
        let nes = cfg.resolve(Some("nes"), 0);
        assert_eq!(nes.keys[&VirtualButton::A], vec!["Z".to_string()]);
        assert_eq!(nes.pad[&VirtualButton::A], vec![PadInput::button("b")]);
        assert_eq!(nes.keys[&VirtualButton::Up], vec!["Up".to_string()]);

        // N64 built-in layout: arrows drive the analog stick, pad A = A
        let n64 = cfg.resolve(Some("n64"), 0);
        assert_eq!(n64.keys[&VirtualButton::StickUp], vec!["Up".to_string()]);
        assert_eq!(n64.keys[&VirtualButton::Up], vec!["T".to_string()]);
        assert_eq!(n64.pad[&VirtualButton::A], vec![PadInput::button("a")]);
        // Player 2 keeps its own keys, no N64 keyboard layer
        assert_eq!(
            cfg.resolve(Some("n64"), 1).keys[&VirtualButton::A],
            vec!["U".to_string()]
        );

        // User overrides: all systems, then per system wins
        cfg.bindings
            .overrides_mut(&BindingScope::AllSystems, 0)
            .keys
            .insert(VirtualButton::A, vec!["Space".to_string()]);
        cfg.bindings
            .overrides_mut(&BindingScope::System("n64".into()), 0)
            .pad
            .insert(VirtualButton::A, vec![PadInput::button("y")]);
        assert_eq!(
            cfg.resolve(Some("nes"), 0).keys[&VirtualButton::A],
            vec!["Space".to_string()]
        );
        assert_eq!(
            cfg.resolve(Some("n64"), 0).pad[&VirtualButton::A],
            vec![PadInput::button("y")]
        );
        assert_eq!(
            cfg.resolve(Some("nes"), 0).pad[&VirtualButton::A],
            vec![PadInput::button("b")]
        );

        cfg.bindings.reset(&BindingScope::System("n64".into()), 0);
        assert_eq!(
            cfg.resolve(Some("n64"), 0).pad[&VirtualButton::A],
            vec![PadInput::button("a")]
        );
    }

    #[test]
    fn test_old_config_with_profiles_still_loads() {
        let json = r#"{"input":{"player1":{"a":"Z","b":"X","select":"LeftShift","start":"Enter","up":"Up","down":"Down","left":"Left","right":"Right"},"profiles":[]}}"#;
        let s: Settings = serde_json::from_str(json).unwrap();
        assert!(s.input.bindings.gamepad_enabled);
        assert_eq!(s.input.bindings.deadzone, 0.25);
    }

    #[test]
    fn test_bindings_serialize_only_overrides() {
        let mut cfg = InputConfig::default();
        let json = serde_json::to_string(&cfg.bindings).unwrap();
        assert!(!json.contains("all"));
        cfg.bindings
            .overrides_mut(&BindingScope::System("snes".into()), 1)
            .keys
            .insert(VirtualButton::X, vec!["V".to_string()]);
        let back: InputBindings =
            serde_json::from_str(&serde_json::to_string(&cfg.bindings).unwrap()).unwrap();
        assert_eq!(back, cfg.bindings);
    }

    #[test]
    fn test_default_settings() {
        let settings = Settings::default();
        assert_eq!(settings.input.player1.a, "Z");
        assert_eq!(settings.input.player1.b, "X");
        // Verify x, y, l, r buttons are mapped by default
        assert_eq!(settings.input.player1.x, "A");
        assert_eq!(settings.input.player1.y, "S");
        assert_eq!(settings.input.player1.l, "Q");
        assert_eq!(settings.input.player1.r, "W");
        assert_eq!(settings.input.player2.a, "U");
        assert_eq!(settings.input.player2.b, "O");
        assert_eq!(settings.input.player2.x, "Y");
        assert_eq!(settings.input.player2.y, "H");
        assert_eq!(settings.input.player2.l, "T");
        assert_eq!(settings.input.player2.r, "R");
        assert_eq!(settings.input.host_modifier, "RightCtrl");
        assert_eq!(settings.window_width, 1100);
        assert_eq!(settings.window_height, 700);
    }

    #[test]
    fn test_settings_serialization() {
        let settings = Settings::default();
        let json = serde_json::to_string(&settings).expect("Failed to serialize");
        let deserialized: Settings = serde_json::from_str(&json).expect("Failed to deserialize");
        assert_eq!(deserialized.input.player1.a, settings.input.player1.a);
        assert_eq!(deserialized.input.player2.a, settings.input.player2.a);
        assert_eq!(deserialized.window_width, settings.window_width);
    }

    #[test]
    fn broken_config_is_kept() {
        let dir = storage::test_dir("config");
        let path = dir.join("config.json");
        assert!(Settings::load_from(&path).1.is_none());
        fs::write(&path, "{ broken").unwrap();
        assert!(Settings::load_from(&path).1.is_some());
        assert_eq!(
            fs::read(dir.join("config.json.broken")).unwrap(),
            b"{ broken"
        );
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn test_settings_save_load() {
        use std::fs;

        let test_dir = std::env::temp_dir().join("hemulator_test_settings");
        fs::create_dir_all(&test_dir).unwrap();

        // Override config path for testing
        let test_config = test_dir.join("test_config.json");

        let settings = Settings {
            window_width: 1024,
            window_height: 960,
            ..Default::default()
        };

        // Manually save to test path
        let contents = serde_json::to_string_pretty(&settings).unwrap();
        fs::write(&test_config, contents).unwrap();

        // Manually load from test path
        let loaded_contents = fs::read_to_string(&test_config).unwrap();
        let loaded: Settings = serde_json::from_str(&loaded_contents).unwrap();

        assert_eq!(loaded.window_width, 1024);
        assert_eq!(loaded.window_height, 960);

        // Clean up
        fs::remove_dir_all(&test_dir).unwrap();
    }

    #[test]
    fn test_multi_player_defaults() {
        let settings = Settings::default();

        // Player 1 uses default mappings
        assert_eq!(settings.input.player1.a, "Z");
        assert_eq!(settings.input.player1.up, "Up");

        // Player 2 has different default mappings
        assert_eq!(settings.input.player2.a, "U");
        assert_eq!(settings.input.player2.b, "O");
        assert_eq!(settings.input.player2.up, "I");
        assert_eq!(settings.input.player2.start, "P");

        // Players 3 and 4 are unmapped by default
        assert!(settings.input.player3.a.is_empty());
        assert!(settings.input.player4.a.is_empty());
        assert!(settings.input.player5.a.is_empty());
    }

    #[test]
    fn player_5_has_no_keys_in_older_files() {
        let mut json = serde_json::to_value(InputConfig::default()).unwrap();
        json.as_object_mut().unwrap().remove("player5").unwrap();
        let mut input: InputConfig = serde_json::from_value(json).unwrap();
        assert!(input.resolve(Some("pcengine"), 4).keys.is_empty());
        assert!(!input.resolve(Some("pcengine"), 4).pad.is_empty());
        input.player5.a = "F9".into();
        assert!(input.uses_key(Some("pcengine"), Key::F9));
    }
}

#[test]
fn test_settings_missing_fields_deserialize() {
    // Test the exact scenario from the bug report:
    // When config.json has been serialized but is missing some fields,
    // deserialization should use defaults for missing fields

    // Case 1: Missing window_width and window_height
    let json_missing_size = r#"{
  "input": {
    "player1": {
      "a": "Z",
      "b": "X",
      "select": "LeftShift",
      "start": "Enter",
      "up": "Up",
      "down": "Down",
      "left": "Left",
      "right": "Right"
    },
    "player2": {
      "a": "U",
      "b": "O",
      "select": "RightShift",
      "start": "P",
      "up": "I",
      "down": "K",
      "left": "J",
      "right": "L"
    },
    "player3": {
      "a": "",
      "b": "",
      "select": "",
      "start": "",
      "up": "",
      "down": "",
      "left": "",
      "right": ""
    },
    "player4": {
      "a": "",
      "b": "",
      "select": "",
      "start": "",
      "up": "",
      "down": "",
      "left": "",
      "right": ""
    },
    "host_modifier": "RightCtrl"
  },
  "video_backend": "software"
}"#;

    let result = serde_json::from_str::<Settings>(json_missing_size);
    match result {
        Ok(settings) => {
            assert_eq!(
                settings.window_width, 1100,
                "window_width should default to 1100"
            );
            assert_eq!(
                settings.window_height, 700,
                "window_height should default to 700"
            );
            println!("Test passed: Missing fields use defaults correctly");
        }
        Err(e) => {
            panic!(
                "Test FAILED: Could not deserialize JSON with missing window size fields: {}",
                e
            );
        }
    }
}

#[test]
fn test_settings_empty_json_deserialize() {
    // Edge case: Completely empty JSON should use all defaults
    let empty_json = "{}";

    let result = serde_json::from_str::<Settings>(empty_json);
    match result {
        Ok(settings) => {
            assert_eq!(
                settings.window_width, 1100,
                "window_width should default to 1100"
            );
            assert_eq!(
                settings.window_height, 700,
                "window_height should default to 700"
            );
            assert_eq!(
                settings.input.player1.a, "Z",
                "player1.a should default to 'Z'"
            );
            assert_eq!(
                settings.input.host_modifier, "RightCtrl",
                "host_modifier should default to 'RightCtrl'"
            );
            println!("Test passed: Empty JSON uses all defaults correctly");
        }
        Err(e) => {
            panic!("Test FAILED: Could not deserialize empty JSON: {}", e);
        }
    }
}

#[test]
fn settings_of_older_versions_are_imported_once() {
    let dir = storage::test_dir("import");
    let (path, old) = (dir.join("config.json"), dir.join("old.json"));
    assert!(Settings::import(&path, &old).is_none());

    // The config.json of some other program
    fs::write(&old, r#"{"input": "src"}"#).unwrap();
    assert!(Settings::import(&path, &old).is_none());

    let settings = Settings {
        window_width: 900,
        ..Default::default()
    };
    settings.save_to(&old).unwrap();
    assert_eq!(Settings::import(&path, &old).unwrap().window_width, 900);
    assert!(old.exists());

    Settings::default().save_to(&path).unwrap();
    assert!(Settings::import(&path, &old).is_none());
    fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn test_settings_roundtrip_with_saved_config() {
    use std::fs;

    // This simulates the real-world scenario from the bug report:
    // 1. App starts without config.json
    // 2. Settings::load() returns defaults
    // 3. settings.save() writes config.json
    // 4. App restarts and loads config.json

    let test_dir = std::env::temp_dir().join("hemulator_roundtrip_test");
    let _ = fs::remove_dir_all(&test_dir); // Clean up from previous runs
    fs::create_dir_all(&test_dir).unwrap();

    let path = test_dir.join("config.json");

    // Step 1: First launch - no config.json exists
    let settings1 = Settings::load_from(&path).0;
    assert_eq!(settings1.window_width, 1100);
    assert_eq!(settings1.window_height, 700);

    // Step 2: Save settings (creates config.json)
    settings1.save_to(&path).unwrap();

    // Verify config.json was created
    assert!(test_dir.join("config.json").exists());

    // Step 3: Second launch - load from config.json
    let settings2 = Settings::load_from(&path).0;
    assert_eq!(
        settings2.window_width, 1100,
        "Loaded window_width should match saved value"
    );
    assert_eq!(
        settings2.window_height, 700,
        "Loaded window_height should match saved value"
    );
    assert_eq!(settings2.input.player1.a, "Z");

    // Step 4: Simulate an old or partial config.json (manually edit it)
    let config_content = fs::read_to_string(test_dir.join("config.json")).unwrap();
    let mut json: serde_json::Value = serde_json::from_str(&config_content).unwrap();

    // Remove window_width and window_height to simulate old config
    if let serde_json::Value::Object(ref mut obj) = json {
        obj.remove("window_width");
        obj.remove("window_height");
    }

    // Write the modified config back
    fs::write(
        test_dir.join("config.json"),
        serde_json::to_string_pretty(&json).unwrap(),
    )
    .unwrap();

    // Step 5: Third launch - should still work with missing fields
    let settings3 = Settings::load_from(&path).0;
    assert_eq!(
        settings3.window_width, 1100,
        "Missing window_width should use default"
    );
    assert_eq!(
        settings3.window_height, 700,
        "Missing window_height should use default"
    );

    // Cleanup
    fs::remove_dir_all(&test_dir).unwrap();

    println!("Roundtrip test passed!");
}

#[test]
fn test_actual_problematic_config() {
    // Test the exact config.json from the bug report
    let problematic_json = r#"{
  "input": {
    "player1": {
      "a": "Z",
      "b": "X",
      "x": "",
      "y": "",
      "l": "",
      "r": "",
      "select": "LeftShift",
      "start": "Enter",
      "up": "Up",
      "down": "Down",
      "left": "Left",
      "right": "Right"
    },
    "player2": {
      "a": "U",
      "b": "O",
      "x": "",
      "y": "",
      "l": "",
      "r": "",
      "select": "RightShift",
      "start": "P",
      "up": "I",
      "down": "K",
      "left": "J",
      "right": "L"
    },
    "player3": {
      "a": "",
      "b": "",
      "x": "",
      "y": "",
      "l": "",
      "r": "",
      "select": "",
      "start": "",
      "up": "",
      "down": "",
      "left": "",
      "right": ""
    },
    "player4": {
      "a": "",
      "b": "",
      "x": "",
      "y": "",
      "l": "",
      "r": "",
      "select": "",
      "start": "",
      "up": "",
      "down": "",
      "left": "",
      "right": ""
    },
    "host_modifier": "RightCtrl"
  },
  "window_width": 640,
  "window_height": 480,
  "display_filter": "None",
  "video_backend": "software"
}"#;

    println!("Testing problematic config JSON...");
    let result = serde_json::from_str::<Settings>(problematic_json);
    match result {
        Ok(settings) => {
            println!("Successfully deserialized!");
            println!("window_width: {}", settings.window_width);
            println!("window_height: {}", settings.window_height);
            println!("display_filter: {:?}", settings.display_filter);
            println!("player1.a: {}", settings.input.player1.a);
            println!("player1.x: '{}'", settings.input.player1.x);
        }
        Err(e) => {
            panic!("FAILED to deserialize: {}", e);
        }
    }
}

#[test]
fn test_emulation_speed_default_issue() {
    // The REAL bug: emulation_speed has #[serde(default)] which uses f64::default() = 0.0
    // When it's 0.0, the emulator is paused, causing a black screen!

    let problematic_json = r#"{
  "input": {
    "player1": {
      "a": "Z",
      "b": "X",
      "select": "LeftShift",
      "start": "Enter",
      "up": "Up",
      "down": "Down",
      "left": "Left",
      "right": "Right"
    },
    "player2": {
      "a": "U",
      "b": "O",
      "select": "RightShift",
      "start": "P",
      "up": "I",
      "down": "K",
      "left": "J",
      "right": "L"
    },
    "player3": { "a": "", "b": "", "select": "", "start": "", "up": "", "down": "", "left": "", "right": "" },
    "player4": { "a": "", "b": "", "select": "", "start": "", "up": "", "down": "", "left": "", "right": "" },
    "host_modifier": "RightCtrl"
  },
  "window_width": 640,
  "window_height": 480,
  "display_filter": "None",
  "video_backend": "software"
}"#;

    let result = serde_json::from_str::<Settings>(problematic_json);
    match result {
        Ok(settings) => {
            println!("Deserialized successfully");
            println!("emulation_speed: {}", settings.emulation_speed);

            // This is the bug! emulation_speed defaults to 0.0 instead of 1.0
            // When it's 0.0, the emulator is paused!
            if settings.emulation_speed == 0.0 {
                panic!("BUG FOUND! emulation_speed is 0.0 (paused) instead of 1.0 (normal speed). This causes a black screen!");
            }
        }
        Err(e) => {
            panic!("Failed to deserialize: {}", e);
        }
    }
}

#[test]
fn test_scaling_mode_names() {
    assert_eq!(ScalingMode::Original.name(), "Original");
    assert_eq!(ScalingMode::Fit.name(), "Fit");
    assert_eq!(ScalingMode::Stretch.name(), "Stretch");
}

#[test]
fn test_scaling_mode_default() {
    assert_eq!(ScalingMode::default(), ScalingMode::Fit);
}

#[test]
fn test_scaling_mode_serialization() {
    // Test that scaling modes can be serialized/deserialized
    let modes = vec![
        ScalingMode::Original,
        ScalingMode::Fit,
        ScalingMode::Stretch,
    ];

    for mode in modes {
        let json = serde_json::to_string(&mode).expect("Failed to serialize");
        let deserialized: ScalingMode = serde_json::from_str(&json).expect("Failed to deserialize");
        assert_eq!(mode, deserialized);
    }
}

#[test]
fn test_settings_with_scaling_mode() {
    let mut settings = Settings::default();
    assert_eq!(settings.scaling_mode, ScalingMode::Fit);

    settings.scaling_mode = ScalingMode::Original;
    assert_eq!(settings.scaling_mode, ScalingMode::Original);

    settings.scaling_mode = ScalingMode::Stretch;
    assert_eq!(settings.scaling_mode, ScalingMode::Stretch);
}

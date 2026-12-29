//! The tabs with machines: what the window knows about each of them

use super::tabs::MountInfo;
use super::theme::icons;
use crate::screen::Screen;

/// Stays the same as long as the tab is open
pub type MachineId = u32;

/// A machine in a tab of its own, or an empty tab, which shows the library
#[derive(Default)]
pub struct MachineView {
    pub id: MachineId,
    pub screen: Screen,
    /// There is a machine
    pub loaded: bool,
    pub system_name: String,
    /// Name of the game or project
    pub title: String,
    pub mounts: Vec<MountInfo>,
    /// It is a computer, which goes on by itself. A console waits for the player.
    pub is_computer: bool,
    /// What the user has chosen for this machine
    pub runs_hidden: Option<bool>,
    /// Drawn in the last picture of the window
    pub visible: bool,
    pub inspector: InspectorState,
}

/// What the user has set in the inspector for one machine
#[derive(Default)]
pub struct InspectorState {
    pub trace_active: bool,
    pub trace_filename: Option<String>,
    pub memory_address: u32,
    pub muted_gb_channels: [bool; 4],
}

/// Longest title of a tab, in characters
const MAX_TITLE: usize = 28;

impl MachineView {
    pub fn new(id: MachineId) -> Self {
        Self {
            id,
            ..Default::default()
        }
    }

    /// Whether it goes on when its tab is not shown
    pub fn runs_hidden(&self) -> bool {
        self.runs_hidden.unwrap_or(self.is_computer)
    }

    /// Title of the tab
    pub fn tab_title(&self) -> String {
        if !self.loaded {
            return format!("{}  Library", icons::BOOKS);
        }
        let icon = match self.system_name.as_str() {
            "PC" => icons::DESKTOP,
            _ => icons::GAME_CONTROLLER,
        };
        let mut title: String = self.name().chars().take(MAX_TITLE).collect();
        if title.len() < self.name().len() {
            title.push('…');
        }
        format!("{icon}  {title}")
    }

    /// Name for messages
    pub fn name(&self) -> &str {
        if self.title.is_empty() {
            &self.system_name
        } else {
            &self.title
        }
    }

    /// The machine has nothing to run without a game
    pub fn needs_cartridge(&self) -> bool {
        self.loaded
            && self.mounts.iter().any(|mount| {
                let id = mount.id.to_lowercase();
                let is_game = id.contains("cartridge") || id.contains("rom");
                mount.required && mount.mounted_file.is_none() && is_game
            })
    }
}

//! Top menu bar

use crate::display_filter::DisplayFilter;
use crate::shortcuts::{self, Command};
use egui::containers::menu::{MenuConfig, SubMenuButton};
use egui::{PopupCloseBehavior, Ui};

/// Actions that can be triggered from the menu
#[derive(Debug, Clone, PartialEq)]
pub enum MenuAction {
    // File menu
    NewProjectSystem(String), // String is the system name (e.g., "NES", "Game Boy", "PC")
    NewProjectAutoDetect,     // Auto-detect system from ROM file
    OpenRecentFile(String),   // Path to recent file
    ClearRecentFiles,
    OpenProject,
    SaveProject,
    Exit,

    // Emulation menu
    Reset,
    Pause,
    Resume,
    Step,
    SaveState(u8), // Slot 1-5
    LoadState(u8), // Slot 1-5
    /// Volume in percent, and whether the user is done with the slider
    SetVolume(u8, bool),
    ToggleMute,
    SetSpeed(i32),  // Speed percentage (25, 50, 100, 200, 400)
    EjectCartridge, // Eject cartridge/ROM when single mount point

    // View menu
    Screenshot,
    ScalingOriginal,
    ScalingFit,
    ScalingStretch,
    Fullscreen,
    FullscreenWithGui,
    ShowInspector,                   // Toggle Inspector dock visibility
    SetDisplayFilter(DisplayFilter), // Set display filter
    ToggleSquarePixels,
    ToggleMetrics,            // Toggle Metrics section visibility
    ToggleMachine,            // Toggle Machine (hardware configuration) section
    ToggleControllerSettings, // Toggle Controller Settings section visibility
    ToggleMountPoints,        // Toggle Mount Points section visibility
    ConfigureInput,           // Open the input (keyboard/gamepad) configuration dialog

    // Help menu
    ShowHelp,
    OpenDataFolder,
    About,
}

/// Systems of the New Project menu: name and description
const SYSTEMS: [(&str, &str); 19] = [
    ("NES", "Nintendo Entertainment System"),
    ("Game Boy", "Game Boy / Game Boy Color"),
    ("GBA", "Game Boy Advance"),
    ("Atari 2600", "Atari 2600"),
    ("Atari 5200", "Atari 5200 SuperSystem"),
    ("Atari 7800", "Atari 7800 ProSystem"),
    ("SMS", "Sega Master System"),
    ("Game Gear", "Sega Game Gear"),
    ("Mega Drive", "Sega Mega Drive / Genesis"),
    ("C64", "Commodore 64"),
    ("ColecoVision", "ColecoVision"),
    ("SG-1000", "Sega SG-1000"),
    ("SC-3000", "Sega SC-3000 home computer"),
    ("CHIP-8", "CHIP-8 / Super-CHIP / XO-CHIP"),
    (
        "Game & Watch",
        "Nintendo Game & Watch and other LCD handhelds (Sharp SM5xx)",
    ),
    ("SNES", "Super Nintendo Entertainment System"),
    ("N64", "Nintendo 64"),
    ("PS1", "Sony PlayStation"),
    ("PC", "IBM PC/XT Compatible"),
];

/// Speed in percent while the key for it is held
pub const FAST_FORWARD_SPEED: i32 = 400;

pub struct MenuBar {
    pub pending_action: Option<MenuAction>,
    pub recent_files: Vec<String>, // List of recent files to display
    pub system_loaded: bool,       // Whether a system is currently loaded
    pub rom_loaded: bool,          // Whether a ROM is mounted
    pub current_speed: i32,        // Current emulation speed percentage
    pub volume: u8,                // In percent
    pub muted: bool,
    pub current_filter: DisplayFilter, // Current display filter
    pub square_pixels: bool,
    pub metrics_visible: bool,     // Metrics section visibility
    pub machine_visible: bool,     // Machine configuration section visibility
    pub controller_visible: bool,  // Controller section visibility
    pub mounts_visible: bool,      // Mount points section visibility
    pub single_mount_system: bool, // Whether system has only one mount point
    /// Name of the key that has to be held for shortcuts, on systems with a keyboard
    pub shortcut_host_key: Option<String>,
}

impl MenuBar {
    pub fn new() -> Self {
        Self {
            pending_action: None,
            recent_files: Vec::new(),
            system_loaded: false,
            rom_loaded: false,
            current_speed: 100,
            volume: 100,
            muted: false,
            current_filter: DisplayFilter::None,
            square_pixels: false,
            metrics_visible: false,
            machine_visible: false,
            controller_visible: false,
            mounts_visible: false,
            single_mount_system: false,
            shortcut_host_key: None,
        }
    }

    /// Update the recent files list
    pub fn set_recent_files(&mut self, files: Vec<String>) {
        self.recent_files = files;
    }

    /// Update whether a system is loaded
    pub fn set_system_loaded(&mut self, loaded: bool) {
        self.system_loaded = loaded;
    }

    /// Update whether a ROM is mounted
    pub fn set_rom_loaded(&mut self, loaded: bool) {
        self.rom_loaded = loaded;
    }

    /// Update single mount system state
    pub fn set_single_mount_system(&mut self, single: bool) {
        self.single_mount_system = single;
    }

    /// Menu entry that shows the shortcut of its command
    fn item(&self, text: impl Into<String>, command: Command) -> egui::Button<'static> {
        let shortcut = shortcuts::label(command, self.shortcut_host_key.as_deref());
        egui::Button::new(text.into()).shortcut_text(shortcut)
    }

    /// Do what the menu entry of `command` does, if it is enabled
    pub fn run(&mut self, command: Command) {
        let enabled = match command {
            Command::SaveState(_) | Command::LoadState(_) => self.rom_loaded,
            Command::SaveProject | Command::Reset | Command::PauseResume | Command::Screenshot => {
                self.system_loaded
            }
            Command::OpenGame
            | Command::OpenProject
            | Command::Help
            | Command::NextFilter
            | Command::Mute => true,
        };
        if !enabled {
            return;
        }
        self.pending_action = Some(match command {
            Command::OpenGame => MenuAction::NewProjectAutoDetect,
            Command::OpenProject => MenuAction::OpenProject,
            Command::SaveProject => MenuAction::SaveProject,
            Command::Reset => MenuAction::Reset,
            Command::PauseResume if self.current_speed == 0 => MenuAction::Resume,
            Command::PauseResume => MenuAction::Pause,
            Command::Mute => MenuAction::ToggleMute,
            Command::SaveState(slot) => MenuAction::SaveState(slot),
            Command::LoadState(slot) => MenuAction::LoadState(slot),
            Command::Help => MenuAction::ShowHelp,
            Command::Screenshot => MenuAction::Screenshot,
            Command::NextFilter => MenuAction::SetDisplayFilter(self.current_filter.next()),
        });
    }

    pub fn ui(&mut self, ui: &mut Ui) {
        ui.horizontal(|ui| {
            // File menu
            ui.menu_button("File", |ui| {
                // New Project submenu with system choices
                ui.menu_button("New Project", |ui| {
                    ui.set_max_width(230.0); // the columns below fill what they get
                    ui.label(
                        egui::RichText::new("Select System Type")
                            .strong()
                            .size(14.0),
                    );
                    ui.separator();

                    // Auto-detect from ROM option
                    if ui
                        .add(self.item("Auto Detect from ROM...", Command::OpenGame))
                        .on_hover_text("Load a ROM and automatically detect the system type")
                        .clicked()
                    {
                        self.pending_action = Some(MenuAction::NewProjectAutoDetect);
                        ui.close();
                    }

                    ui.separator();

                    // Two columns, so that the list fits in a small window
                    ui.columns_const(|columns: &mut [Ui; 2]| {
                        for (i, (name, description)) in SYSTEMS.iter().enumerate() {
                            let ui = &mut columns[i * 2 / SYSTEMS.len()];
                            if ui.button(*name).on_hover_text(*description).clicked() {
                                self.pending_action =
                                    Some(MenuAction::NewProjectSystem(name.to_string()));
                                ui.close();
                            }
                        }
                    });
                });

                ui.separator();

                // Recent Files submenu
                ui.menu_button("Recent Files", |ui| {
                    if self.recent_files.is_empty() {
                        ui.label(egui::RichText::new("No recent files").weak());
                    } else {
                        for file_path in &self.recent_files.clone() {
                            // Extract filename from path
                            let display_name = std::path::Path::new(file_path)
                                .file_name()
                                .and_then(|n| n.to_str())
                                .unwrap_or(file_path);

                            if ui.button(display_name).on_hover_text(file_path).clicked() {
                                self.pending_action =
                                    Some(MenuAction::OpenRecentFile(file_path.clone()));
                                ui.close();
                            }
                        }
                        ui.separator();
                        if ui
                            .button("Clear Recent Files")
                            .on_hover_text("Remove all recent files from the list")
                            .clicked()
                        {
                            self.pending_action = Some(MenuAction::ClearRecentFiles);
                            ui.close();
                        }
                    }
                });

                ui.separator();
                if ui
                    .add(self.item("Open Project...", Command::OpenProject))
                    .on_hover_text("Load a saved .hemu project file")
                    .clicked()
                {
                    self.pending_action = Some(MenuAction::OpenProject);
                    ui.close();
                }

                ui.add_enabled_ui(self.system_loaded, |ui| {
                    if ui
                        .add(self.item("Save Project...", Command::SaveProject))
                        .on_hover_text(if self.system_loaded {
                            "Save current system configuration to a .hemu project file"
                        } else {
                            "No system loaded - create a system first"
                        })
                        .clicked()
                    {
                        self.pending_action = Some(MenuAction::SaveProject);
                        ui.close();
                    }
                });

                ui.separator();
                if ui
                    .button("Exit")
                    .on_hover_text("Quit the emulator")
                    .clicked()
                {
                    self.pending_action = Some(MenuAction::Exit);
                    ui.close();
                }
            });

            // Emulation menu - only enabled when a system is loaded
            ui.add_enabled_ui(self.system_loaded, |ui| {
                ui.menu_button("Emulation", |ui| {
                    if ui
                        .add(self.item("🔄 Reset", Command::Reset))
                        .on_hover_text("Reset the emulated system")
                        .clicked()
                    {
                        self.pending_action = Some(MenuAction::Reset);
                        ui.close();
                    }
                    if ui
                        .add(self.item("⏸️ Pause", Command::PauseResume))
                        .on_hover_text("Pause emulation")
                        .clicked()
                    {
                        self.pending_action = Some(MenuAction::Pause);
                        ui.close();
                    }
                    if ui
                        .add(self.item("▶️ Resume", Command::PauseResume))
                        .on_hover_text("Resume emulation")
                        .clicked()
                    {
                        self.pending_action = Some(MenuAction::Resume);
                        ui.close();
                    }
                    if ui
                        .button("⏭️ Step")
                        .on_hover_text("Step one instruction (when paused)")
                        .clicked()
                    {
                        self.pending_action = Some(MenuAction::Step);
                        ui.close();
                    }

                    ui.separator();

                    // Eject cartridge - only shown if single mount system and ROM loaded
                    ui.add_enabled_ui(self.rom_loaded && self.single_mount_system, |ui| {
                        if ui
                            .button("Eject Cartridge")
                            .on_hover_text("Eject the current cartridge/ROM")
                            .clicked()
                        {
                            self.pending_action = Some(MenuAction::EjectCartridge);
                            ui.close();
                        }
                    });

                    ui.separator();

                    // Speed submenu
                    ui.menu_button(format!("Speed ({}%)", self.current_speed), |ui| {
                        for speed in [25, 50, 100, 200, 400] {
                            let label = if speed == self.current_speed {
                                format!("> {}%", speed)
                            } else {
                                format!("  {}%", speed)
                            };
                            if ui.button(label).clicked() {
                                self.pending_action = Some(MenuAction::SetSpeed(speed));
                                ui.close();
                            }
                        }
                        ui.separator();
                        let modifier = self.shortcut_host_key.as_deref();
                        let modifier = modifier.map(|key| format!("{key}+")).unwrap_or_default();
                        ui.label(format!("Hold {modifier}Tab for {FAST_FORWARD_SPEED}%"));
                    });

                    ui.separator();

                    // The menu stays open while the slider is used
                    let config =
                        MenuConfig::new().close_behavior(PopupCloseBehavior::CloseOnClickOutside);
                    let title = if self.muted {
                        "Sound (muted)".to_string()
                    } else {
                        format!("Sound ({}%)", self.volume)
                    };
                    SubMenuButton::new(title).config(config).ui(ui, |ui| {
                        let mut volume = self.volume;
                        let slider = egui::Slider::new(&mut volume, 0..=100).suffix("%");
                        let response = ui.add(slider);
                        if response.changed() || response.drag_stopped() {
                            let done = !response.dragged();
                            self.pending_action = Some(MenuAction::SetVolume(volume, done));
                        }
                        let mute = self.item("Mute", Command::Mute).selected(self.muted);
                        if ui.add(mute).clicked() {
                            self.pending_action = Some(MenuAction::ToggleMute);
                        }
                    });

                    ui.separator();

                    // Save submenu - only enabled if ROM loaded
                    ui.add_enabled_ui(self.rom_loaded, |ui| {
                        ui.menu_button("Save State", |ui| {
                            for slot in 1..=5 {
                                if ui
                                    .add(
                                        self.item(format!("Slot {slot}"), Command::SaveState(slot)),
                                    )
                                    .clicked()
                                {
                                    self.pending_action = Some(MenuAction::SaveState(slot));
                                    ui.close();
                                }
                            }
                        });
                    });

                    // Load submenu - only enabled if ROM loaded
                    ui.add_enabled_ui(self.rom_loaded, |ui| {
                        ui.menu_button("Load State", |ui| {
                            for slot in 1..=5 {
                                if ui
                                    .add(
                                        self.item(format!("Slot {slot}"), Command::LoadState(slot)),
                                    )
                                    .clicked()
                                {
                                    self.pending_action = Some(MenuAction::LoadState(slot));
                                    ui.close();
                                }
                            }
                        });
                    });
                });
            });

            // View menu - Screenshot only enabled when system is loaded, others always available
            ui.menu_button("View", |ui| {
                ui.menu_button("Scaling", |ui| {
                    if ui
                        .button("Original")
                        .on_hover_text("1:1 pixel mapping, no scaling")
                        .clicked()
                    {
                        self.pending_action = Some(MenuAction::ScalingOriginal);
                        ui.close();
                    }
                    if ui
                        .button("Fit")
                        .on_hover_text("Scale to fit window, maintain aspect ratio")
                        .clicked()
                    {
                        self.pending_action = Some(MenuAction::ScalingFit);
                        ui.close();
                    }
                    if ui
                        .button("Stretch")
                        .on_hover_text("Stretch to fill window, ignore aspect ratio")
                        .clicked()
                    {
                        self.pending_action = Some(MenuAction::ScalingStretch);
                        ui.close();
                    }
                    ui.separator();
                    let mut square_pixels = self.square_pixels;
                    if ui
                        .checkbox(&mut square_pixels, "Square Pixels")
                        .on_hover_text("Fit without the pixel shape of the original TV or monitor")
                        .clicked()
                    {
                        self.pending_action = Some(MenuAction::ToggleSquarePixels);
                        ui.close();
                    }
                });

                // Display filters submenu
                ui.menu_button(format!("Filters ({})", self.current_filter.name()), |ui| {
                    for filter in DisplayFilter::ALL {
                        let label = if self.current_filter == filter {
                            format!("> {}", filter.name())
                        } else {
                            format!("  {}", filter.name())
                        };
                        if ui
                            .button(label)
                            .on_hover_text(filter.description())
                            .clicked()
                        {
                            self.pending_action = Some(MenuAction::SetDisplayFilter(filter));
                            ui.close();
                        }
                    }
                    ui.separator();
                    if ui
                        .add(self.item("Next Filter", Command::NextFilter))
                        .clicked()
                    {
                        self.run(Command::NextFilter);
                        ui.close();
                    }
                });

                ui.separator();

                if ui
                    .button("Fullscreen")
                    .on_hover_text(
                        "Only the picture. Move the mouse to the top of the screen for the menus.",
                    )
                    .clicked()
                {
                    self.pending_action = Some(MenuAction::Fullscreen);
                    ui.close();
                }
                if ui
                    .button("Fullscreen with GUI")
                    .on_hover_text("Fullscreen with menus and panels")
                    .clicked()
                {
                    self.pending_action = Some(MenuAction::FullscreenWithGui);
                    ui.close();
                }

                ui.separator();

                if ui
                    .button("Inspector")
                    .on_hover_text("Toggle Inspector panel (Debug, Log, Tiles)")
                    .clicked()
                {
                    self.pending_action = Some(MenuAction::ShowInspector);
                    ui.close();
                }

                ui.separator();

                // Property pane section toggles
                ui.label(egui::RichText::new("Property Panels").strong());

                let metrics_label = if self.metrics_visible {
                    "☑ Metrics"
                } else {
                    "☐ Metrics"
                };
                if ui
                    .button(metrics_label)
                    .on_hover_text("Toggle Metrics panel")
                    .clicked()
                {
                    self.pending_action = Some(MenuAction::ToggleMetrics);
                    ui.close();
                }

                let machine_label = if self.machine_visible {
                    "☑ Machine"
                } else {
                    "☐ Machine"
                };
                if ui
                    .button(machine_label)
                    .on_hover_text("Toggle Machine panel (CPU, memory)")
                    .clicked()
                {
                    self.pending_action = Some(MenuAction::ToggleMachine);
                    ui.close();
                }

                let controller_label = if self.controller_visible {
                    "☑ Controller Settings"
                } else {
                    "☐ Controller Settings"
                };
                if ui
                    .button(controller_label)
                    .on_hover_text("Toggle Controller Settings panel")
                    .clicked()
                {
                    self.pending_action = Some(MenuAction::ToggleControllerSettings);
                    ui.close();
                }

                if ui
                    .button("🎮 Input Configuration...")
                    .on_hover_text("Map keyboard keys and gamepad buttons (Xbox, PlayStation, ...)")
                    .clicked()
                {
                    self.pending_action = Some(MenuAction::ConfigureInput);
                    ui.close();
                }

                let mounts_label = if self.mounts_visible {
                    "☑ Mount Points"
                } else {
                    "☐ Mount Points"
                };
                if ui
                    .button(mounts_label)
                    .on_hover_text("Toggle Mount Points panel")
                    .clicked()
                {
                    self.pending_action = Some(MenuAction::ToggleMountPoints);
                    ui.close();
                }

                ui.separator();

                // Screenshot only enabled when system is loaded
                ui.add_enabled_ui(self.system_loaded, |ui| {
                    if ui
                        .add(self.item("Screenshot", Command::Screenshot))
                        .on_hover_text(if self.system_loaded {
                            "Save a screenshot of the current frame"
                        } else {
                            "No system loaded - nothing to capture"
                        })
                        .clicked()
                    {
                        self.pending_action = Some(MenuAction::Screenshot);
                        ui.close();
                    }
                });
            });

            // Help menu
            ui.menu_button("Help", |ui| {
                if ui
                    .add(self.item("User Manual (browser)", Command::Help))
                    .on_hover_text("View keyboard controls and usage instructions")
                    .clicked()
                {
                    self.pending_action = Some(MenuAction::ShowHelp);
                    ui.close();
                }
                if ui
                    .button("Open Data Folder")
                    .on_hover_text("The folder with settings, saved games and screenshots")
                    .clicked()
                {
                    self.pending_action = Some(MenuAction::OpenDataFolder);
                    ui.close();
                }
                ui.separator();
                if ui
                    .button("About")
                    .on_hover_text("About Hemulator")
                    .clicked()
                {
                    self.pending_action = Some(MenuAction::About);
                    ui.close();
                }
            });
        });
    }

    /// Get and clear any pending action
    pub fn take_action(&mut self) -> Option<MenuAction> {
        self.pending_action.take()
    }
}

impl Default for MenuBar {
    fn default() -> Self {
        Self::new()
    }
}

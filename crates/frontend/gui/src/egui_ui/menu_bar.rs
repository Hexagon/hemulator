//! Top menu bar

use super::command_palette::{self, Item};
use super::theme::icons;
use crate::commands::{Command, Needs, COMMANDS};
use crate::display_filter::DisplayFilter;
use crate::rom_detect::SystemType;
use crate::settings::{Panels, PictureFrame, ScalingMode, SidePanel};
use crate::shortcuts;
use egui::containers::menu::{MenuConfig, SubMenuButton};
use egui::{PopupCloseBehavior, Ui};

/// Recent files in the menu
const MENU_FILES: usize = 10;

/// Speeds to choose from, in percent
const SPEEDS: [i32; 5] = [25, 50, 100, 200, 400];

/// Speed in percent while the key for it is held
pub const FAST_FORWARD_SPEED: i32 = 400;

/// Menu entry with a mark if it is on
fn choice(ui: &mut Ui, on: bool, text: &str) -> egui::Response {
    let mark = if on { icons::CHECK } else { "" };
    let mark = egui::RichText::new(mark).size(14.0);
    let mark = egui::Label::new(mark).selectable(false);
    let response = ui.horizontal(|ui| {
        ui.add_sized([16.0, 14.0], mark);
        ui.button(text)
    });
    response.inner
}

pub struct MenuBar {
    pub pending_action: Option<Command>,
    pub recent_files: Vec<String>, // List of recent files to display
    pub system_loaded: bool,       // Whether a system is currently loaded
    /// Whether the active machine is a PC
    pub is_pc: bool,
    pub rom_loaded: bool,   // Whether a ROM is mounted
    pub current_speed: i32, // Current emulation speed percentage
    pub volume: u8,         // In percent
    pub muted: bool,
    pub current_filter: DisplayFilter, // Current display filter
    pub square_pixels: bool,
    pub picture_frame: PictureFrame,
    pub panels: Panels,
    /// The one that is shown
    pub side_panel: SidePanel,
    /// The user wants a panel beside the machines
    pub has_side_panel: bool,
    pub single_mount_system: bool, // Whether system has only one mount point
    /// Hash of the game that the save slots belong to
    pub save_slots_of: Option<String>,
    /// The machines are opened again at the next start
    pub reopen_machines: bool,
    /// Emulated 3D cards draw with the graphics card of this computer
    pub use_gpu: bool,
    pub inspector_beside: bool,
    /// In percent
    pub interface_size: u16,
    /// When each slot was saved, or `None` for a system without save states
    pub save_slots: Option<Vec<Option<String>>>,
    /// Name of the key that has to be held for shortcuts, on systems with a keyboard
    pub shortcut_host_key: Option<String>,
}

impl MenuBar {
    pub fn new() -> Self {
        Self {
            pending_action: None,
            recent_files: Vec::new(),
            system_loaded: false,
            is_pc: false,
            rom_loaded: false,
            current_speed: 100,
            volume: 100,
            muted: false,
            current_filter: DisplayFilter::None,
            square_pixels: false,
            picture_frame: PictureFrame::None,
            panels: Panels::default(),
            side_panel: SidePanel::default(),
            has_side_panel: false,
            single_mount_system: false,
            save_slots_of: None,
            reopen_machines: true,
            use_gpu: false,
            inspector_beside: false,
            interface_size: 100,
            save_slots: None,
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

    /// Whether `command` can be used now
    fn enabled(&self, command: &Command) -> bool {
        match command.needs() {
            Needs::Nothing => true,
            Needs::Machine => self.system_loaded,
            Needs::Pc => self.system_loaded && self.is_pc,
            Needs::SaveStates => self.save_slots.is_some(),
            Needs::Cartridge => self.rom_loaded && self.single_mount_system,
        }
    }

    /// Menu entry that shows the shortcut of its command
    fn item(&self, text: impl Into<String>, command: &Command) -> egui::Button<'static> {
        let shortcut = shortcuts::label(command, self.shortcut_host_key.as_deref());
        egui::Button::new(text.into()).shortcut_text(shortcut)
    }

    /// Menu entry of a command that needs no choice, with its name from the list
    fn entry(&mut self, ui: &mut Ui, command: Command) {
        let title = command.entry().map_or("", |entry| entry.title);
        self.entry_named(ui, title, command);
    }

    /// [`Self::entry`] with another name
    fn entry_named(&mut self, ui: &mut Ui, title: &str, command: Command) {
        let description = command.entry().map_or("", |entry| entry.description);
        let item = self.item(title, &command);
        let response = ui.add_enabled(self.enabled(&command), item);
        if response.on_hover_text(description).clicked() {
            self.run(command);
            ui.close();
        }
    }

    /// A submenu with the save slots and their times. Empty slots can only be
    /// chosen for saving.
    fn save_state_menu(
        &mut self,
        ui: &mut Ui,
        title: &str,
        command: fn(u8) -> Command,
        saves: bool,
    ) {
        let slots = self.save_slots.clone().unwrap_or_default();
        ui.add_enabled_ui(self.save_slots.is_some(), |ui| {
            ui.menu_button(title, |ui| {
                for (slot, time) in (1..).zip(&slots) {
                    let time_text = time.as_deref().unwrap_or("empty");
                    let item = self.item(format!("Slot {slot}: {time_text}"), &command(slot));
                    if ui.add_enabled(saves || time.is_some(), item).clicked() {
                        self.run(command(slot));
                        ui.close();
                    }
                }
            });
        });
    }

    /// Everything that can be picked in the command palette now
    pub fn palette_items(&self) -> Vec<Item> {
        let mut items = Vec::new();
        let mut add = |title: String, description: &str, command: Command| {
            if self.enabled(&command) {
                items.push(Item {
                    title,
                    description: description.into(),
                    shortcut: shortcuts::label(&command, self.shortcut_host_key.as_deref()),
                    command,
                });
            }
        };
        for entry in &COMMANDS {
            // Two of them are there already
            if !matches!(
                entry.command,
                Command::CommandPalette | Command::PauseResume
            ) {
                let command = entry.command.clone();
                add(entry.title.into(), entry.description, command);
            }
        }
        for (slot, time) in (1..).zip(self.save_slots.iter().flatten()) {
            let title = format!("Save State: Slot {slot}");
            let text = time.as_deref().unwrap_or("empty");
            add(title, text, Command::SaveState(slot));
            if time.is_some() {
                let title = format!("Load State: Slot {slot}, {text}");
                add(title, "", Command::LoadState(slot));
            }
        }
        for path in &self.recent_files {
            let name = std::path::Path::new(path).file_name();
            let name = name.map_or(path.into(), |name| name.to_string_lossy());
            let command = Command::OpenRecentFile(path.clone());
            add(format!("Open Recent: {name}"), path, command);
        }
        for system in SystemType::ALL {
            let name = system.name();
            let command = Command::NewSystem(name.to_string());
            add(
                format!("New Project: {name}"),
                system.description(),
                command,
            );
        }
        for filter in DisplayFilter::ALL {
            let title = format!("Filter: {}", filter.name());
            let command = Command::SetDisplayFilter(filter);
            add(title, filter.description(), command);
        }
        for mode in [
            ScalingMode::Original,
            ScalingMode::Fit,
            ScalingMode::Stretch,
        ] {
            let title = format!("Scaling: {}", mode.name());
            add(title, "", Command::SetScaling(mode));
        }
        for frame in PictureFrame::ALL {
            let title = format!("Frame around the picture: {}", frame.name());
            add(title, "", Command::SetPictureFrame(frame));
        }
        for speed in SPEEDS {
            add(format!("Speed: {speed}%"), "", Command::SetSpeed(speed));
        }
        items
    }

    /// Have the main loop carry out `command`, if it can be used now
    pub fn run(&mut self, command: Command) {
        if self.enabled(&command) {
            self.pending_action = Some(command);
        }
    }

    pub fn ui(&mut self, ui: &mut Ui) {
        egui::MenuBar::new().ui(ui, |ui| {
            ui.style_mut().spacing.button_padding = egui::vec2(6.0, 2.0);
            ui.add(
                egui::Image::new(egui::include_image!("../../../../../assets/icon_32.png"))
                    .fit_to_exact_size(egui::vec2(18.0, 18.0)),
            );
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
                    self.entry_named(ui, "Auto Detect from ROM...", Command::OpenGame);

                    ui.separator();

                    // Two columns, so that the list fits in a small window
                    ui.columns_const(|columns: &mut [Ui; 2]| {
                        for (i, system) in SystemType::ALL.into_iter().enumerate() {
                            let ui = &mut columns[i * 2 / SystemType::ALL.len()];
                            let name = system.name();
                            let button = ui.button(name);
                            if button.on_hover_text(system.description()).clicked() {
                                self.pending_action = Some(Command::NewSystem(name.to_string()));
                                ui.close();
                            }
                        }
                    });
                });
                self.entry(ui, Command::NewMachine);
                self.entry(ui, Command::NewPc);
                self.entry(ui, Command::Library);
                self.entry(ui, Command::NewTab);
                self.entry(ui, Command::CloseMachine);

                ui.separator();

                // Recent Files submenu
                ui.menu_button("Recent Files", |ui| {
                    if self.recent_files.is_empty() {
                        ui.label(egui::RichText::new("No recent files").weak());
                    } else {
                        for file_path in self.recent_files.clone().iter().take(MENU_FILES) {
                            // Extract filename from path
                            let display_name = std::path::Path::new(file_path)
                                .file_name()
                                .and_then(|n| n.to_str())
                                .unwrap_or(file_path);

                            if ui.button(display_name).on_hover_text(file_path).clicked() {
                                self.pending_action =
                                    Some(Command::OpenRecentFile(file_path.clone()));
                                ui.close();
                            }
                        }
                        ui.separator();
                        self.entry(ui, Command::ClearRecentFiles);
                    }
                });

                ui.separator();
                self.entry(ui, Command::OpenProject);

                self.entry(ui, Command::SaveProject);

                ui.separator();
                self.entry(ui, Command::ImportPackage);
                self.entry(ui, Command::ExportPackage);

                ui.separator();
                self.entry(ui, Command::Settings);

                ui.separator();
                self.entry(ui, Command::Exit);
            });

            // Emulation menu - only enabled when a system is loaded
            ui.add_enabled_ui(self.system_loaded, |ui| {
                ui.menu_button("Emulation", |ui| {
                    self.entry_named(ui, "Reset", Command::Reset);
                    if self.is_pc {
                        self.entry(ui, Command::SendCtrlAltDelete);
                        self.entry(ui, Command::PowerButton);
                    }
                    self.entry_named(ui, "Pause", Command::Pause);
                    self.entry_named(ui, "Resume", Command::Resume);
                    self.entry_named(ui, "Step", Command::Step);

                    ui.separator();

                    // Eject cartridge - only shown if single mount system and ROM loaded
                    self.entry(ui, Command::EjectCartridge);

                    ui.separator();

                    // Speed submenu
                    ui.menu_button(format!("Speed ({}%)", self.current_speed), |ui| {
                        for speed in SPEEDS {
                            let chosen = speed == self.current_speed;
                            if choice(ui, chosen, &format!("{speed}%")).clicked() {
                                self.pending_action = Some(Command::SetSpeed(speed));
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
                            self.pending_action = Some(Command::SetVolume(volume, done));
                        }
                        let mute = self.item("Mute", &Command::ToggleMute).selected(self.muted);
                        if ui.add(mute).clicked() {
                            self.pending_action = Some(Command::ToggleMute);
                        }
                    });

                    ui.separator();

                    self.save_state_menu(ui, "Save State", Command::SaveState, true);
                    self.save_state_menu(ui, "Load State", Command::LoadState, false);
                });
            });

            // View menu - Screenshot only enabled when system is loaded, others always available
            ui.menu_button("View", |ui| {
                ui.menu_button("Scaling", |ui| {
                    for (title, description, mode) in [
                        (
                            "Original",
                            "1:1 pixel mapping, no scaling",
                            ScalingMode::Original,
                        ),
                        (
                            "Fit",
                            "Scale to fit window, maintain aspect ratio",
                            ScalingMode::Fit,
                        ),
                        (
                            "Stretch",
                            "Stretch to fill window, ignore aspect ratio",
                            ScalingMode::Stretch,
                        ),
                    ] {
                        if ui.button(title).on_hover_text(description).clicked() {
                            self.run(Command::SetScaling(mode));
                            ui.close();
                        }
                    }
                    ui.separator();
                    if choice(ui, self.square_pixels, "Square Pixels")
                        .on_hover_text("Fit without the pixel shape of the original TV or monitor")
                        .clicked()
                    {
                        self.run(Command::ToggleSquarePixels);
                        ui.close();
                    }
                });

                ui.menu_button("Frame", |ui| {
                    for frame in PictureFrame::ALL {
                        if choice(ui, self.picture_frame == frame, frame.name()).clicked() {
                            self.run(Command::SetPictureFrame(frame));
                            ui.close();
                        }
                    }
                });

                // Display filters submenu
                ui.menu_button(format!("Filters ({})", self.current_filter.name()), |ui| {
                    for filter in DisplayFilter::ALL {
                        if filter.starts_group() {
                            ui.separator();
                        }
                        if choice(ui, self.current_filter == filter, filter.name())
                            .on_hover_text(filter.description())
                            .clicked()
                        {
                            self.run(Command::SetDisplayFilter(filter));
                            ui.close();
                        }
                    }
                    ui.separator();
                    self.entry(ui, Command::NextFilter);
                });

                ui.separator();

                self.entry(ui, Command::Fullscreen);
                self.entry(ui, Command::FullscreenWithGui);

                ui.separator();

                self.entry(ui, Command::CommandPalette);
                self.entry(ui, Command::FocusPanels);
                self.entry(ui, Command::ToggleSidePanel);
                self.entry(ui, Command::ToggleInspector);
                if choice(ui, self.inspector_beside, "Inspector Beside the Picture").clicked() {
                    self.run(Command::MoveInspector);
                    ui.close();
                }

                ui.separator();

                // Parts of the machine's panel. To pick one that is out of sight
                // brings the panel too.
                let shown = self.side_panel == SidePanel::Machine;
                let mut panels = self.panels;
                let mut picked = false;
                for (name, open) in [
                    ("Mount Points", &mut panels.mounts),
                    ("Machine", &mut panels.machine),
                    ("Controller Settings", &mut panels.controller),
                    ("Metrics", &mut panels.metrics),
                ] {
                    let visible = *open && shown;
                    if choice(ui, visible, name).clicked() {
                        *open = !visible;
                        picked = true;
                    }
                }
                if picked {
                    self.pending_action = Some(Command::ShowPanels(panels));
                    ui.close();
                }

                self.entry_named(ui, "Input Configuration...", Command::ConfigureInput);

                ui.separator();

                // Screenshot only enabled when system is loaded
                self.entry(ui, Command::Screenshot);
            });

            // Help menu
            ui.menu_button("Help", |ui| {
                self.entry(ui, Command::ShowHelp);
                self.entry(ui, Command::OpenDataFolder);
                ui.separator();
                self.entry(ui, Command::About);
            });

            let search = Command::CommandPalette;
            let keys = shortcuts::label(&search, self.shortcut_host_key.as_deref());
            if command_palette::field(ui, &keys) {
                self.run(search);
            }
        });
    }

    /// Get and clear any pending action
    pub fn take_action(&mut self) -> Option<Command> {
        self.pending_action.take()
    }
}

impl Default for MenuBar {
    fn default() -> Self {
        Self::new()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ctrl_alt_delete_is_only_available_for_a_loaded_pc() {
        let mut menu = MenuBar::new();
        let available = |menu: &MenuBar| {
            menu.palette_items()
                .iter()
                .any(|item| item.command == Command::SendCtrlAltDelete)
        };
        assert!(!available(&menu));
        menu.set_system_loaded(true);
        assert!(!available(&menu));
        menu.run(Command::SendCtrlAltDelete);
        assert_eq!(menu.take_action(), None);

        menu.is_pc = true;
        assert!(available(&menu));
        menu.run(Command::SendCtrlAltDelete);
        assert_eq!(menu.take_action(), Some(Command::SendCtrlAltDelete));

        menu.set_system_loaded(false);
        assert!(!available(&menu));
        menu.run(Command::SendCtrlAltDelete);
        assert_eq!(menu.take_action(), None);
    }
}

//! The panel for the machine: its media, hardware, controllers and speed

use super::side_bar;
use super::theme::{self, icons};
use crate::display_filter::DisplayFilter;
use crate::pc_presets::PcPreset;
use crate::settings::Panels;
use egui::{ScrollArea, Ui};
use emu_core::options::{machine_model, MachineOption};
use emu_frontend::machine::{permission_for, Permission};
use emu_frontend::media;
use emu_frontend::rom_detect::SystemType;
use emu_pc::FloppyFormat;
use std::collections::BTreeMap;

/// Source of input configuration (global config.json or project-specific)
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum InputConfigSource {
    Global,  // Using config.json
    Project, // Using project .hemu file override
}

/// Actions that can be triggered from the property pane
#[derive(Debug, Clone, PartialEq)]
pub enum PropertyAction {
    MountFile(String),                 // Mount point ID
    MountFolder(String),               // Mount point ID
    InsertFiles,                       // Files for the PC, as a CD
    EjectFile(String),                 // Mount point ID
    ConfigureInput,                    // Open the panel with the keys and buttons
    SetInputSource(InputConfigSource), // Switch between global/project input config
    CreateDisk(NewDiskRequest),        // Create a disk image file and mount it
    SetMachineOptions {
        /// Ids and values
        changes: Vec<(&'static str, String)>,
        /// The screen of a preset
        filter: Option<DisplayFilter>,
    },
    PressFreeze, // The button on the cartridge
}

/// What kind of disk image or tape to create
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum NewDiskKind {
    HardDisk {
        size_mb: u32,
    },
    /// Blank disk for a PC (64-bit), whose system makes its own partitions
    BlankDisk {
        size_gb: u32,
    },
    Floppy(FloppyFormat),
    /// Blank cassette tape, which has nothing to choose in the dialog
    Cassette,
    /// Formatted 1541 disk, which has nothing to choose either
    Commodore,
    /// Formatted MSX disk with 720 KB, also without a choice
    Msx,
    /// Atari disk with 90 KB, which the DOS on it has to format
    Atari,
}

impl NewDiskKind {
    fn has_choices(self) -> bool {
        matches!(
            self,
            Self::HardDisk { .. } | Self::BlankDisk { .. } | Self::Floppy(_)
        )
    }
}

/// A disk image the user asked for in the "New disk" dialog
#[derive(Debug, Clone, PartialEq)]
pub struct NewDiskRequest {
    pub mount_id: String,
    pub kind: NewDiskKind,
    /// Partition and format it (FAT16 or FAT32 hard disk / FAT12 floppy)
    pub formatted: bool,
}

/// Hard disk sizes offered in the "New disk" dialog (MB)
pub(super) const HARD_DISK_SIZES_MB: [u32; 11] = [
    20,
    40,
    100,
    250,
    504,
    1024,
    2047,
    4 * 1024,
    8 * 1024,
    16 * 1024,
    32 * 1024,
];

/// The same for a PC (64-bit), in GB
pub(super) const BLANK_DISK_SIZES_GB: [u32; 5] = [32, 64, 128, 256, 512];

/// Shown when a size above the limit of FAT16 is chosen
pub(super) const FAT32_NOTE: &str =
    "FAT32: for Windows 95 OSR2 and later, and Linux. MS-DOS and older Windows cannot read it.";

const FLOPPY_FORMATS: [(FloppyFormat, &str); 4] = [
    (FloppyFormat::Floppy1_44M, "1.44 MB (3.5\" HD)"),
    (FloppyFormat::Floppy720K, "720 KB (3.5\" DD)"),
    (FloppyFormat::Floppy1_2M, "1.2 MB (5.25\" HD)"),
    (FloppyFormat::Floppy360K, "360 KB (5.25\" DD)"),
];

/// State of the open "New disk" dialog
struct NewDiskDialog {
    mount_name: String,
    request: NewDiskRequest,
}

/// Mount points that can take a newly created disk image or tape
fn creatable_disk(system: &str, mount_id: &str) -> Option<NewDiskKind> {
    match mount_id {
        emu_pc64::DISK_MOUNT if system == SystemType::PC64.name() => {
            Some(NewDiskKind::BlankDisk { size_gb: 64 })
        }
        "HardDrive" | "HardDrive2" => Some(NewDiskKind::HardDisk { size_mb: 504 }),
        "FloppyA" | "FloppyB" => Some(NewDiskKind::Floppy(FloppyFormat::Floppy1_44M)),
        "Tape" => Some(NewDiskKind::Cassette),
        "Disk" => Some(NewDiskKind::Commodore),
        "Disk1" | "Disk2" | "Disk3" | "Disk4" => Some(NewDiskKind::Atari),
        "DiskA" | "DiskB" => Some(NewDiskKind::Msx),
        _ => None,
    }
}

pub struct PropertyPane {
    // Machine metrics
    pub fps: f32,
    pub system_name: String,
    /// Otherwise there is nothing to show.
    pub has_machine: bool,
    /// How the running system is emulated.
    pub emulation: emu_core::emulation::EmulationInfo,
    pub paused: bool,
    pub speed: f32,
    pub cpu_freq_target: Option<f64>,
    pub cpu_freq_actual: Option<f64>,
    /// GPU that scales and filters the picture
    pub gpu_name: String,

    // FPS sparkline data (last 60 frames)
    fps_history: Vec<f32>,

    // Target FPS from system timing mode
    pub target_fps: f32,

    // PC-specific BDA values
    pub pc_bda_values: Option<PcBdaValues>,

    // Settings
    pub emulation_speed_percent: i32,

    // Input configuration
    pub input_config_source: InputConfigSource,
    pub mouse_enabled: bool,
    pub mouse_sensitivity: f32,
    pub num_gamepads_detected: usize,
    pub num_joysticks_detected: usize,

    /// Settings of the running machine
    pub machine_options: Vec<MachineOption>,
    /// The option that turns on the bridge, until the user has agreed
    bridge_question: Option<(&'static str, String)>,
    /// Values picked for options that restart the machine, not yet applied
    machine_choices: BTreeMap<&'static str, String>,
    machine_drafts: BTreeMap<&'static str, Draft>,
    /// Complete machines to choose from, for the running system
    pub presets: &'static [PcPreset],
    /// The screen of the preset that was picked, not yet applied
    preset_filter: Option<DisplayFilter>,
    /// The cartridge has a freeze button.
    pub has_freeze_button: bool,

    // Mount points
    pub mount_points: Vec<MountPoint>,

    // Pending action
    pending_action: Option<PropertyAction>,

    // Open "New disk" dialog
    new_disk: Option<NewDiskDialog>,

    // Section visibility (controlled by menu)
    pub panels: Panels,
}

/// PC-specific BDA (BIOS Data Area) values
#[derive(Clone, Debug)]
pub struct PcBdaValues {
    pub equipment_word: u16,
    pub memory_size_kb: u16,
    pub video_mode: u8,
    pub video_columns: u8,
    pub num_serial_ports: u8,
    pub num_parallel_ports: u8,
    pub num_hard_drives: u8,
}

#[derive(Clone)]
pub struct MountPoint {
    pub id: String,
    pub name: String,
    pub mounted_file: Option<String>,
    /// Name of what the machine has without a file
    pub built_in: Option<&'static str>,
}

fn mount_icon(mount_id: &str) -> &'static str {
    match mount_id {
        id if id == emu_pc::FOLDER_MOUNT => icons::FOLDER,
        id if id.starts_with("HardDrive") => icons::HARD_DRIVE,
        id if id.starts_with("Floppy") || id.starts_with("Disk") => icons::FLOPPY_DISK,
        id if id.starts_with("CD") || id.starts_with("Cd") => icons::DISC,
        "Tape" => icons::CASSETTE_TAPE,
        "BIOS" => icons::CPU,
        _ => icons::GAME_CONTROLLER,
    }
}

/// Buttons that put something in an empty drive, from right to left
fn render_empty_mount(
    ui: &mut Ui,
    system: &str,
    mount: &MountPoint,
    new_disk: &mut Option<NewDiskDialog>,
) -> Option<PropertyAction> {
    let name = &mount.name;
    let mut action = None;
    if let Some(kind) = creatable_disk(system, &mount.id) {
        let hover = format!("Create a new, ready-to-use image in {name}");
        if ui.button("New...").on_hover_text(hover).clicked() {
            let request = NewDiskRequest {
                mount_id: mount.id.clone(),
                kind,
                formatted: true,
            };
            if kind.has_choices() {
                *new_disk = Some(NewDiskDialog {
                    mount_name: name.clone(),
                    request,
                });
            } else {
                action = Some(PropertyAction::CreateDisk(request));
            }
        }
    }
    if mount.id == emu_pc::FOLDER_MOUNT {
        let hover =
            format!("Use a folder on this computer as {name}. What the PC changes is saved in it");
        if ui.button("Folder...").on_hover_text(hover).clicked() {
            action = Some(PropertyAction::MountFolder(mount.id.clone()));
        }
    }
    if mount.id == media::FILES_MOUNT {
        let hover = "Use a folder on this computer as a CD";
        if ui.button("Folder...").on_hover_text(hover).clicked() {
            action = Some(PropertyAction::MountFolder(mount.id.clone()));
        }
        let hover = "Give files to the PC, on a CD. You can also drop them on its picture";
        if ui.button("Files...").on_hover_text(hover).clicked() {
            action = Some(PropertyAction::InsertFiles);
        }
    }
    let hover = format!("Load a file to mount in {name}");
    if ui.button("Mount...").on_hover_text(hover).clicked() {
        action = Some(PropertyAction::MountFile(mount.id.clone()));
    }
    action
}

/// What the user writes for an option that is a text
struct Draft {
    text: String,
    /// The value of the option, to forget the draft when that changes
    before: String,
    is_new: bool,
}

/// A line to write in. The text is only used when it is done, since a part of it may
/// not make sense. The draft stays if it is not accepted.
fn render_text(
    ui: &mut Ui,
    option: &MachineOption,
    drafts: &mut BTreeMap<&'static str, Draft>,
) -> Option<String> {
    ui.label(egui::RichText::new(option.label).weak());
    let draft = drafts.entry(option.id).or_insert_with(|| Draft {
        text: option.value.clone(),
        before: option.value.clone(),
        is_new: false,
    });
    if draft.before != option.value {
        draft.text.clone_from(&option.value);
        draft.before.clone_from(&option.value);
    }
    let line = egui::TextEdit::singleline(&mut draft.text)
        .id_salt(("machine_option", option.id))
        .hint_text(option.example)
        .desired_width(f32::INFINITY);
    let line = ui.add(line);
    draft.is_new |= line.changed();
    let is_done = line.lost_focus() && std::mem::take(&mut draft.is_new);
    is_done.then(|| draft.text.clone())
}

/// A check box for a switch, and a list for everything else
/// `machine` is the model of the machine, which limits the choices.
/// `joined` is the option that has its choices in the same list, and its value.
fn render_option(
    ui: &mut Ui,
    option: &MachineOption,
    value: &mut String,
    mut joined: Option<(&MachineOption, &mut String)>,
    machine: Option<&str>,
) {
    if let Some(mut on) = option.switch() {
        if ui.checkbox(&mut on, option.label).changed() {
            // The choices of a switch are off and on.
            *value = option.choices[usize::from(on)].value.clone();
        }
        return;
    }
    ui.label(egui::RichText::new(option.label).weak());
    // Both matter, such as "Virtual CPU (Intel Pentium III)".
    let changed = joined.as_ref().filter(|(other, v)| other.is_changed(v));
    let is_changed = changed.is_some();
    let selected = match changed {
        _ if !option.unused.is_empty() => option.unused.to_string(),
        Some((other, v)) => format!("{} ({})", other.label_of(v), option.label_of(value)),
        None => option.label_of(value).to_string(),
    };
    let list = egui::ComboBox::from_id_salt(("machine_option", option.id))
        .width(ui.available_width())
        .truncate()
        // All processors without scrolling, with the virtual one last
        .height(400.0)
        .selected_text(selected);
    let show = |ui: &mut Ui| {
        // A list cannot be higher than that, so the lines are close together.
        ui.spacing_mut().item_spacing.y = 1.0;
        for choice in option.choices.iter().filter(|c| c.fits(machine)) {
            let is_selected = !is_changed && *value == choice.value;
            if ui.selectable_label(is_selected, &choice.label).clicked() {
                value.clone_from(&choice.value);
                if let Some((other, v)) = &mut joined {
                    v.clone_from(&other.choices[0].value);
                }
            }
        }
        let Some((other, v)) = joined else { return };
        for choice in other.choices.iter().skip(1).filter(|c| c.fits(machine)) {
            if ui
                .selectable_label(**v == choice.value, &choice.label)
                .clicked()
            {
                v.clone_from(&choice.value);
                fit_to_joined(option, value, other, machine);
            }
        }
    };
    ui.add_enabled_ui(option.unused.is_empty(), |ui| list.show_ui(ui, show));
}

/// Give the option a value that the one in its list works with: the most suitable for the
/// machine, unless it has one already.
fn fit_to_joined(
    option: &MachineOption,
    value: &mut String,
    joined: &MachineOption,
    machine: Option<&str>,
) {
    let suitable = joined.joins.as_ref().map_or(&[][..], |list| &list.values);
    if suitable.contains(value) {
        return;
    }
    let fits = |v: &&String| {
        option
            .choices
            .iter()
            .any(|c| c.value == **v && c.fits(machine))
    };
    if let Some(best) = suitable.iter().rev().find(fits) {
        value.clone_from(best);
    }
}

/// Say what a bridge does before it is turned on. Returns the answer, once there is
/// one.
fn ask_bridge(ctx: &egui::Context) -> Option<bool> {
    let mut open = true;
    let mut answer = None;
    egui::Window::new("Connect to your local network?")
        .open(&mut open)
        .collapsible(false)
        .resizable(false)
        .default_width(420.0)
        .pivot(egui::Align2::CENTER_CENTER)
        .default_pos(ctx.content_rect().center())
        .show(ctx, |ui| {
            for text in [
                "With a bridge the machine is a computer of its own on your network. It \
                 reaches all other computers there, and they reach it.",
                "Old systems have known security holes. Only connect one that you trust, \
                 and only to a network that you trust.",
            ] {
                ui.label(text);
                ui.add_space(3.0);
            }
            ui.horizontal(|ui| {
                if ui.button("Connect").clicked() {
                    answer = Some(true);
                }
                if ui.button("Cancel").clicked() {
                    answer = Some(false);
                }
            });
        });
    answer.or((!open).then_some(false))
}

impl PropertyPane {
    pub fn new() -> Self {
        Self {
            fps: 0.0,
            system_name: String::new(),
            has_machine: false,
            emulation: emu_core::emulation::EmulationInfo::default(),
            paused: false,
            speed: 1.0,
            cpu_freq_target: None,
            cpu_freq_actual: None,
            gpu_name: String::new(),
            fps_history: Vec::with_capacity(60),
            target_fps: 60.0,
            pc_bda_values: None,
            emulation_speed_percent: 100,
            input_config_source: InputConfigSource::Global,
            mouse_enabled: true,
            mouse_sensitivity: 1.0,
            num_gamepads_detected: 0,
            num_joysticks_detected: 0,
            machine_options: Vec::new(),
            bridge_question: None,
            machine_choices: BTreeMap::new(),
            machine_drafts: BTreeMap::new(),
            presets: &[],
            preset_filter: None,
            has_freeze_button: false,
            mount_points: Vec::new(),
            panels: Panels::default(),
            pending_action: None,
            new_disk: None,
        }
    }

    /// Take the pending action if any
    pub fn take_action(&mut self) -> Option<PropertyAction> {
        self.pending_action.take()
    }

    /// Update FPS and add to sparkline history
    pub fn update_fps(&mut self, fps: f32) {
        self.fps = fps;
        self.fps_history.push(fps);
        if self.fps_history.len() > 60 {
            self.fps_history.remove(0);
        }
    }

    /// The panel for the machine. The user opens and closes its parts in `panels`.
    pub fn ui(&mut self, ui: &mut Ui) {
        if !self.has_machine {
            side_bar::title(ui, "Machine");
            egui::Frame::new().inner_margin(14).show(ui, |ui| {
                let text = "Open a game or start a system to see its media and hardware.";
                ui.label(egui::RichText::new(text).weak());
            });
            return;
        }
        side_bar::title(ui, &self.system_name);
        ScrollArea::vertical()
            .auto_shrink([false; 2])
            .show(ui, |ui| {
                ui.spacing_mut().item_spacing.y = 4.0;
                let mut panels = self.panels;
                side_bar::section(ui, &mut panels.mounts, "Mount Points", |ui| {
                    self.render_mount_points(ui);
                });
                side_bar::section(ui, &mut panels.machine, "Machine", |ui| {
                    self.render_machine(ui);
                });
                side_bar::section(ui, &mut panels.controller, "Controller Settings", |ui| {
                    self.render_controller_settings(ui);
                });
                side_bar::section(ui, &mut panels.metrics, "Metrics", |ui| {
                    self.render_metrics(ui);
                });
                self.panels = panels;
            });
    }

    fn render_metrics(&mut self, ui: &mut Ui) {
        ui.add_space(3.0);

        // FPS display with visual indicator
        ui.horizontal(|ui| {
            ui.label("FPS:");
            let fps_color = if self.fps >= self.target_fps * 0.95 {
                theme::GREEN
            } else if self.fps >= self.target_fps * 0.8 {
                theme::AMBER
            } else {
                theme::RED
            };
            ui.colored_label(fps_color, format!("{:.1}", self.fps));
        });

        // FPS sparkline (last 60 frames)
        if !self.fps_history.is_empty() {
            ui.add_space(3.0);
            let max_fps = self
                .fps_history
                .iter()
                .fold(0.0f32, |a, &b| a.max(b))
                .max(self.target_fps);
            let min_fps = 0.0f32;

            use egui::*;
            let desired_size = vec2(ui.available_width(), 35.0);
            let (rect, _response) = ui.allocate_exact_size(desired_size, Sense::hover());

            if ui.is_rect_visible(rect) {
                let painter = ui.painter();
                painter.rect_filled(rect, 2.0, theme::RAISED);

                let mut points = Vec::new();
                for (i, &fps_val) in self.fps_history.iter().enumerate() {
                    let x = rect.left() + (i as f32 / self.fps_history.len() as f32) * rect.width();
                    let normalized = ((fps_val - min_fps) / (max_fps - min_fps)).clamp(0.0, 1.0);
                    let y = rect.bottom() - normalized * rect.height();
                    points.push(pos2(x, y));
                }

                if points.len() >= 2 {
                    painter.add(epaint::PathShape::line(
                        points,
                        Stroke::new(2.0_f32, theme::GREEN),
                    ));
                }

                if max_fps > self.target_fps {
                    let normalized_target = (self.target_fps - min_fps) / (max_fps - min_fps);
                    let y_target = rect.bottom() - normalized_target * rect.height();
                    painter.line_segment(
                        [pos2(rect.left(), y_target), pos2(rect.right(), y_target)],
                        Stroke::new(1.0_f32, theme::DIM),
                    );
                }
            }
        }

        ui.add_space(5.0);

        if !self.system_name.is_empty() {
            ui.horizontal(|ui| {
                ui.label("System:");
                ui.label(egui::RichText::new(&self.system_name).strong());
            });
        }

        let summary = self.emulation.summary();
        if !summary.is_empty() {
            ui.horizontal(|ui| {
                ui.label("Emulation:");
                ui.label(egui::RichText::new(summary).strong());
            });
            egui::CollapsingHeader::new("Emulation details")
                .id_salt("emulation_details_header")
                .default_open(false)
                .show(ui, |ui| {
                    super::status_bar::emulation_details_ui(
                        ui,
                        "pane_emulation_grid",
                        &self.emulation,
                    );
                });
        }

        if self.paused {
            ui.add_space(3.0);
            ui.colored_label(theme::AMBER, "PAUSED");
        } else if self.speed != 1.0 {
            ui.add_space(3.0);
            ui.colored_label(theme::AMBER, format!("{}%", (self.speed * 100.0) as u32));
        }

        if let Some(target_freq) = self.cpu_freq_target {
            ui.add_space(3.0);
            ui.horizontal(|ui| {
                ui.label("CPU Target:");
                ui.label(format!("{:.2} MHz", target_freq));
            });
        }

        ui.add_space(3.0);
        ui.horizontal_wrapped(|ui| {
            ui.label("Display:");
            ui.label(&self.gpu_name);
        });

        // PC-specific BDA values
        if let Some(ref bda) = self.pc_bda_values {
            ui.add_space(8.0);
            ui.separator();
            ui.add_space(5.0);
            ui.label(egui::RichText::new("BIOS Data Area").strong());
            ui.add_space(3.0);

            egui::Grid::new("bda_grid")
                .num_columns(2)
                .spacing([8.0, 3.0])
                .striped(false)
                .show(ui, |ui| {
                    ui.label("Video Mode:");
                    ui.label(format!("{:02X}h", bda.video_mode));
                    ui.end_row();

                    ui.label("Video Columns:");
                    ui.label(format!("{}", bda.video_columns));
                    ui.end_row();

                    ui.label("Memory (BDA):");
                    ui.label(format!("{} KB", bda.memory_size_kb));
                    ui.end_row();

                    ui.label("Serial Ports:");
                    ui.label(format!("{}", bda.num_serial_ports));
                    ui.end_row();

                    ui.label("Parallel Ports:");
                    ui.label(format!("{}", bda.num_parallel_ports));
                    ui.end_row();

                    ui.label("Hard Drives:");
                    ui.label(format!("{}", bda.num_hard_drives));
                    ui.end_row();

                    ui.label("Equipment:");
                    ui.label(format!("{:04X}h", bda.equipment_word));
                    ui.end_row();
                });
        }
    }

    /// Forget what was picked but not applied, when another system starts.
    pub fn reset_choices(&mut self) {
        self.machine_choices.clear();
        self.machine_drafts.clear();
        self.preset_filter = None;
        self.bridge_question = None;
    }

    /// What was picked for the option, or else what the machine has
    fn chosen_value(&self, id: &str) -> Option<&str> {
        let option = self.machine_options.iter().find(|option| option.id == id);
        let value = self.machine_choices.get(id);
        value.or(option.map(|o| &o.value)).map(String::as_str)
    }

    /// The preset with the hardware that is chosen now
    fn chosen_preset(&self) -> Option<&'static PcPreset> {
        self.presets.iter().find(|preset| {
            let mut options = preset.options();
            options.all(|(id, value)| self.chosen_value(id) == Some(value))
        })
    }

    /// Pick everything in the preset, to be applied like other choices.
    fn pick_preset(&mut self, preset: &'static PcPreset) {
        for (id, value) in preset.options() {
            self.machine_choices.remove(id);
            if self.chosen_value(id) != Some(value) {
                self.machine_choices.insert(id, value.into());
            }
        }
        self.fit_joined();
        self.preset_filter = Some(preset.filter);
    }

    /// The model of the machine that is chosen now
    fn chosen_model(&self) -> Option<String> {
        let model = machine_model(&self.machine_options)?;
        self.chosen_value(model.id).map(String::from)
    }

    /// Replace parts that the chosen model cannot have by the nearest it can.
    fn fit_choices(&mut self) {
        let model = self.chosen_model();
        let mut fitting = Vec::new();
        for option in &self.machine_options {
            let chosen = self.machine_choices.get(option.id);
            let value = option.fitting(chosen.unwrap_or(&option.value), model.as_deref());
            fitting.push((
                option.id,
                (value != option.value).then(|| value.to_string()),
            ));
        }
        for (id, value) in fitting {
            match value {
                Some(value) => self.machine_choices.insert(id, value),
                None => self.machine_choices.remove(id),
            };
        }
        self.fit_joined();
    }

    /// Leave choices that the chosen parts do not go with, such as a virtual processor in
    /// place of a 486.
    fn fit_joined(&mut self) {
        for option in &self.machine_options {
            let Some(list) = &option.joins else { continue };
            let is_suitable = self
                .chosen_value(list.id)
                .is_some_and(|value| list.values.iter().any(|v| v == value));
            let is_changed = self
                .chosen_value(option.id)
                .is_some_and(|value| option.is_changed(value));
            if is_changed && !is_suitable {
                let first = option.choices[0].value.clone();
                self.machine_choices.insert(option.id, first);
            }
        }
    }

    fn render_presets(&mut self, ui: &mut Ui) {
        if self.presets.is_empty() || self.machine_options.is_empty() {
            return;
        }
        let chosen = self.chosen_preset();
        let mut picked = None;
        ui.label(egui::RichText::new("Preset").weak());
        egui::ComboBox::from_id_salt("machine_preset")
            .width(ui.available_width())
            .truncate()
            .selected_text(chosen.map_or("Custom", |preset| preset.name))
            .show_ui(ui, |ui| {
                for preset in self.presets {
                    let hover = format!(
                        "Motherboard: {}\n{}\nScreen filter: {}",
                        preset.motherboard().unwrap_or("None to choose"),
                        preset.hardware,
                        preset.filter.name()
                    );
                    let label = ui.selectable_label(chosen == Some(preset), preset.name);
                    if label.on_hover_text(hover).clicked() {
                        picked = Some(preset);
                    }
                }
            });
        if let Some(preset) = picked {
            self.pick_preset(preset);
        }
        ui.separator();
    }

    /// Settings of the machine. Those that restart it are picked first and then
    /// applied together; media stay inserted.
    fn render_machine(&mut self, ui: &mut Ui) {
        ui.add_space(3.0);
        if self.machine_options.is_empty() {
            ui.label(egui::RichText::new("No configurable hardware for this system").italics());
        }
        self.render_presets(ui);
        let mut changed = Vec::new();
        let mut filter = None;
        let model = self.chosen_model();
        let mut group = "";
        for option in &self.machine_options {
            if option.joins.is_some() {
                continue;
            }
            if option.group != group {
                group = option.group;
                ui.add_space(8.0);
                if !group.is_empty() {
                    ui.strong(group);
                }
            }
            if option.is_text() {
                let text = render_text(ui, option, &mut self.machine_drafts);
                changed.extend(text.map(|text| (option.id, text)));
                continue;
            }
            let picked = self.machine_choices.get(option.id);
            let mut value = picked.unwrap_or(&option.value).clone();
            let before = value.clone();
            let is_joined =
                |other: &&MachineOption| other.joins.as_ref().is_some_and(|l| l.id == option.id);
            let joined = self.machine_options.iter().find(is_joined);
            let mut joined = joined.map(|other| {
                let picked = self.machine_choices.get(other.id);
                (other, picked.unwrap_or(&other.value).clone())
            });
            let joined_before = joined.as_ref().map(|(_, value)| value.clone());
            let in_list = joined.as_mut().map(|(other, value)| (*other, value));
            render_option(ui, option, &mut value, in_list, model.as_deref());
            if value != before {
                if permission_for(option.id, &value) == Some(Permission::Bridge) {
                    self.bridge_question = Some((option.id, value));
                } else if !option.restarts {
                    changed.push((option.id, value));
                } else if value == option.value {
                    self.machine_choices.remove(option.id);
                } else {
                    self.machine_choices.insert(option.id, value);
                }
            }
            let Some((other, value)) = joined else {
                continue;
            };
            let waits = self.machine_choices.contains_key(option.id);
            if value == other.value {
                self.machine_choices.remove(other.id);
            } else if waits {
                // Both at once
                self.machine_choices.insert(other.id, value);
            } else {
                // One that was left because of another part is back when that part is.
                self.machine_choices.remove(other.id);
                if Some(&value) != joined_before.as_ref() {
                    changed.push((other.id, value));
                }
            }
        }
        if let Some(is_agreed) = self
            .bridge_question
            .as_ref()
            .and_then(|_| ask_bridge(ui.ctx()))
        {
            changed.extend(self.bridge_question.take().filter(|_| is_agreed));
        }
        if self.chosen_model() != model {
            self.fit_choices();
        }
        if !self.machine_choices.is_empty() {
            ui.add_space(3.0);
            ui.horizontal(|ui| {
                let apply = ui
                    .button("Apply and restart")
                    .on_hover_text("Restart the machine with these settings. Media stay inserted.");
                if apply.clicked() {
                    changed.extend(std::mem::take(&mut self.machine_choices));
                    filter = self.preset_filter.take();
                }
                if ui.button("Cancel").clicked() {
                    self.reset_choices();
                }
            });
        } else {
            // The machine has this hardware already.
            filter = self.preset_filter.take();
        }
        if !changed.is_empty() || filter.is_some() {
            let changes = changed;
            self.pending_action = Some(PropertyAction::SetMachineOptions { changes, filter });
        }
        if self.has_freeze_button {
            let button = ui
                .button("Freeze")
                .on_hover_text("The button on the cartridge");
            if button.clicked() {
                self.pending_action = Some(PropertyAction::PressFreeze);
            }
        }
    }

    fn render_controller_settings(&mut self, ui: &mut Ui) {
        ui.add_space(3.0);

        // Input source selection
        ui.horizontal(|ui| {
            ui.label("Config Source:");
            ui.add_space(5.0);
            if ui
                .selectable_label(
                    self.input_config_source == InputConfigSource::Global,
                    "Global",
                )
                .on_hover_text("Use global config.json settings")
                .clicked()
                && self.input_config_source != InputConfigSource::Global
            {
                self.pending_action =
                    Some(PropertyAction::SetInputSource(InputConfigSource::Global));
            }
            if ui
                .selectable_label(
                    self.input_config_source == InputConfigSource::Project,
                    "Project",
                )
                .on_hover_text("Use project-specific .hemu file settings")
                .clicked()
                && self.input_config_source != InputConfigSource::Project
            {
                self.pending_action =
                    Some(PropertyAction::SetInputSource(InputConfigSource::Project));
            }
        });

        // Input device status
        ui.add_space(8.0);
        egui::Grid::new("input_devices")
            .num_columns(2)
            .spacing([8.0, 3.0])
            .show(ui, |ui| {
                ui.label("Gamepads:");
                ui.label(format!("{} detected", self.num_gamepads_detected));
                ui.end_row();

                ui.label("Joysticks:");
                ui.label(format!("{} detected", self.num_joysticks_detected));
                ui.end_row();
            });

        // Mouse configuration
        ui.add_space(8.0);
        ui.checkbox(&mut self.mouse_enabled, "Mouse Input Enabled");
        if self.mouse_enabled {
            ui.add_space(3.0);
            ui.horizontal(|ui| {
                ui.label("Sensitivity:");
                ui.add(
                    egui::Slider::new(&mut self.mouse_sensitivity, 0.1..=5.0)
                        .step_by(0.1)
                        .show_value(true),
                );
            });
        }

        // Configure button
        ui.add_space(5.0);
        if ui
            .button("Configure Buttons...")
            .on_hover_text("Choose the keys and gamepad buttons")
            .clicked()
        {
            self.pending_action = Some(PropertyAction::ConfigureInput);
        }
    }

    fn render_mount_points(&mut self, ui: &mut Ui) {
        ui.add_space(3.0);

        if self.mount_points.is_empty() {
            ui.label(egui::RichText::new("No mount points available").italics());
            ui.add_space(3.0);
            ui.label(
                egui::RichText::new("Create a system or load a ROM to see mount points")
                    .small()
                    .italics()
                    .weak(),
            );
        } else {
            for mount in &self.mount_points {
                let name = mount.name.trim_end_matches(':');
                ui.horizontal(|ui| {
                    let color = if mount.mounted_file.is_some() {
                        theme::GREEN
                    } else {
                        theme::DIM
                    };
                    ui.label(egui::RichText::new(mount_icon(&mount.id)).color(color));
                    ui.add(egui::Label::new(name).truncate())
                        .on_hover_text(name);
                });
                ui.horizontal(|ui| {
                    ui.add_space(20.0);
                    let buttons = egui::Layout::right_to_left(egui::Align::Center);
                    ui.with_layout(buttons, |ui| {
                        let action = if mount.mounted_file.is_some() {
                            let hover = format!("Take it out of {name}");
                            let eject = ui.button("Eject").on_hover_text(hover);
                            eject
                                .clicked()
                                .then(|| PropertyAction::EjectFile(mount.id.clone()))
                        } else {
                            render_empty_mount(ui, &self.system_name, mount, &mut self.new_disk)
                        };
                        self.pending_action = action.or(self.pending_action.take());

                        let file = mount.mounted_file.as_deref();
                        let text = file.or(mount.built_in).unwrap_or("empty");
                        let text = egui::RichText::new(text).weak();
                        ui.with_layout(egui::Layout::left_to_right(egui::Align::Center), |ui| {
                            let label = ui.add(egui::Label::new(text).truncate());
                            if let Some(file) = file {
                                label.on_hover_text(file);
                            } else if let Some(name) = mount.built_in {
                                label.on_hover_text(format!("{name} is built in"));
                            }
                        });
                    });
                });
                ui.add_space(4.0);
            }
        }
        self.render_new_disk_dialog(ui.ctx());
    }

    /// "New disk" window: size/format and whether to partition and format
    fn render_new_disk_dialog(&mut self, ctx: &egui::Context) {
        let Some(dialog) = self.new_disk.as_mut() else {
            return;
        };
        let mut open = true;
        let mut create = false;
        let mut cancel = false;
        egui::Window::new(format!("New disk for {}", dialog.mount_name))
            .open(&mut open)
            .collapsible(false)
            .resizable(false)
            .show(ctx, |ui| {
                let req = &mut dialog.request;
                match &mut req.kind {
                    NewDiskKind::HardDisk { size_mb } => {
                        ui.label("Size:");
                        egui::ComboBox::from_id_salt("new_disk_size")
                            .selected_text(size_label(*size_mb))
                            .show_ui(ui, |ui| {
                                for mb in HARD_DISK_SIZES_MB {
                                    ui.selectable_value(size_mb, mb, size_label(mb));
                                }
                            });
                        let is_fat32 = *size_mb > emu_pc::MAX_FAT16_MB;
                        let name = if is_fat32 { "FAT32" } else { "FAT16" };
                        ui.checkbox(&mut req.formatted, format!("Partition and format ({name})"))
                            .on_hover_text(format!(
                                "Ready to use as C: right away: one active {name} partition, \
                             like FDISK + FORMAT. Untick for a blank disk."
                            ));
                        if is_fat32 {
                            ui.label(egui::RichText::new(FAT32_NOTE).weak());
                        }
                    }
                    NewDiskKind::BlankDisk { size_gb } => {
                        ui.label("Size:");
                        egui::ComboBox::from_id_salt("new_disk_size")
                            .selected_text(format!("{size_gb} GB"))
                            .show_ui(ui, |ui| {
                                for gb in BLANK_DISK_SIZES_GB {
                                    ui.selectable_value(size_gb, gb, format!("{gb} GB"));
                                }
                            });
                        let note = "The file grows as the disk is filled.";
                        ui.label(egui::RichText::new(note).weak());
                    }
                    NewDiskKind::Floppy(format) => {
                        ui.label("Format:");
                        let current = FLOPPY_FORMATS
                            .iter()
                            .find(|(f, _)| f == format)
                            .map_or("", |(_, l)| *l);
                        egui::ComboBox::from_id_salt("new_disk_floppy")
                            .selected_text(current)
                            .show_ui(ui, |ui| {
                                for (f, label) in FLOPPY_FORMATS {
                                    ui.selectable_value(format, f, label);
                                }
                            });
                        ui.checkbox(&mut req.formatted, "Format (FAT12)");
                    }
                    NewDiskKind::Cassette
                    | NewDiskKind::Commodore
                    | NewDiskKind::Msx
                    | NewDiskKind::Atari => {}
                }
                ui.add_space(4.0);
                ui.horizontal(|ui| {
                    create = ui.button("Create...").clicked();
                    cancel = ui.button("Cancel").clicked();
                });
            });
        if create {
            let request = dialog.request.clone();
            self.pending_action = Some(PropertyAction::CreateDisk(request));
        }
        if create || cancel || !open {
            self.new_disk = None;
        }
    }
}

pub(super) fn size_label(mb: u32) -> String {
    match mb {
        504 => "504 MB (recommended for Windows 95)".to_string(),
        mb if mb > emu_pc::MAX_FAT16_MB => format!("{} GB (FAT32)", mb / 1024),
        mb if mb >= 1024 => format!("{:.1} GB", mb as f32 / 1024.0),
        mb => format!("{} MB", mb),
    }
}

impl Default for PropertyPane {
    fn default() -> Self {
        Self::new()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::pc_presets::PC_PRESETS;
    use emu_core::System;

    /// One frame of the Machine section
    fn frame(pane: &mut PropertyPane) -> Option<PropertyAction> {
        let ctx = egui::Context::default();
        let input = egui::RawInput::default();
        let mut output = ctx.run_ui(input, |ui| pane.render_machine(ui));
        output.textures_delta.clear();
        pane.take_action()
    }

    #[test]
    fn parts_follow_the_type_of_the_machine() {
        let mut pc = emu_pc::PcSystem::new();
        for (id, value) in [("cpu_model", "Intel80486"), ("memory_kb", "8192")] {
            pc.set_machine_option(id, value).unwrap();
        }
        let mut pane = PropertyPane::new();
        pane.machine_options = pc.machine_options();
        let pick = |pane: &mut PropertyPane, value: &str| {
            pane.machine_choices
                .insert("machine_type", value.to_string());
            pane.fit_choices();
        };
        pick(&mut pane, "Xt");
        let chosen = |pane: &PropertyPane, id| pane.chosen_value(id).unwrap().to_string();
        assert_eq!(chosen(&pane, "cpu_model"), "Intel8088");
        assert_eq!(chosen(&pane, "memory_kb"), "640");
        // What the machine has already is no change.
        assert_eq!(pane.machine_choices.len(), 3);
        pick(&mut pane, "Unrestricted");
        assert_eq!(chosen(&pane, "machine_type"), "Unrestricted");
        assert!(!pane.machine_choices.contains_key("machine_type"));
    }

    /// Click on the text in the Machine section. Returns the texts after it, and what
    /// was done.
    fn click(
        ctx: &egui::Context,
        pane: &mut PropertyPane,
        text: &str,
    ) -> (Vec<String>, Option<PropertyAction>) {
        fn texts(shape: &egui::Shape, found: &mut Vec<(String, egui::Pos2)>) {
            match shape {
                egui::Shape::Text(t) => {
                    let place = t.visual_bounding_rect().center();
                    found.push((t.galley.text().to_string(), place));
                }
                egui::Shape::Vec(shapes) => shapes.iter().for_each(|s| texts(s, found)),
                _ => {}
            }
        }
        let mut frame = |events| {
            let input = egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(
                    egui::Pos2::ZERO,
                    egui::vec2(400.0, 2000.0),
                )),
                events,
                ..Default::default()
            };
            let mut output = ctx.run_ui(input, |ui| pane.render_machine(ui));
            output.textures_delta.clear();
            let mut found = Vec::new();
            for clipped in &output.shapes {
                texts(&clipped.shape, &mut found);
            }
            found
        };
        // A list that has just opened needs a frame to find its size.
        frame(vec![]);
        let found = frame(vec![]);
        let place = found.iter().rev().find(|(found, _)| found == text);
        let pos = place.unwrap_or_else(|| panic!("{text}: {found:?}")).1;
        let button = |pressed| egui::Event::PointerButton {
            pos,
            button: egui::PointerButton::Primary,
            pressed,
            modifiers: egui::Modifiers::default(),
        };
        frame(vec![egui::Event::PointerMoved(pos)]);
        frame(vec![button(true)]);
        frame(vec![button(false)]);
        frame(vec![]);
        let found = frame(vec![]);
        let texts = found.into_iter().map(|(text, _)| text).collect();
        (texts, pane.take_action())
    }

    #[test]
    fn the_virtual_processor_is_in_the_list_of_processors() {
        let ctx = egui::Context::default();
        let mut pc = emu_pc::PcSystem::new();
        let mut pane = PropertyPane::new();
        pane.machine_options = pc.machine_options();
        let mode = |changes: &[(&'static str, &str)]| {
            let changes = changes.iter().map(|(id, value)| (*id, value.to_string()));
            Some(PropertyAction::SetMachineOptions {
                changes: changes.collect(),
                filter: None,
            })
        };
        let has = |texts: &[String], text: &str| texts.iter().any(|t| t == text);

        // In place of an 8086 it brings a Pentium, which needs a restart.
        let cpu = |pane: &PropertyPane| {
            let option = pane.machine_options.iter().find(|o| o.id == "cpu_model");
            let option = option.unwrap();
            option.label_of(&option.value).to_string()
        };
        let old = cpu(&pane);
        let (texts, action) = click(&ctx, &mut pane, &old);
        assert!(has(&texts, "Virtual CPU"), "{texts:?}");
        assert!(!has(&texts, "Run programs with"));
        assert_eq!(action, None);
        let (texts, action) = click(&ctx, &mut pane, "Virtual CPU");
        assert_eq!(action, None);
        assert!(has(&texts, "Virtual CPU (Intel Pentium III)"), "{texts:?}");
        let (_, action) = click(&ctx, &mut pane, "Apply and restart");
        let both = [
            ("cpu_model", "IntelPentiumIII"),
            ("processor_mode", "Virtual"),
        ];
        assert_eq!(action, mode(&both));

        // With a Pentium it changes at once, in both directions.
        pc.set_machine_option("cpu_model", "IntelPentiumMMX")
            .unwrap();
        pane.machine_options = pc.machine_options();
        let pentium = cpu(&pane);
        click(&ctx, &mut pane, &pentium);
        let (_, action) = click(&ctx, &mut pane, "Virtual CPU");
        assert_eq!(action, mode(&[("processor_mode", "Virtual")]));
        let set = |pane: &mut PropertyPane, id, value: &str| {
            let mut options = pane.machine_options.iter_mut();
            options.find(|o| o.id == id).unwrap().value = value.into();
        };
        set(&mut pane, "processor_mode", "Virtual");
        let shown = format!("Virtual CPU ({pentium})");
        click(&ctx, &mut pane, &shown);
        let (_, action) = click(&ctx, &mut pane, &pentium);
        assert_eq!(action, mode(&[("processor_mode", "Emulated")]));

        // A motherboard for the 486 has none.
        pane.machine_choices
            .insert("machine_type", "Intel420".into());
        pane.fit_choices();
        assert_eq!(pane.chosen_value("processor_mode"), Some("Emulated"));
        let dx4 = pane.chosen_value("cpu_model").unwrap().to_string();
        let option = pane.machine_options.iter().find(|o| o.id == "cpu_model");
        let dx4 = option.unwrap().label_of(&dx4).to_string();
        let (texts, _) = click(&ctx, &mut pane, &dx4);
        assert!(!has(&texts, "Virtual CPU"), "{texts:?}");
        // Back again, nothing is left to change.
        pane.machine_choices
            .insert("machine_type", "Unrestricted".into());
        pane.machine_choices
            .insert("cpu_model", "IntelPentiumMMX".into());
        pane.fit_choices();
        assert_eq!(frame(&mut pane), None);
        for id in ["cpu_model", "processor_mode"] {
            assert!(!pane.machine_choices.contains_key(id), "{id}");
        }
    }

    #[test]
    fn an_option_without_effect_says_so() {
        let ctx = egui::Context::default();
        let mut pane = PropertyPane::new();
        let speed = MachineOption::new("cpu_model", "CPU", emu_core::cpu_8086::CpuModel::Intel8086);
        pane.machine_options = vec![speed.unused("Set by this computer")];
        let (texts, _) = click(&ctx, &mut pane, "Set by this computer");
        // The list does not open.
        assert_eq!(texts, ["CPU", "Set by this computer"]);
    }

    #[test]
    fn a_text_is_used_when_it_is_done() {
        let ctx = egui::Context::default();
        let mut pane = PropertyPane::new();
        let text = |value| MachineOption::text("cheats", "Cheat codes", value, "SXIOPO");
        pane.machine_options = vec![text("")];
        let key = |key| egui::Event::Key {
            key,
            physical_key: None,
            pressed: true,
            repeat: false,
            modifiers: egui::Modifiers::default(),
        };
        let write = |text: &str| egui::Event::Text(text.into());
        let frame = |pane: &mut PropertyPane, events| {
            let input = egui::RawInput {
                events,
                ..Default::default()
            };
            let mut output = ctx.run_ui(input, |ui| pane.render_machine(ui));
            output.textures_delta.clear();
            pane.take_action()
        };
        // Tab goes to the first line.
        let first = [vec![], vec![key(egui::Key::Tab)], vec![write("sxi")]];
        for events in first.into_iter().chain([vec![], vec![write("opo")]]) {
            assert_eq!(frame(&mut pane, events), None);
        }
        let action = PropertyAction::SetMachineOptions {
            changes: vec![("cheats", "sxiopo".into())],
            filter: None,
        };
        assert_eq!(frame(&mut pane, vec![key(egui::Key::Enter)]), Some(action));
        assert_eq!(frame(&mut pane, vec![]), None);
        // It stays as it is until the machine has it.
        assert_eq!(pane.machine_drafts["cheats"].text, "sxiopo");
        pane.machine_options = vec![text("SXIOPO")];
        assert_eq!(frame(&mut pane, vec![]), None);
        assert_eq!(pane.machine_drafts["cheats"].text, "SXIOPO");
    }

    #[test]
    fn the_bridge_waits_for_an_answer() {
        let mut pc = emu_pc::PcSystem::new();
        pc.set_machine_option("network_card", "Ne2000").unwrap();
        let mut pane = PropertyPane::new();
        pane.machine_options = pc.machine_options();
        pane.bridge_question = Some(("network", "Bridge".into()));
        for _ in 0..3 {
            assert_eq!(frame(&mut pane), None);
        }
        assert!(pane.bridge_question.is_some());
        pane.reset_choices();
        assert!(pane.bridge_question.is_none());
    }

    #[test]
    fn a_preset_is_picked_and_recognized() {
        let mut pc = emu_pc::PcSystem::new();
        let mut pane = PropertyPane::new();
        pane.presets = &PC_PRESETS;
        pane.machine_options = pc.machine_options();
        assert!(pane.chosen_preset().is_none());

        // Nothing happens until the choices are applied.
        for preset in PC_PRESETS.iter().rev() {
            pane.pick_preset(preset);
            assert_eq!(pane.chosen_preset(), Some(preset));
            assert_eq!(frame(&mut pane), None);
        }
        pane.reset_choices();
        assert!(pane.chosen_preset().is_none() && pane.preset_filter.is_none());

        let preset = &PC_PRESETS[6];
        for (id, value) in preset.options() {
            pc.set_machine_option(id, value).unwrap();
        }
        pane.machine_options = pc.machine_options();
        assert_eq!(pane.chosen_preset(), Some(preset));

        // Only the filter is left to set.
        pane.pick_preset(preset);
        let action = PropertyAction::SetMachineOptions {
            changes: Vec::new(),
            filter: Some(preset.filter),
        };
        assert_eq!(frame(&mut pane), Some(action));
        assert_eq!(frame(&mut pane), None);
    }
}

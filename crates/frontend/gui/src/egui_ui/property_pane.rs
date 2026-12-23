//! Right-side property pane with modular sections

use egui::{ScrollArea, Ui};
use emu_atari2600::controller::ControllerKind;
use emu_atari2600::television::Standard;
use emu_core::cpu_8086::CpuModel;
use emu_gb::Model;
use emu_pc::FloppyFormat;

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
    EjectFile(String),                 // Mount point ID
    ConfigureInput,                    // Open input configuration dialog
    SetInputSource(InputConfigSource), // Switch between global/project input config
    SetRenderer(String),               // Switch to specified renderer
    CreateDisk(NewDiskRequest),        // Create a disk image file and mount it
    SetPcConfig {
        // Rebuild the PC with this CPU and memory (restarts it)
        cpu_model: CpuModel,
        memory_kb: u32,
    },
    SetAtari2600Config(Atari2600Config),
    SetGameBoyConfig(GameBoyConfig),
    SetC64Config(crate::c64::Config),
}

/// Hardware of the Game Boy
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct GameBoyConfig {
    /// Without a choice the cartridge decides.
    pub model: Option<Model>,
    /// Model that is emulated now
    pub current: Model,
}

/// Hardware of the Atari 2600 that the user can change. `None` = automatic.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Atari2600Config {
    pub controllers: [Option<ControllerKind>; 2],
    /// Controllers in use
    pub detected: [ControllerKind; 2],
    pub standard: Option<Standard>,
    pub switches: emu_atari2600::Switches,
}

/// What kind of disk image or tape to create
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum NewDiskKind {
    HardDisk {
        size_mb: u32,
    },
    Floppy(FloppyFormat),
    /// Blank cassette tape, which has nothing to choose in the dialog
    Cassette,
    /// Formatted 1541 disk, which has nothing to choose either
    Commodore,
}

/// A disk image the user asked for in the "New disk" dialog
#[derive(Debug, Clone, PartialEq)]
pub struct NewDiskRequest {
    pub mount_id: String,
    pub kind: NewDiskKind,
    /// Partition and format it (FAT16 hard disk / FAT12 floppy)
    pub formatted: bool,
}

/// Hard disk sizes offered in the "New disk" dialog (MB)
const HARD_DISK_SIZES_MB: [u32; 7] = [20, 40, 100, 250, 504, 1024, 2047];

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
fn creatable_disk(mount_id: &str) -> Option<NewDiskKind> {
    match mount_id {
        "HardDrive" => Some(NewDiskKind::HardDisk { size_mb: 504 }),
        "FloppyA" | "FloppyB" => Some(NewDiskKind::Floppy(FloppyFormat::Floppy1_44M)),
        "Tape" => Some(NewDiskKind::Cassette),
        "Disk" => Some(NewDiskKind::Commodore),
        _ => None,
    }
}

pub struct PropertyPane {
    // Machine metrics
    pub fps: f32,
    pub system_name: String,
    /// How the running system is emulated.
    pub emulation: emu_core::emulation::EmulationInfo,
    pub paused: bool,
    pub speed: f32,
    pub cpu_freq_target: Option<f64>,
    pub cpu_freq_actual: Option<f64>,
    pub rendering_backend: String,
    pub available_renderers: Vec<String>,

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
    pub player1_enabled: bool,
    pub player2_enabled: bool,
    pub mouse_enabled: bool,
    pub mouse_sensitivity: f32,
    pub num_gamepads_detected: usize,
    pub num_joysticks_detected: usize,

    // PC-specific settings
    pub pc_cpu_model: Option<CpuModel>,
    pub pc_memory_kb: Option<u32>,
    /// CPU/memory picked in the dropdowns, not yet applied
    pc_cpu_choice: Option<CpuModel>,
    pc_memory_choice: Option<u32>,

    pub atari2600: Option<Atari2600Config>,
    pub gameboy: Option<GameBoyConfig>,
    pub c64: Option<crate::c64::Config>,

    // Mount points
    pub mount_points: Vec<MountPoint>,

    // Pending action
    pending_action: Option<PropertyAction>,

    // Open "New disk" dialog
    new_disk: Option<NewDiskDialog>,

    // Section visibility (controlled by menu)
    pub metrics_visible: bool,
    pub machine_visible: bool,
    pub controller_visible: bool,
    pub mounts_visible: bool,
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
}

/// Switches on the console and what is plugged into it
fn render_c64(ui: &mut Ui, config: &mut crate::c64::Config) {
    use crate::c64::JoystickKeys;
    ui.label("Model:");
    egui::ComboBox::from_id_salt("c64_model")
        .selected_text(config.model.name())
        .show_ui(ui, |ui| {
            for model in emu_c64::Model::ALL {
                ui.selectable_value(&mut config.model, model, model.name());
            }
        })
        .response
        .on_hover_text("Changing this restarts the machine");
    ui.label("Memory expansion:");
    egui::ComboBox::from_id_salt("c64_expansion")
        .selected_text(config.expansion.name())
        .show_ui(ui, |ui| {
            for kind in emu_c64::ExpansionKind::ALL {
                ui.selectable_value(&mut config.expansion, kind, kind.name());
            }
        })
        .response
        .on_hover_text("Changing this restarts the machine");

    ui.label("First joystick in:");
    ui.horizontal(|ui| {
        ui.selectable_value(&mut config.input.swapped, false, "Port 2");
        ui.selectable_value(&mut config.input.swapped, true, "Port 1");
    });
    ui.label("Keys bound to the joystick:");
    ui.horizontal(|ui| {
        for keys in JoystickKeys::ALL {
            ui.selectable_value(&mut config.input.keys, keys, keys.name());
        }
    })
    .response
    .on_hover_text("Automatic: they type while BASIC waits for a line, and steer otherwise");
    if config.has_freeze_button {
        config.freeze = ui
            .button("Freeze")
            .on_hover_text("The button on the cartridge")
            .clicked();
    }
}

fn render_gameboy(ui: &mut Ui, config: &mut GameBoyConfig) {
    let automatic = format!("Automatic ({})", config.current.name());
    ui.label("Model:");
    egui::ComboBox::from_id_salt("gameboy_model")
        .selected_text(config.model.map_or(automatic, |m| m.name().to_string()))
        .show_ui(ui, |ui| {
            ui.selectable_value(&mut config.model, None, "Automatic");
            for model in Model::ALL {
                ui.selectable_value(&mut config.model, Some(model), model.name());
            }
        })
        .response
        .on_hover_text("Changing this restarts the console");
}

fn render_atari2600(ui: &mut Ui, config: &mut Atari2600Config) {
    for (port, name) in ["Left controller:", "Right controller:"].iter().enumerate() {
        let automatic = format!("Automatic ({})", config.detected[port].name());
        let choice = &mut config.controllers[port];
        ui.label(*name);
        egui::ComboBox::from_id_salt(("atari2600_controller", port))
            .selected_text(choice.map_or(automatic, |kind| kind.name().to_string()))
            .show_ui(ui, |ui| {
                ui.selectable_value(choice, None, "Automatic");
                for kind in ControllerKind::ALL {
                    ui.selectable_value(choice, Some(kind), kind.name());
                }
            });
    }

    ui.label("Television:");
    let standards = [
        (None, "Automatic"),
        (Some(Standard::Ntsc), "NTSC"),
        (Some(Standard::Pal), "PAL"),
    ];
    let selected = standards.iter().find(|(s, _)| *s == config.standard);
    egui::ComboBox::from_id_salt("atari2600_standard")
        .selected_text(selected.map_or("", |(_, name)| name))
        .show_ui(ui, |ui| {
            for (standard, name) in standards {
                ui.selectable_value(&mut config.standard, standard, name);
            }
        })
        .response
        .on_hover_text("Changing this restarts the console");

    let switches = &mut config.switches;
    ui.checkbox(&mut switches.difficulty_a[0], "Left difficulty A (hard)");
    ui.checkbox(&mut switches.difficulty_a[1], "Right difficulty A (hard)");
    ui.checkbox(&mut switches.black_and_white, "Black and white TV");
}

impl PropertyPane {
    pub fn new() -> Self {
        Self {
            fps: 0.0,
            system_name: String::new(),
            emulation: emu_core::emulation::EmulationInfo::default(),
            paused: false,
            speed: 1.0,
            cpu_freq_target: None,
            cpu_freq_actual: None,
            rendering_backend: "Software".to_string(),
            available_renderers: vec!["Software".to_string()],
            fps_history: Vec::with_capacity(60),
            target_fps: 60.0,
            pc_bda_values: None,
            emulation_speed_percent: 100,
            input_config_source: InputConfigSource::Global,
            player1_enabled: true,
            player2_enabled: false,
            mouse_enabled: true,
            mouse_sensitivity: 1.0,
            num_gamepads_detected: 0,
            num_joysticks_detected: 0,
            pc_cpu_model: None,
            pc_memory_kb: None,
            pc_cpu_choice: None,
            pc_memory_choice: None,
            atari2600: None,
            gameboy: None,
            c64: None,
            mount_points: Vec::new(),
            metrics_visible: false,
            machine_visible: false,
            controller_visible: false,
            mounts_visible: false,
            pending_action: None,
            new_disk: None,
        }
    }

    /// Check if any section is visible
    pub fn any_section_visible(&self) -> bool {
        self.metrics_visible
            || self.machine_visible
            || self.controller_visible
            || self.mounts_visible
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

    pub fn ui(&mut self, ui: &mut Ui) {
        ScrollArea::vertical()
            .auto_shrink([false; 2])
            .show(ui, |ui| {
                // Machine Metrics section
                if self.metrics_visible {
                    egui::CollapsingHeader::new(egui::RichText::new("📊 Metrics").strong())
                        .default_open(true)
                        .show(ui, |ui| {
                            self.render_metrics(ui);
                        });
                    ui.add_space(5.0);
                }

                // Machine (hardware configuration) section
                if self.machine_visible {
                    egui::CollapsingHeader::new(egui::RichText::new("🖥 Machine").strong())
                        .default_open(true)
                        .show(ui, |ui| {
                            self.render_machine(ui);
                        });
                    ui.add_space(5.0);
                }

                // Controller Settings section
                if self.controller_visible {
                    egui::CollapsingHeader::new(
                        egui::RichText::new("🎮 Controller Settings").strong(),
                    )
                    .default_open(true)
                    .show(ui, |ui| {
                        self.render_controller_settings(ui);
                    });
                    ui.add_space(5.0);
                }

                // Mount Points section
                if self.mounts_visible {
                    egui::CollapsingHeader::new(egui::RichText::new("💿 Mount Points").strong())
                        .default_open(true)
                        .show(ui, |ui| {
                            self.render_mount_points(ui);
                        });
                }

                // Show message if no sections visible
                if !self.any_section_visible() {
                    ui.vertical_centered(|ui| {
                        ui.add_space(20.0);
                        ui.label(egui::RichText::new("No panels visible").weak().italics());
                        ui.add_space(5.0);
                        ui.label(
                            egui::RichText::new("Use View menu to show panels")
                                .weak()
                                .small(),
                        );
                    });
                }
            });
    }

    fn render_metrics(&mut self, ui: &mut Ui) {
        ui.add_space(3.0);

        // FPS display with visual indicator
        ui.horizontal(|ui| {
            ui.label("FPS:");
            let fps_color = if self.fps >= self.target_fps * 0.95 {
                egui::Color32::from_rgb(0, 200, 0)
            } else if self.fps >= self.target_fps * 0.8 {
                egui::Color32::from_rgb(255, 200, 0)
            } else {
                egui::Color32::from_rgb(200, 0, 0)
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
                painter.rect_filled(rect, 2.0, Color32::from_rgb(20, 20, 20));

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
                        Stroke::new(2.0_f32, Color32::from_rgb(0, 220, 0)),
                    ));
                }

                if max_fps > self.target_fps {
                    let normalized_target = (self.target_fps - min_fps) / (max_fps - min_fps);
                    let y_target = rect.bottom() - normalized_target * rect.height();
                    painter.line_segment(
                        [pos2(rect.left(), y_target), pos2(rect.right(), y_target)],
                        Stroke::new(1.0_f32, Color32::from_rgb(120, 120, 120)),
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
            ui.colored_label(egui::Color32::YELLOW, "⏸ PAUSED");
        } else if self.speed != 1.0 {
            ui.add_space(3.0);
            ui.colored_label(
                egui::Color32::YELLOW,
                format!("⏩ {}%", (self.speed * 100.0) as u32),
            );
        }

        if let Some(target_freq) = self.cpu_freq_target {
            ui.add_space(3.0);
            ui.horizontal(|ui| {
                ui.label("CPU Target:");
                ui.label(format!("{:.2} MHz", target_freq));
            });
        }

        // Renderer selection
        ui.add_space(5.0);
        ui.horizontal(|ui| {
            ui.label("Renderer:");
        });
        let current_renderer = self.rendering_backend.clone();
        egui::ComboBox::from_id_salt("renderer_select")
            .selected_text(&self.rendering_backend)
            .show_ui(ui, |ui| {
                for renderer in &self.available_renderers {
                    if ui
                        .selectable_value(&mut self.rendering_backend, renderer.clone(), renderer)
                        .clicked()
                        && renderer != &current_renderer
                    {
                        self.pending_action = Some(PropertyAction::SetRenderer(renderer.clone()));
                    }
                }
            });

        // PC-specific BDA values
        if let Some(ref bda) = self.pc_bda_values {
            ui.add_space(8.0);
            ui.separator();
            ui.add_space(5.0);
            ui.label(egui::RichText::new("💾 BIOS Data Area").strong());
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
        self.pc_cpu_choice = None;
        self.pc_memory_choice = None;
    }

    /// CPU and memory: pick, then apply (the PC restarts, like a real one
    /// after a hardware change; disks stay inserted)
    fn render_machine(&mut self, ui: &mut Ui) {
        ui.add_space(3.0);
        // PC-specific settings: pick CPU and memory, then apply (the PC
        // restarts, like a real one after a hardware change)
        if let (Some(cpu), Some(memory_kb)) = (self.pc_cpu_model, self.pc_memory_kb) {
            let cpu_choice = self.pc_cpu_choice.get_or_insert(cpu);
            ui.label("CPU Model:");
            egui::ComboBox::from_id_salt("cpu_model_select")
                .selected_text(cpu_choice.name())
                .show_ui(ui, |ui| {
                    for model in CpuModel::ALL {
                        ui.selectable_value(cpu_choice, model, model.name());
                    }
                });

            let memory_choice = self.pc_memory_choice.get_or_insert(memory_kb);
            ui.label("Memory:");
            egui::ComboBox::from_id_salt("memory_select")
                .selected_text(memory_label(*memory_choice))
                .show_ui(ui, |ui| {
                    for kb in emu_pc::PcSystem::MEMORY_SIZES_KB {
                        ui.selectable_value(memory_choice, kb, memory_label(kb));
                    }
                });

            let (cpu_choice, memory_choice) = (*cpu_choice, *memory_choice);
            if cpu_choice != cpu || memory_choice != memory_kb {
                ui.horizontal(|ui| {
                    if ui
                        .button("Apply and restart")
                        .on_hover_text(
                            "Restart the PC with this CPU and memory. Disks stay inserted.",
                        )
                        .clicked()
                    {
                        self.pending_action = Some(PropertyAction::SetPcConfig {
                            cpu_model: cpu_choice,
                            memory_kb: memory_choice,
                        });
                        self.pc_cpu_choice = None;
                        self.pc_memory_choice = None;
                    }
                    if ui.button("Cancel").clicked() {
                        self.pc_cpu_choice = None;
                        self.pc_memory_choice = None;
                    }
                });
            }
        } else {
            self.pc_cpu_choice = None;
            self.pc_memory_choice = None;
            if let Some(config) = self.atari2600 {
                let mut changed = config;
                render_atari2600(ui, &mut changed);
                if changed != config {
                    self.pending_action = Some(PropertyAction::SetAtari2600Config(changed));
                }
            } else if let Some(config) = self.gameboy {
                let mut changed = config;
                render_gameboy(ui, &mut changed);
                if changed != config {
                    self.pending_action = Some(PropertyAction::SetGameBoyConfig(changed));
                }
            } else if let Some(config) = self.c64 {
                let mut changed = config;
                render_c64(ui, &mut changed);
                if changed != config {
                    self.pending_action = Some(PropertyAction::SetC64Config(changed));
                }
            } else {
                ui.label(egui::RichText::new("No configurable hardware for this system").italics());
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

        // Player configuration
        ui.add_space(8.0);
        ui.checkbox(&mut self.player1_enabled, "Player 1 Enabled");
        ui.checkbox(&mut self.player2_enabled, "Player 2 Enabled");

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
            .on_hover_text("Open detailed input configuration dialog")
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
                ui.horizontal(|ui| {
                    ui.label(egui::RichText::new(format!("{}:", mount.name)).strong());
                    if let Some(ref file) = mount.mounted_file {
                        let filename = std::path::Path::new(file)
                            .file_name()
                            .and_then(|n| n.to_str())
                            .unwrap_or(file);
                        ui.label(filename).on_hover_text(file);
                        if ui
                            .button("Eject")
                            .on_hover_text(format!("Unmount {} from {}", filename, mount.name))
                            .clicked()
                        {
                            self.pending_action = Some(PropertyAction::EjectFile(mount.id.clone()));
                        }
                    } else {
                        if ui
                            .button("Mount...")
                            .on_hover_text(format!("Load a file to mount in {}", mount.name))
                            .clicked()
                        {
                            self.pending_action = Some(PropertyAction::MountFile(mount.id.clone()));
                        }
                        if let Some(kind) = creatable_disk(&mount.id) {
                            if ui
                                .button("New...")
                                .on_hover_text(format!(
                                    "Create a new, ready-to-use image in {}",
                                    mount.name
                                ))
                                .clicked()
                            {
                                let request = NewDiskRequest {
                                    mount_id: mount.id.clone(),
                                    kind,
                                    formatted: true,
                                };
                                if matches!(kind, NewDiskKind::Cassette | NewDiskKind::Commodore) {
                                    self.pending_action = Some(PropertyAction::CreateDisk(request));
                                } else {
                                    self.new_disk = Some(NewDiskDialog {
                                        mount_name: mount.name.clone(),
                                        request,
                                    });
                                }
                            }
                        }
                    }
                });
                ui.add_space(2.0);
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
                        ui.checkbox(&mut req.formatted, "Partition and format (FAT16)")
                            .on_hover_text(
                                "Ready to use as C: right away: one active FAT16 partition, \
                                 like FDISK + FORMAT. Untick for a blank disk.",
                            );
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
                    NewDiskKind::Cassette | NewDiskKind::Commodore => {}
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

fn memory_label(kb: u32) -> String {
    if kb >= 1024 {
        format!("{} MB", kb / 1024)
    } else {
        format!("{} KB", kb)
    }
}

fn size_label(mb: u32) -> String {
    match mb {
        504 => "504 MB (recommended for Windows 95)".to_string(),
        mb if mb >= 1024 => format!("{:.1} GB", mb as f32 / 1024.0),
        mb => format!("{} MB", mb),
    }
}

impl Default for PropertyPane {
    fn default() -> Self {
        Self::new()
    }
}

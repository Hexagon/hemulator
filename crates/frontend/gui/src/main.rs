mod archive;
mod atari2600_input;
mod audio_out;
mod c64;
#[cfg(test)]
mod compatibility;
mod crash;
pub mod display_filter;
pub mod egui_ui;
mod frame_pacing;
mod hemu_project;
pub mod input;
pub mod input_mapper;
mod loader;
mod machine;
mod media;
mod new_pc;
mod package;
mod pc_presets;
mod project;
pub mod rom_detect; // Made public so egui_ui can use rom_detect::SystemType (ROM type metadata for the UI)
mod save_state;
pub mod screen;
mod settings;
pub mod shortcuts;
mod storage;
mod system_adapter;
pub mod window_backend;

use egui_ui::EguiApp;
use emu_core::{types::Frame, System};
use media::{flush_disk_images, MediaFiles};
use rodio::DeviceSinkBuilder;
use rom_detect::SystemType;
use save_state::GameSaves;
use settings::Settings;
use std::borrow::Cow;
use std::collections::{BTreeMap, HashMap, HashSet};
use std::env;
use std::fs;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};
use window_backend::{string_to_key, Key, Sdl2EguiBackend, WindowBackend};

/// Runtime state for tracking currently loaded project and mounts
struct RuntimeState {
    /// Currently loaded .hemu project file path (if any)
    current_project_path: Option<PathBuf>,
    /// What the project had for the options that were turned off when it was
    /// opened, because the user has not let it reach the local network
    closed_local_network: machine::Values,
    /// Current mount points (mount_id -> file_path)
    /// This is runtime-only and not persisted to config.json
    current_mounts: HashMap<String, String>,
    /// Project-specific input override (when using per-project config)
    /// None means using global config.json settings
    input_override: Option<settings::InputConfig>,
    /// How keyboard and controllers are connected to a C64
    c64_input: c64::InputConfig,
    /// Filter of the open project, instead of the one in config.json
    display_filter: Option<display_filter::DisplayFilter>,
    /// Files of the open project that could not be mounted. They are kept when
    /// it is saved.
    missing_mounts: BTreeMap<String, String>,
    /// Files that could not be saved while running
    failed_saves: HashSet<String>,
    /// The system reported an error, and the user has done nothing about it yet
    stopped: bool,
}

impl RuntimeState {
    #[allow(dead_code)]
    fn new() -> Self {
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

    #[allow(dead_code)]
    fn set_mount(&mut self, mount_id: String, path: String) {
        self.failed_saves.remove(&path);
        if !project::is_own_save(&path) {
            self.missing_mounts.remove(&mount_id);
        }
        self.current_mounts.insert(mount_id, path);
    }

    /// Forget the files of media that are no longer in the system.
    fn drop_unmounted(&mut self, sys: &EmulatorSystem) {
        self.current_mounts.retain(|id, _| sys.is_mounted(id));
    }

    #[allow(dead_code)]
    fn get_mount(&self, mount_id: &str) -> Option<&String> {
        self.current_mounts.get(mount_id)
    }

    /// Forget the media and the project of the last system.
    fn clear_mounts(&mut self) {
        self.current_mounts.clear();
        self.leave_project();
    }

    /// What runs from now on does not belong to the open project.
    fn leave_project(&mut self) {
        self.current_project_path = None;
        self.closed_local_network.clear();
        self.input_override = None;
        self.display_filter = None;
        self.missing_mounts.clear();
    }

    /// Input settings in use
    fn input<'a>(&'a self, settings: &'a Settings) -> &'a settings::InputConfig {
        self.input_override.as_ref().unwrap_or(&settings.input)
    }

    /// Display filter in use
    fn display_filter(&self, settings: &Settings) -> display_filter::DisplayFilter {
        self.display_filter.unwrap_or(settings.display_filter)
    }
}

// System wrapper enum to support multiple emulated systems
// Box large variants to prevent stack overflow
#[allow(clippy::upper_case_acronyms)]
enum EmulatorSystem {
    NES(Box<emu_nes::NesSystem>),
    GameBoy(Box<emu_gb::GbSystem>),
    GBA(Box<hemu_gba::GbaSystem>),
    Atari2600(Box<emu_atari2600::Atari2600System>),
    PC(Box<emu_pc::PcSystem>),
    SNES(Box<emu_snes::SnesSystem>),
    N64(Box<emu_n64::N64System>),
    SMS(Box<emu_sms::SmsSystem>),
    Chip8(Box<emu_chip8::Chip8System>),
    ColecoVision(Box<emu_colecovision::ColecoVisionSystem>),
    SG1000(Box<emu_sg1000::Sg1000System>),
    MSX(Box<emu_msx::MsxSystem>),
    PS1(Box<emu_ps1::Ps1System>),
    Saturn(Box<emu_saturn::SaturnSystem>),
    GameAndWatch(Box<emu_gameandwatch::GameAndWatchSystem>),
    NDS(Box<emu_nds::NdsSystem>),
    Atari5200(Box<emu_atari5200::Atari5200System>),
    Atari800(Box<emu_atari800::Atari800System>),
    Atari7800(Box<emu_atari7800::Atari7800System>),
    MegaDrive(Box<emu_megadrive::MegaDriveSystem>),
    PcEngine(Box<emu_pcengine::PcEngineSystem>),
    C64(Box<emu_c64::C64System>),
}

#[allow(dead_code)]
impl EmulatorSystem {
    fn step_frame(&mut self) -> Result<Frame, Box<dyn std::error::Error>> {
        match self {
            EmulatorSystem::NES(sys) => sys
                .step_frame()
                .map_err(|e| Box::new(e) as Box<dyn std::error::Error>),
            EmulatorSystem::GameBoy(sys) => sys
                .step_frame()
                .map_err(|e| Box::new(e) as Box<dyn std::error::Error>),
            EmulatorSystem::GBA(sys) => sys
                .step_frame()
                .map_err(|e| Box::new(e) as Box<dyn std::error::Error>),
            EmulatorSystem::Atari2600(sys) => sys
                .step_frame()
                .map_err(|e| Box::new(e) as Box<dyn std::error::Error>),
            EmulatorSystem::PC(sys) => sys
                .step_frame()
                .map_err(|e| Box::new(e) as Box<dyn std::error::Error>),
            EmulatorSystem::SNES(sys) => sys
                .step_frame()
                .map_err(|e| Box::new(e) as Box<dyn std::error::Error>),
            EmulatorSystem::N64(sys) => sys
                .step_frame()
                .map_err(|e| Box::new(e) as Box<dyn std::error::Error>),
            EmulatorSystem::SMS(sys) => sys
                .step_frame()
                .map_err(|e| Box::new(e) as Box<dyn std::error::Error>),
            EmulatorSystem::Chip8(sys) => sys
                .step_frame()
                .map_err(|e| Box::new(e) as Box<dyn std::error::Error>),
            EmulatorSystem::ColecoVision(sys) => sys
                .step_frame()
                .map_err(|e| Box::new(e) as Box<dyn std::error::Error>),
            EmulatorSystem::SG1000(sys) => sys
                .step_frame()
                .map_err(|e| Box::new(e) as Box<dyn std::error::Error>),
            EmulatorSystem::MSX(sys) => sys
                .step_frame()
                .map_err(|e| Box::new(e) as Box<dyn std::error::Error>),
            EmulatorSystem::PS1(sys) => sys
                .step_frame()
                .map_err(|e| Box::new(e) as Box<dyn std::error::Error>),
            EmulatorSystem::Saturn(sys) => sys
                .step_frame()
                .map_err(|e| Box::new(e) as Box<dyn std::error::Error>),
            EmulatorSystem::GameAndWatch(sys) => sys
                .step_frame()
                .map_err(|e| Box::new(e) as Box<dyn std::error::Error>),
            EmulatorSystem::NDS(sys) => sys
                .step_frame()
                .map_err(|e| Box::new(e) as Box<dyn std::error::Error>),
            EmulatorSystem::Atari5200(sys) => sys
                .step_frame()
                .map_err(|e| Box::new(e) as Box<dyn std::error::Error>),
            EmulatorSystem::Atari800(sys) => sys
                .step_frame()
                .map_err(|e| Box::new(e) as Box<dyn std::error::Error>),
            EmulatorSystem::Atari7800(sys) => sys
                .step_frame()
                .map_err(|e| Box::new(e) as Box<dyn std::error::Error>),
            EmulatorSystem::MegaDrive(sys) => sys
                .step_frame()
                .map_err(|e| Box::new(e) as Box<dyn std::error::Error>),
            EmulatorSystem::PcEngine(sys) => sys
                .step_frame()
                .map_err(|e| Box::new(e) as Box<dyn std::error::Error>),
            EmulatorSystem::C64(sys) => sys
                .step_frame()
                .map_err(|e| Box::new(e) as Box<dyn std::error::Error>),
        }
    }

    fn reset(&mut self) {
        match self {
            EmulatorSystem::NES(sys) => sys.reset(),
            EmulatorSystem::GameBoy(sys) => sys.reset(),
            EmulatorSystem::GBA(sys) => sys.reset(),
            EmulatorSystem::Atari2600(sys) => sys.reset(),
            EmulatorSystem::PC(sys) => sys.reset(),
            EmulatorSystem::SNES(sys) => sys.reset(),
            EmulatorSystem::N64(sys) => sys.reset(),
            EmulatorSystem::SMS(sys) => sys.reset(),
            EmulatorSystem::Chip8(sys) => sys.reset(),
            EmulatorSystem::ColecoVision(sys) => sys.reset(),
            EmulatorSystem::SG1000(sys) => sys.reset(),
            EmulatorSystem::MSX(sys) => sys.reset(),
            EmulatorSystem::PS1(sys) => sys.reset(),
            EmulatorSystem::Saturn(sys) => sys.reset(),
            EmulatorSystem::GameAndWatch(sys) => sys.reset(),
            EmulatorSystem::NDS(sys) => sys.reset(),
            EmulatorSystem::Atari5200(sys) => sys.reset(),
            EmulatorSystem::Atari800(sys) => sys.reset(),
            EmulatorSystem::Atari7800(sys) => sys.reset(),
            EmulatorSystem::MegaDrive(sys) => sys.reset(),
            EmulatorSystem::PcEngine(sys) => sys.reset(),
            EmulatorSystem::C64(sys) => sys.reset(),
        }
    }

    fn debugger(&self) -> Option<&dyn emu_core::debug::Debugger> {
        match self {
            EmulatorSystem::NES(sys) => sys.debugger(),
            EmulatorSystem::GameBoy(sys) => sys.debugger(),
            EmulatorSystem::GBA(sys) => sys.debugger(),
            EmulatorSystem::Atari2600(sys) => sys.debugger(),
            EmulatorSystem::PC(sys) => sys.debugger(),
            EmulatorSystem::SNES(sys) => sys.debugger(),
            EmulatorSystem::N64(sys) => sys.debugger(),
            EmulatorSystem::SMS(sys) => sys.debugger(),
            EmulatorSystem::Chip8(sys) => sys.debugger(),
            EmulatorSystem::ColecoVision(sys) => sys.debugger(),
            EmulatorSystem::SG1000(sys) => sys.debugger(),
            EmulatorSystem::MSX(sys) => sys.debugger(),
            EmulatorSystem::PS1(sys) => sys.debugger(),
            EmulatorSystem::Saturn(sys) => sys.debugger(),
            EmulatorSystem::GameAndWatch(sys) => sys.debugger(),
            EmulatorSystem::NDS(sys) => sys.debugger(),
            EmulatorSystem::Atari5200(sys) => sys.debugger(),
            EmulatorSystem::Atari800(sys) => sys.debugger(),
            EmulatorSystem::Atari7800(sys) => sys.debugger(),
            EmulatorSystem::MegaDrive(sys) => sys.debugger(),
            EmulatorSystem::PcEngine(sys) => sys.debugger(),
            EmulatorSystem::C64(_) => None,
        }
    }

    fn get_total_cycles(&self) -> u64 {
        match self {
            EmulatorSystem::NES(sys) => sys.get_total_cycles(),
            EmulatorSystem::GameBoy(sys) => sys.get_total_cycles(),
            EmulatorSystem::GBA(sys) => sys.get_total_cycles(),
            EmulatorSystem::Atari2600(sys) => sys.get_total_cycles(),
            EmulatorSystem::PC(sys) => sys.get_total_cycles(),
            EmulatorSystem::SNES(sys) => sys.get_total_cycles(),
            EmulatorSystem::N64(sys) => sys.get_total_cycles(),
            EmulatorSystem::SMS(sys) => sys.get_total_cycles(),
            EmulatorSystem::Chip8(sys) => sys.get_total_cycles(),
            EmulatorSystem::ColecoVision(sys) => sys.get_total_cycles(),
            EmulatorSystem::SG1000(sys) => sys.get_total_cycles(),
            EmulatorSystem::MSX(sys) => sys.get_total_cycles(),
            EmulatorSystem::PS1(sys) => sys.get_total_cycles(),
            EmulatorSystem::Saturn(sys) => sys.get_total_cycles(),
            EmulatorSystem::GameAndWatch(sys) => sys.get_total_cycles(),
            EmulatorSystem::NDS(sys) => sys.get_total_cycles(),
            EmulatorSystem::Atari5200(sys) => sys.get_total_cycles(),
            EmulatorSystem::Atari800(sys) => sys.get_total_cycles(),
            EmulatorSystem::Atari7800(sys) => sys.get_total_cycles(),
            EmulatorSystem::MegaDrive(sys) => sys.get_total_cycles(),
            EmulatorSystem::PcEngine(sys) => sys.get_total_cycles(),
            EmulatorSystem::C64(sys) => sys.get_total_cycles(),
        }
    }

    /// Mount media that was read from `path`, which can be in a zip archive.
    /// Disc images for systems with a CD drive are opened by path (CUE sheets reference other files and
    /// large images are read lazily); everything else goes through `mount`.
    fn mount_file(
        &mut self,
        mount_point_id: &str,
        data: &[u8],
        path: &std::path::Path,
    ) -> Result<(), Box<dyn std::error::Error>> {
        if let EmulatorSystem::PS1(sys) = self {
            let is_exe = data.len() >= 8 && &data[0..8] == b"PS-X EXE";
            if mount_point_id == "disc" && !is_exe {
                sys.insert_disc(archive::open_disc(path, data)?);
                return Ok(());
            }
        }
        if let (EmulatorSystem::Saturn(sys), "disc") = (&mut *self, mount_point_id) {
            sys.insert_disc(archive::open_disc(path, data)?);
            return Ok(());
        }
        if let (EmulatorSystem::PcEngine(sys), "disc") = (&mut *self, mount_point_id) {
            sys.insert_disc(archive::open_disc(path, data)?);
            return Ok(());
        }
        if let (EmulatorSystem::PC(sys), "CDROM") = (&mut *self, mount_point_id) {
            sys.insert_disc(archive::open_disc(path, data)?);
            return Ok(());
        }
        if mount_point_id.eq_ignore_ascii_case("cartridge") && loader::is_european(path) {
            match self {
                EmulatorSystem::SMS(sys) => return Ok(sys.mount_european_cartridge(data)?),
                EmulatorSystem::NES(sys) => return Ok(sys.mount_european_cartridge(data)?),
                EmulatorSystem::Atari7800(sys) => return Ok(sys.mount_european_cartridge(data)?),
                _ => {}
            }
        }
        let is_supergrafx = path
            .extension()
            .is_some_and(|extension| extension.eq_ignore_ascii_case("sgx"));
        if let (EmulatorSystem::PcEngine(sys), "Cartridge", true) =
            (&mut *self, mount_point_id, is_supergrafx)
        {
            return Ok(sys.mount_supergrafx_card(data)?);
        }
        self.mount(mount_point_id, data)
    }

    #[allow(dead_code)]
    fn mount(
        &mut self,
        mount_point_id: &str,
        data: &[u8],
    ) -> Result<(), Box<dyn std::error::Error>> {
        match self {
            EmulatorSystem::NES(sys) => sys
                .mount(mount_point_id, data)
                .map_err(|e| Box::new(e) as Box<dyn std::error::Error>),
            EmulatorSystem::GameBoy(sys) => sys
                .mount(mount_point_id, data)
                .map_err(|e| Box::new(e) as Box<dyn std::error::Error>),
            EmulatorSystem::GBA(sys) => sys
                .mount(mount_point_id, data)
                .map_err(|e| Box::new(e) as Box<dyn std::error::Error>),
            EmulatorSystem::Atari2600(sys) => sys
                .mount(mount_point_id, data)
                .map_err(|e| Box::new(e) as Box<dyn std::error::Error>),
            EmulatorSystem::PC(sys) => sys
                .mount(mount_point_id, data)
                .map_err(|e| Box::new(e) as Box<dyn std::error::Error>),
            EmulatorSystem::SNES(sys) => sys
                .mount(mount_point_id, data)
                .map_err(|e| Box::new(e) as Box<dyn std::error::Error>),
            EmulatorSystem::N64(sys) => sys
                .mount(mount_point_id, data)
                .map_err(|e| Box::new(e) as Box<dyn std::error::Error>),
            EmulatorSystem::SMS(sys) => sys
                .mount(mount_point_id, data)
                .map_err(|e| Box::new(e) as Box<dyn std::error::Error>),
            EmulatorSystem::Chip8(sys) => sys
                .mount(mount_point_id, data)
                .map_err(|e| Box::new(e) as Box<dyn std::error::Error>),
            EmulatorSystem::ColecoVision(sys) => sys
                .mount(mount_point_id, data)
                .map_err(|e| Box::new(e) as Box<dyn std::error::Error>),
            EmulatorSystem::SG1000(sys) => sys
                .mount(mount_point_id, data)
                .map_err(|e| Box::new(e) as Box<dyn std::error::Error>),
            EmulatorSystem::MSX(sys) => sys
                .mount(mount_point_id, data)
                .map_err(|e| Box::new(e) as Box<dyn std::error::Error>),
            EmulatorSystem::PS1(sys) => sys
                .mount(mount_point_id, data)
                .map_err(|e| Box::new(e) as Box<dyn std::error::Error>),
            EmulatorSystem::Saturn(sys) => sys
                .mount(mount_point_id, data)
                .map_err(|e| Box::new(e) as Box<dyn std::error::Error>),
            EmulatorSystem::GameAndWatch(sys) => sys
                .mount(mount_point_id, data)
                .map_err(|e| Box::new(e) as Box<dyn std::error::Error>),
            EmulatorSystem::NDS(sys) => sys
                .mount(mount_point_id, data)
                .map_err(|e| Box::new(e) as Box<dyn std::error::Error>),
            EmulatorSystem::Atari5200(sys) => sys
                .mount(mount_point_id, data)
                .map_err(|e| Box::new(e) as Box<dyn std::error::Error>),
            EmulatorSystem::Atari800(sys) => sys
                .mount(mount_point_id, data)
                .map_err(|e| Box::new(e) as Box<dyn std::error::Error>),
            EmulatorSystem::Atari7800(sys) => sys
                .mount(mount_point_id, data)
                .map_err(|e| Box::new(e) as Box<dyn std::error::Error>),
            EmulatorSystem::MegaDrive(sys) => sys
                .mount(mount_point_id, data)
                .map_err(|e| Box::new(e) as Box<dyn std::error::Error>),
            EmulatorSystem::PcEngine(sys) => sys
                .mount(mount_point_id, data)
                .map_err(|e| Box::new(e) as Box<dyn std::error::Error>),
            EmulatorSystem::C64(sys) => sys
                .mount(mount_point_id, data)
                .map_err(|e| Box::new(e) as Box<dyn std::error::Error>),
        }
    }

    #[allow(dead_code)]
    fn mount_points(&self) -> Vec<emu_core::MountPointInfo> {
        match self {
            EmulatorSystem::NES(sys) => sys.mount_points(),
            EmulatorSystem::GameBoy(sys) => sys.mount_points(),
            EmulatorSystem::GBA(sys) => sys.mount_points(),
            EmulatorSystem::Atari2600(sys) => sys.mount_points(),
            EmulatorSystem::PC(sys) => sys.mount_points(),
            EmulatorSystem::SNES(sys) => sys.mount_points(),
            EmulatorSystem::N64(sys) => sys.mount_points(),
            EmulatorSystem::SMS(sys) => sys.mount_points(),
            EmulatorSystem::Chip8(sys) => sys.mount_points(),
            EmulatorSystem::ColecoVision(sys) => sys.mount_points(),
            EmulatorSystem::SG1000(sys) => sys.mount_points(),
            EmulatorSystem::MSX(sys) => sys.mount_points(),
            EmulatorSystem::PS1(sys) => sys.mount_points(),
            EmulatorSystem::Saturn(sys) => sys.mount_points(),
            EmulatorSystem::GameAndWatch(sys) => sys.mount_points(),
            EmulatorSystem::NDS(sys) => sys.mount_points(),
            EmulatorSystem::Atari5200(sys) => sys.mount_points(),
            EmulatorSystem::Atari800(sys) => sys.mount_points(),
            EmulatorSystem::Atari7800(sys) => sys.mount_points(),
            EmulatorSystem::MegaDrive(sys) => sys.mount_points(),
            EmulatorSystem::PcEngine(sys) => sys.mount_points(),
            EmulatorSystem::C64(sys) => sys.mount_points(),
        }
    }

    #[allow(dead_code)]
    fn unmount(&mut self, mount_point_id: &str) -> Result<(), Box<dyn std::error::Error>> {
        match self {
            EmulatorSystem::NES(sys) => sys
                .unmount(mount_point_id)
                .map_err(|e| Box::new(e) as Box<dyn std::error::Error>),
            EmulatorSystem::GameBoy(sys) => sys
                .unmount(mount_point_id)
                .map_err(|e| Box::new(e) as Box<dyn std::error::Error>),
            EmulatorSystem::GBA(sys) => sys
                .unmount(mount_point_id)
                .map_err(|e| Box::new(e) as Box<dyn std::error::Error>),
            EmulatorSystem::Atari2600(sys) => sys
                .unmount(mount_point_id)
                .map_err(|e| Box::new(e) as Box<dyn std::error::Error>),
            EmulatorSystem::PC(sys) => sys
                .unmount(mount_point_id)
                .map_err(|e| Box::new(e) as Box<dyn std::error::Error>),
            EmulatorSystem::SNES(sys) => sys
                .unmount(mount_point_id)
                .map_err(|e| Box::new(e) as Box<dyn std::error::Error>),
            EmulatorSystem::N64(sys) => sys
                .unmount(mount_point_id)
                .map_err(|e| Box::new(e) as Box<dyn std::error::Error>),
            EmulatorSystem::SMS(sys) => sys
                .unmount(mount_point_id)
                .map_err(|e| Box::new(e) as Box<dyn std::error::Error>),
            EmulatorSystem::Chip8(sys) => sys
                .unmount(mount_point_id)
                .map_err(|e| Box::new(e) as Box<dyn std::error::Error>),
            EmulatorSystem::ColecoVision(sys) => sys
                .unmount(mount_point_id)
                .map_err(|e| Box::new(e) as Box<dyn std::error::Error>),
            EmulatorSystem::SG1000(sys) => sys
                .unmount(mount_point_id)
                .map_err(|e| Box::new(e) as Box<dyn std::error::Error>),
            EmulatorSystem::MSX(sys) => sys
                .unmount(mount_point_id)
                .map_err(|e| Box::new(e) as Box<dyn std::error::Error>),
            EmulatorSystem::PS1(sys) => sys
                .unmount(mount_point_id)
                .map_err(|e| Box::new(e) as Box<dyn std::error::Error>),
            EmulatorSystem::Saturn(sys) => sys
                .unmount(mount_point_id)
                .map_err(|e| Box::new(e) as Box<dyn std::error::Error>),
            EmulatorSystem::GameAndWatch(sys) => sys
                .unmount(mount_point_id)
                .map_err(|e| Box::new(e) as Box<dyn std::error::Error>),
            EmulatorSystem::NDS(sys) => sys
                .unmount(mount_point_id)
                .map_err(|e| Box::new(e) as Box<dyn std::error::Error>),
            EmulatorSystem::Atari5200(sys) => sys
                .unmount(mount_point_id)
                .map_err(|e| Box::new(e) as Box<dyn std::error::Error>),
            EmulatorSystem::Atari800(sys) => sys
                .unmount(mount_point_id)
                .map_err(|e| Box::new(e) as Box<dyn std::error::Error>),
            EmulatorSystem::Atari7800(sys) => sys
                .unmount(mount_point_id)
                .map_err(|e| Box::new(e) as Box<dyn std::error::Error>),
            EmulatorSystem::MegaDrive(sys) => sys
                .unmount(mount_point_id)
                .map_err(|e| Box::new(e) as Box<dyn std::error::Error>),
            EmulatorSystem::PcEngine(sys) => sys
                .unmount(mount_point_id)
                .map_err(|e| Box::new(e) as Box<dyn std::error::Error>),
            EmulatorSystem::C64(sys) => sys
                .unmount(mount_point_id)
                .map_err(|e| Box::new(e) as Box<dyn std::error::Error>),
        }
    }

    #[allow(dead_code)]
    fn is_mounted(&self, mount_point_id: &str) -> bool {
        match self {
            EmulatorSystem::NES(sys) => sys.is_mounted(mount_point_id),
            EmulatorSystem::GameBoy(sys) => sys.is_mounted(mount_point_id),
            EmulatorSystem::GBA(sys) => sys.is_mounted(mount_point_id),
            EmulatorSystem::Atari2600(sys) => sys.is_mounted(mount_point_id),
            EmulatorSystem::PC(sys) => sys.is_mounted(mount_point_id),
            EmulatorSystem::SNES(sys) => sys.is_mounted(mount_point_id),
            EmulatorSystem::N64(sys) => sys.is_mounted(mount_point_id),
            EmulatorSystem::SMS(sys) => sys.is_mounted(mount_point_id),
            EmulatorSystem::Chip8(sys) => sys.is_mounted(mount_point_id),
            EmulatorSystem::ColecoVision(sys) => sys.is_mounted(mount_point_id),
            EmulatorSystem::SG1000(sys) => sys.is_mounted(mount_point_id),
            EmulatorSystem::MSX(sys) => sys.is_mounted(mount_point_id),
            EmulatorSystem::PS1(sys) => sys.is_mounted(mount_point_id),
            EmulatorSystem::Saturn(sys) => sys.is_mounted(mount_point_id),
            EmulatorSystem::GameAndWatch(sys) => sys.is_mounted(mount_point_id),
            EmulatorSystem::NDS(sys) => sys.is_mounted(mount_point_id),
            EmulatorSystem::Atari5200(sys) => sys.is_mounted(mount_point_id),
            EmulatorSystem::Atari800(sys) => sys.is_mounted(mount_point_id),
            EmulatorSystem::Atari7800(sys) => sys.is_mounted(mount_point_id),
            EmulatorSystem::MegaDrive(sys) => sys.is_mounted(mount_point_id),
            EmulatorSystem::PcEngine(sys) => sys.is_mounted(mount_point_id),
            EmulatorSystem::C64(sys) => sys.is_mounted(mount_point_id),
        }
    }

    /// Check if all required mount points have media loaded
    fn has_required_mounts(&self) -> bool {
        let mount_points = self.mount_points();
        for mp in mount_points {
            if mp.required && !self.is_mounted(&mp.id) {
                return false;
            }
        }
        true
    }

    fn emulation_info(&self) -> emu_core::emulation::EmulationInfo {
        match self {
            EmulatorSystem::NES(sys) => sys.emulation_info(),
            EmulatorSystem::GameBoy(sys) => sys.emulation_info(),
            EmulatorSystem::GBA(sys) => sys.emulation_info(),
            EmulatorSystem::Atari2600(sys) => sys.emulation_info(),
            EmulatorSystem::PC(sys) => sys.emulation_info(),
            EmulatorSystem::SNES(sys) => sys.emulation_info(),
            EmulatorSystem::N64(sys) => sys.emulation_info(),
            EmulatorSystem::SMS(sys) => sys.emulation_info(),
            EmulatorSystem::Chip8(sys) => sys.emulation_info(),
            EmulatorSystem::ColecoVision(sys) => sys.emulation_info(),
            EmulatorSystem::SG1000(sys) => sys.emulation_info(),
            EmulatorSystem::MSX(sys) => sys.emulation_info(),
            EmulatorSystem::PS1(sys) => sys.emulation_info(),
            EmulatorSystem::Saturn(sys) => sys.emulation_info(),
            EmulatorSystem::GameAndWatch(sys) => sys.emulation_info(),
            EmulatorSystem::NDS(sys) => sys.emulation_info(),
            EmulatorSystem::Atari5200(sys) => sys.emulation_info(),
            EmulatorSystem::Atari800(sys) => sys.emulation_info(),
            EmulatorSystem::Atari7800(sys) => sys.emulation_info(),
            EmulatorSystem::MegaDrive(sys) => sys.emulation_info(),
            EmulatorSystem::PcEngine(sys) => sys.emulation_info(),
            EmulatorSystem::C64(sys) => sys.emulation_info(),
        }
    }
    fn pixel_aspect(&self, frame: &Frame) -> f64 {
        match self {
            EmulatorSystem::NES(sys) => sys.pixel_aspect(frame),
            EmulatorSystem::GameBoy(sys) => sys.pixel_aspect(frame),
            EmulatorSystem::GBA(sys) => sys.pixel_aspect(frame),
            EmulatorSystem::Atari2600(sys) => sys.pixel_aspect(frame),
            EmulatorSystem::PC(sys) => sys.pixel_aspect(frame),
            EmulatorSystem::SNES(sys) => sys.pixel_aspect(frame),
            EmulatorSystem::N64(sys) => sys.pixel_aspect(frame),
            EmulatorSystem::SMS(sys) => sys.pixel_aspect(frame),
            EmulatorSystem::Chip8(sys) => sys.pixel_aspect(frame),
            EmulatorSystem::ColecoVision(sys) => sys.pixel_aspect(frame),
            EmulatorSystem::SG1000(sys) => sys.pixel_aspect(frame),
            EmulatorSystem::MSX(sys) => sys.pixel_aspect(frame),
            EmulatorSystem::PS1(sys) => sys.pixel_aspect(frame),
            EmulatorSystem::Saturn(sys) => sys.pixel_aspect(frame),
            EmulatorSystem::GameAndWatch(sys) => sys.pixel_aspect(frame),
            EmulatorSystem::NDS(sys) => sys.pixel_aspect(frame),
            EmulatorSystem::Atari5200(sys) => sys.pixel_aspect(frame),
            EmulatorSystem::Atari800(sys) => sys.pixel_aspect(frame),
            EmulatorSystem::Atari7800(sys) => sys.pixel_aspect(frame),
            EmulatorSystem::MegaDrive(sys) => sys.pixel_aspect(frame),
            EmulatorSystem::PcEngine(sys) => sys.pixel_aspect(frame),
            EmulatorSystem::C64(sys) => sys.pixel_aspect(frame),
        }
    }

    fn supports_save_states(&self) -> bool {
        match self {
            EmulatorSystem::NES(sys) => sys.supports_save_states(),
            EmulatorSystem::GameBoy(sys) => sys.supports_save_states(),
            EmulatorSystem::GBA(sys) => sys.supports_save_states(),
            EmulatorSystem::Atari2600(sys) => sys.supports_save_states(),
            EmulatorSystem::PC(sys) => sys.supports_save_states(),
            EmulatorSystem::SNES(sys) => sys.supports_save_states(),
            EmulatorSystem::N64(sys) => sys.supports_save_states(),
            EmulatorSystem::SMS(sys) => sys.supports_save_states(),
            EmulatorSystem::Chip8(sys) => sys.supports_save_states(),
            EmulatorSystem::ColecoVision(sys) => sys.supports_save_states(),
            EmulatorSystem::SG1000(sys) => sys.supports_save_states(),
            EmulatorSystem::MSX(sys) => sys.supports_save_states(),
            EmulatorSystem::PS1(sys) => sys.supports_save_states(),
            EmulatorSystem::Saturn(sys) => sys.supports_save_states(),
            EmulatorSystem::GameAndWatch(sys) => sys.supports_save_states(),
            EmulatorSystem::NDS(sys) => sys.supports_save_states(),
            EmulatorSystem::Atari5200(sys) => sys.supports_save_states(),
            EmulatorSystem::Atari800(sys) => sys.supports_save_states(),
            EmulatorSystem::Atari7800(sys) => sys.supports_save_states(),
            EmulatorSystem::MegaDrive(sys) => sys.supports_save_states(),
            EmulatorSystem::PcEngine(sys) => sys.supports_save_states(),
            EmulatorSystem::C64(_) => true,
        }
    }

    fn save_state(&self) -> serde_json::Value {
        match self {
            EmulatorSystem::NES(sys) => sys.save_state(),
            EmulatorSystem::GameBoy(sys) => sys.save_state(),
            EmulatorSystem::GBA(sys) => sys.save_state(),
            EmulatorSystem::Atari2600(sys) => sys.save_state(),
            EmulatorSystem::PC(sys) => sys.save_state(),
            EmulatorSystem::SNES(sys) => sys.save_state(),
            EmulatorSystem::N64(sys) => sys.save_state(),
            EmulatorSystem::SMS(sys) => sys.save_state(),
            EmulatorSystem::Chip8(sys) => sys.save_state(),
            EmulatorSystem::ColecoVision(sys) => sys.save_state(),
            EmulatorSystem::SG1000(sys) => sys.save_state(),
            EmulatorSystem::MSX(sys) => sys.save_state(),
            EmulatorSystem::PS1(sys) => sys.save_state(),
            EmulatorSystem::Saturn(sys) => sys.save_state(),
            EmulatorSystem::GameAndWatch(sys) => sys.save_state(),
            EmulatorSystem::NDS(sys) => sys.save_state(),
            EmulatorSystem::Atari5200(sys) => sys.save_state(),
            EmulatorSystem::Atari800(sys) => sys.save_state(),
            EmulatorSystem::Atari7800(sys) => sys.save_state(),
            EmulatorSystem::MegaDrive(sys) => sys.save_state(),
            EmulatorSystem::PcEngine(sys) => sys.save_state(),
            EmulatorSystem::C64(sys) => sys.save_state(),
        }
    }

    fn load_state(&mut self, state: &serde_json::Value) -> Result<(), serde_json::Error> {
        match self {
            EmulatorSystem::NES(sys) => sys.load_state(state),
            EmulatorSystem::GameBoy(sys) => sys.load_state(state),
            EmulatorSystem::GBA(sys) => sys.load_state(state),
            EmulatorSystem::Atari2600(sys) => sys.load_state(state),
            EmulatorSystem::PC(sys) => sys.load_state(state),
            EmulatorSystem::SNES(sys) => sys.load_state(state),
            EmulatorSystem::N64(sys) => sys.load_state(state),
            EmulatorSystem::SMS(sys) => sys.load_state(state),
            EmulatorSystem::Chip8(sys) => sys.load_state(state),
            EmulatorSystem::ColecoVision(sys) => sys.load_state(state),
            EmulatorSystem::SG1000(sys) => sys.load_state(state),
            EmulatorSystem::MSX(sys) => sys.load_state(state),
            EmulatorSystem::PS1(sys) => sys.load_state(state),
            EmulatorSystem::Saturn(sys) => sys.load_state(state),
            EmulatorSystem::GameAndWatch(sys) => sys.load_state(state),
            EmulatorSystem::NDS(sys) => sys.load_state(state),
            EmulatorSystem::Atari5200(sys) => sys.load_state(state),
            EmulatorSystem::Atari800(sys) => sys.load_state(state),
            EmulatorSystem::Atari7800(sys) => sys.load_state(state),
            EmulatorSystem::MegaDrive(sys) => sys.load_state(state),
            EmulatorSystem::PcEngine(sys) => sys.load_state(state),
            EmulatorSystem::C64(sys) => sys.load_state(state),
        }
    }

    // System-specific methods
    fn set_controller(&mut self, port: usize, state: u8) {
        match self {
            EmulatorSystem::NES(sys) => sys.set_controller(port, state),
            // These have other controllers: see `set_pad`
            EmulatorSystem::GameBoy(_) => {}
            EmulatorSystem::GBA(_) | EmulatorSystem::SNES(_) | EmulatorSystem::N64(_) => {}
            EmulatorSystem::Atari2600(_) => {} // uses set_pad
            EmulatorSystem::PC(_) => {}        // uses set_pad
            EmulatorSystem::SMS(sys) => {
                // SMS has 2 controller ports
                // Remap from NES-format (active-high) to SMS port $DC format (active-low)
                // NES bits: A(0) B(1) Select(2) Start(3) Up(4) Down(5) Left(6) Right(7)
                // SMS bits: Up(0) Down(1) Left(2) Right(3) B1(4) B2(5) [6-7 unused for port 1]
                let mut sms_state: u8 = 0xFF; // All released (active-low)
                if state & 0x10 != 0 {
                    sms_state &= !0x01;
                } // Up
                if state & 0x20 != 0 {
                    sms_state &= !0x02;
                } // Down
                if state & 0x40 != 0 {
                    sms_state &= !0x04;
                } // Left
                if state & 0x80 != 0 {
                    sms_state &= !0x08;
                } // Right
                if state & 0x02 != 0 {
                    sms_state &= !0x10;
                } // B -> Button 1 (fire)
                if state & 0x01 != 0 {
                    sms_state &= !0x20;
                } // A -> Button 2
                if port == 0 {
                    // START on the Game Gear, PAUSE on the Master System
                    let start = state & 0x08 != 0;
                    sys.set_gg_start_button(start);
                    sys.set_pause_button(start);
                }
                if port == 0 {
                    sys.set_controller_1(sms_state);
                } else if port == 1 {
                    sys.set_controller_2(sms_state);
                }
            }
            EmulatorSystem::Chip8(_) => {
                // Uses set_pad
                // This 8-bit set_controller is not used for Chip8
            }
            EmulatorSystem::ColecoVision(sys) => {
                // ColecoVision has 2 controller ports
                if port == 0 {
                    sys.set_controller(1, state);
                } else if port == 1 {
                    sys.set_controller(2, state);
                }
            }
            EmulatorSystem::SG1000(sys) => {
                // GUI bits: 0=A, 1=B, 2=Select, 3=Start, 4-7=directions as the system
                sys.set_controller(port, state & 0xF3);
                // The SC-3000 has the button on its keyboard
                if port == 0 && sys.model() == emu_sg1000::Model::Sg1000 {
                    sys.set_pause_button(state & 0x08 != 0);
                }
            }
            // The bits are those of the SG-1000, without a button to pause
            EmulatorSystem::MSX(sys) => sys.set_controller(port, state & 0xF3),
            EmulatorSystem::PS1(_) => {}          // uses set_pad
            EmulatorSystem::Saturn(_) => {}       // uses set_pad
            EmulatorSystem::GameAndWatch(_) => {} // uses set_pad
            EmulatorSystem::NDS(_) => {}
            EmulatorSystem::Atari5200(sys) => sys.set_digital_controller(port, state),
            EmulatorSystem::Atari800(sys) => sys.set_controller(port, state),
            EmulatorSystem::Atari7800(_) => {} // uses set_pad
            EmulatorSystem::MegaDrive(_) => {} // uses set_pad
            EmulatorSystem::PcEngine(_) => {}  // uses set_pad
            EmulatorSystem::C64(_) => {}       // see apply_c64_input
        }
    }

    /// Number of controller ports the frontend feeds
    fn controller_ports(&self) -> usize {
        match self {
            EmulatorSystem::N64(_) | EmulatorSystem::Atari5200(_) => 4,
            EmulatorSystem::PcEngine(_) => emu_pcengine::PADS,
            EmulatorSystem::NES(_)
            | EmulatorSystem::SNES(_)
            | EmulatorSystem::SMS(_)
            | EmulatorSystem::Atari7800(_)
            | EmulatorSystem::ColecoVision(_)
            | EmulatorSystem::SG1000(_)
            | EmulatorSystem::MSX(_)
            | EmulatorSystem::MegaDrive(_)
            | EmulatorSystem::PC(_) => 2,
            EmulatorSystem::Atari2600(sys) => atari2600_input::player_count(sys),
            EmulatorSystem::C64(sys) => c64::player_count(sys),
            EmulatorSystem::Atari800(sys) => sys.controller_ports(),
            EmulatorSystem::GameBoy(_) | EmulatorSystem::GBA(_) => 1,
            EmulatorSystem::PS1(_) => 2,
            EmulatorSystem::Saturn(_) => 2,
            // Port 2 is the second player of the Micro Vs. System
            EmulatorSystem::GameAndWatch(_) => 2,
            EmulatorSystem::Chip8(_) => 1,
            EmulatorSystem::NDS(_) => 1,
        }
    }

    /// Feed a virtual controller to emulated controller port `port`.
    /// `connected` tells systems that detect controllers (N64) whether a
    /// controller is plugged into that port.
    fn set_pad(&mut self, port: usize, pad: &input::PadState, connected: bool) {
        use input::VirtualButton as V;
        match self {
            EmulatorSystem::Chip8(sys) => {
                let keys = sys.gamepad_keys();
                let map = [
                    (V::Up, keys.up),
                    (V::Down, keys.down),
                    (V::Left, keys.left),
                    (V::Right, keys.right),
                    (V::A, keys.a),
                    (V::B, keys.b),
                ];
                let pressed = map
                    .iter()
                    .filter(|(button, _)| pad.pressed(*button))
                    .filter_map(|(_, key)| *key)
                    .fold(pad.hex_keypad_u16(), |all, key| all | 1 << key);
                sys.set_controller(pressed);
            }
            EmulatorSystem::SNES(sys) => sys.set_controller(port, pad.snes_u16()),
            EmulatorSystem::GBA(sys) => {
                if port == 0 {
                    sys.set_controller(pad.gba_u16());
                }
            }
            EmulatorSystem::GameBoy(sys) => {
                use emu_gb::buttons as gb;
                if port == 0 {
                    let map = [
                        (V::Right, gb::RIGHT),
                        (V::Left, gb::LEFT),
                        (V::Up, gb::UP),
                        (V::Down, gb::DOWN),
                        (V::A, gb::A),
                        (V::B, gb::B),
                        (V::Select, gb::SELECT),
                        (V::Start, gb::START),
                    ];
                    let pressed = map
                        .iter()
                        .filter(|(button, _)| pad.pressed(*button))
                        .fold(0, |all, (_, bit)| all | bit);
                    sys.set_buttons(pressed);
                    // The stick tilts cartridges with a sensor.
                    let (x, y) = pad.stick();
                    sys.set_tilt([x, -y]);
                }
            }
            EmulatorSystem::N64(sys) => {
                let mut st = emu_n64::ControllerState::default();
                let b = &mut st.buttons;
                b.a = pad.pressed(V::A);
                b.b = pad.pressed(V::B);
                b.z = pad.pressed(V::Z);
                b.start = pad.pressed(V::Start);
                b.d_up = pad.pressed(V::Up);
                b.d_down = pad.pressed(V::Down);
                b.d_left = pad.pressed(V::Left);
                b.d_right = pad.pressed(V::Right);
                b.l = pad.pressed(V::L);
                b.r = pad.pressed(V::R);
                b.c_up = pad.pressed(V::CUp);
                b.c_down = pad.pressed(V::CDown);
                b.c_left = pad.pressed(V::CLeft);
                b.c_right = pad.pressed(V::CRight);
                (st.stick_x, st.stick_y) = pad.n64_stick();
                sys.set_controller_connected(port, connected);
                match port {
                    0 => sys.set_controller1(st),
                    1 => sys.set_controller2(st),
                    2 => sys.set_controller3(st),
                    3 => sys.set_controller4(st),
                    _ => {}
                }
            }
            EmulatorSystem::PS1(sys) => {
                use emu_ps1::pad::{buttons as pb, PadInput, PadKind};
                // Port 2 gets a controller once a gamepad is assigned to it.
                if port == 1 {
                    sys.set_pad_kind(1, connected.then_some(PadKind::DualShock));
                }
                let map = [
                    (V::Select, pb::SELECT),
                    (V::L3, pb::L3),
                    (V::R3, pb::R3),
                    (V::Start, pb::START),
                    (V::Up, pb::UP),
                    (V::Right, pb::RIGHT),
                    (V::Down, pb::DOWN),
                    (V::Left, pb::LEFT),
                    (V::L2, pb::L2),
                    (V::R2, pb::R2),
                    (V::L, pb::L1),
                    (V::R, pb::R1),
                    (V::X, pb::TRIANGLE),
                    (V::A, pb::CIRCLE),
                    (V::B, pb::CROSS),
                    (V::Y, pb::SQUARE),
                ];
                let buttons = map
                    .iter()
                    .filter(|(v, _)| pad.pressed(*v))
                    .fold(0u16, |m, (_, bit)| m | bit);
                // -1..1 (up positive) to 00h..FFh (up = 00h)
                let axis = |v: f32| ((v.clamp(-1.0, 1.0) + 1.0) * 127.5).round() as u8;
                let (lx, ly) = pad.stick();
                let (rx, ry) = pad.right_stick();
                sys.set_pad_input(
                    port,
                    PadInput {
                        buttons,
                        left_x: axis(lx),
                        left_y: axis(-ly),
                        right_x: axis(rx),
                        right_y: axis(-ry),
                    },
                );
                if let Some(p) = sys.pad_mut(port) {
                    p.set_analog_button(pad.pressed(V::Analog));
                }
            }
            EmulatorSystem::Saturn(sys) => {
                use emu_saturn::smpc::{button, PadKind};
                // The 3D Control Pad once the stick is used: older games do not
                // know it
                let (x, y) = pad.stick();
                let analog = x.abs().max(y.abs()) > 0.5;
                let is_analog = sys
                    .pad_mut(port)
                    .is_some_and(|pad| pad.kind == PadKind::Analog);
                // Port 2 gets a controller once a gamepad is assigned to it
                sys.set_pad_kind(
                    port,
                    (port == 0 || connected).then_some(if analog || is_analog {
                        PadKind::Analog
                    } else {
                        PadKind::Digital
                    }),
                );
                let map = [
                    (V::Up, button::UP),
                    (V::Down, button::DOWN),
                    (V::Left, button::LEFT),
                    (V::Right, button::RIGHT),
                    (V::Start, button::START),
                    (V::A, button::A),
                    (V::B, button::B),
                    (V::Select, button::C),
                    (V::X, button::X),
                    (V::Y, button::Y),
                    (V::Z, button::Z),
                    (V::L, button::L),
                    (V::R, button::R),
                ];
                if let Some(p) = sys.pad_mut(port) {
                    p.buttons = map
                        .iter()
                        .filter(|(v, _)| pad.pressed(*v))
                        .fold(0, |bits, (_, bit)| bits | bit);
                    let axis = |v: f32| ((v.clamp(-1.0, 1.0) + 1.0) * 127.5).round() as u8;
                    p.stick = [axis(x), axis(-y)];
                    p.triggers = [V::R, V::L].map(|v| (pad.value(v) * 255.0) as u8);
                }
            }
            EmulatorSystem::ColecoVision(sys) => {
                sys.set_controller(port as u8 + 1, pad.standard_u8());
                sys.set_keypad(port as u8 + 1, pad.keypad_u16());
            }
            EmulatorSystem::GameAndWatch(sys) => {
                use emu_gameandwatch::input::buttons as gw;
                let map: &[(V, u32)] = if port == 0 {
                    &[
                        (V::Left, gw::LEFT),
                        (V::Right, gw::RIGHT),
                        (V::Up, gw::UP),
                        (V::Down, gw::DOWN),
                        (V::A, gw::A),
                        (V::B, gw::B),
                        (V::X, gw::C),
                        (V::StickUp, gw::LEFT_UP),
                        (V::StickDown, gw::LEFT_DOWN),
                        (V::RStickUp, gw::RIGHT_UP),
                        (V::RStickDown, gw::RIGHT_DOWN),
                        (V::Start, gw::GAME_A),
                        (V::Select, gw::GAME_B),
                        (V::L, gw::TIME),
                        (V::R, gw::ALARM),
                        (V::L3, gw::ACL),
                    ]
                } else {
                    &[
                        (V::Left, gw::P2_LEFT),
                        (V::Right, gw::P2_RIGHT),
                        (V::Up, gw::P2_UP),
                        (V::Down, gw::P2_DOWN),
                        (V::A, gw::P2_A),
                    ]
                };
                let port_mask = map.iter().fold(0, |all, (_, bit)| all | bit);
                let pressed = map
                    .iter()
                    .filter(|(button, _)| pad.pressed(*button))
                    .fold(0, |all, (_, bit)| all | bit);
                sys.set_buttons(sys.buttons() & !port_mask | pressed);
            }
            EmulatorSystem::Atari2600(sys) => atari2600_input::apply(sys, port, pad),
            EmulatorSystem::PC(sys) => {
                let (x, y) = pad.stick();
                let full = |b: V| pad.pressed(b) as i8 as f32;
                let joystick = emu_pc::Joystick {
                    x: x + full(V::Right) - full(V::Left),
                    y: -y + full(V::Down) - full(V::Up),
                    buttons: [V::A, V::B, V::X, V::Y].map(|b| pad.pressed(b)),
                };
                sys.set_joystick(port, connected.then_some(joystick));
            }
            EmulatorSystem::Atari5200(sys) => {
                use emu_atari5200::controller::{Controller, Key, KEYPAD};
                let (x, y) = pad.stick();
                let full = |b: V| pad.pressed(b) as i8 as f32;
                let mut c = Controller::default();
                c.set_stick(
                    x + full(V::Right) - full(V::Left),
                    -y + full(V::Down) - full(V::Up),
                );
                c.fire = pad.pressed(V::A);
                c.top_fire = pad.pressed(V::B);
                c.set_key(Key::Start, pad.pressed(V::Start));
                c.set_key(Key::Pause, pad.pressed(V::Select));
                c.set_key(Key::Reset, pad.pressed(V::Y));
                let keypad = pad.keypad_u16();
                for (bit, key) in KEYPAD.into_iter().enumerate() {
                    c.set_key(key, keypad >> bit & 1 != 0);
                }
                sys.set_controller(port, c);
            }
            EmulatorSystem::Atari7800(sys) => {
                use emu_atari7800::controller::{Controller, Switches};
                sys.set_controller(
                    port,
                    Controller {
                        up: pad.pressed(V::Up),
                        down: pad.pressed(V::Down),
                        left: pad.pressed(V::Left),
                        right: pad.pressed(V::Right),
                        buttons: [pad.pressed(V::A), pad.pressed(V::B)],
                    },
                );
                // The first player has the switches on the console
                if port == 0 {
                    sys.set_switches(Switches {
                        reset: pad.pressed(V::Start),
                        select: pad.pressed(V::Select),
                        pause: pad.pressed(V::X),
                        ..sys.switches()
                    });
                }
            }
            EmulatorSystem::MegaDrive(sys) => {
                use emu_megadrive::buttons as md;
                let map = [
                    (V::Up, md::UP),
                    (V::Down, md::DOWN),
                    (V::Left, md::LEFT),
                    (V::Right, md::RIGHT),
                    (V::A, md::A),
                    (V::B, md::B),
                    (V::Select, md::C),
                    (V::X, md::X),
                    (V::Y, md::Y),
                    (V::Z, md::Z),
                    (V::Start, md::START),
                    (V::L, md::MODE),
                ];
                let pressed = map
                    .iter()
                    .filter(|(button, _)| pad.pressed(*button))
                    .fold(0, |all, (_, bit)| all | bit);
                sys.set_buttons(port, pressed);
            }
            EmulatorSystem::PcEngine(sys) => {
                use emu_pcengine::buttons as pce;
                let map = [
                    (V::Up, pce::UP),
                    (V::Down, pce::DOWN),
                    (V::Left, pce::LEFT),
                    (V::Right, pce::RIGHT),
                    (V::A, pce::I),
                    (V::B, pce::II),
                    (V::Select, pce::SELECT),
                    (V::Start, pce::RUN),
                    (V::Y, pce::III),
                    (V::X, pce::IV),
                    (V::L, pce::V),
                    (V::R, pce::VI),
                ];
                let pressed = map
                    .iter()
                    .filter(|(button, _)| pad.pressed(*button))
                    .fold(0, |all, (_, bit)| all | bit);
                sys.set_buttons(port, pressed);
            }
            EmulatorSystem::NDS(sys) => {
                if port == 0 {
                    sys.set_buttons(pad.gba_u16(), pad.pressed(V::X), pad.pressed(V::Y));
                }
            }
            _ => self.set_controller(port, pad.standard_u8()),
        }
    }

    fn get_debug_info_nes(&self) -> Option<emu_nes::DebugInfo> {
        match self {
            EmulatorSystem::NES(sys) => Some(sys.get_debug_info()),
            _ => None,
        }
    }

    fn get_debug_info_n64(&self) -> Option<emu_n64::DebugInfo> {
        match self {
            EmulatorSystem::N64(sys) => Some(sys.get_debug_info()),
            _ => None,
        }
    }

    fn get_debug_info_atari2600(&self) -> Option<emu_atari2600::DebugInfo> {
        match self {
            EmulatorSystem::Atari2600(sys) => Some(sys.debug_info()),
            _ => None,
        }
    }

    fn get_debug_info_snes(&self) -> Option<emu_snes::DebugInfo> {
        match self {
            EmulatorSystem::SNES(sys) => Some(sys.get_debug_info()),
            _ => None,
        }
    }

    fn get_debug_info_pc(&self) -> Option<emu_pc::DebugInfo> {
        match self {
            EmulatorSystem::PC(sys) => Some(sys.debug_info()),
            _ => None,
        }
    }

    fn get_debug_info_gb(&self) -> Option<emu_gb::DebugInfo> {
        match self {
            EmulatorSystem::GameBoy(sys) => Some(sys.debug_info()),
            _ => None,
        }
    }

    /// Get instruction pointer (IP/PC) from any system
    fn get_instruction_pointer(&self) -> Option<u32> {
        match self {
            EmulatorSystem::NES(_) => {
                let stats = self.get_runtime_stats();
                if stats.pc > 0 {
                    Some(stats.pc as u32)
                } else {
                    None
                }
            }
            EmulatorSystem::GameBoy(sys) => {
                let debug = sys.debug_info();
                Some(debug.pc as u32)
            }
            EmulatorSystem::GBA(_) => None,
            EmulatorSystem::Atari2600(sys) => sys.debugger().map(|d| d.get_cpu_state().pc),
            EmulatorSystem::PC(sys) => {
                let debug = sys.debug_info();
                // For x86, IP is 16-bit but we can show full linear address CS:IP
                Some(((debug.cs as u32) << 4) + debug.ip)
            }
            EmulatorSystem::SNES(sys) => {
                let debug = sys.get_debug_info();
                // SNES has PBR:PC (24-bit address)
                Some(((debug.pbr as u32) << 16) | (debug.pc as u32))
            }
            EmulatorSystem::N64(sys) => {
                let debug = sys.get_debug_info();
                // N64 PC is 64-bit, truncate to 32-bit for display
                Some(debug.pc as u32)
            }
            EmulatorSystem::SMS(_) => {
                // Z80 CPU not yet implemented
                None
            }
            EmulatorSystem::Chip8(sys) => {
                let debug = sys.debug_info();
                Some(debug.pc as u32)
            }
            EmulatorSystem::ColecoVision(_) => {
                // Z80 CPU - debugger implementation needed to expose PC
                None
            }
            EmulatorSystem::SG1000(sys) => {
                sys.debugger().map(|debugger| debugger.get_cpu_state().pc)
            }
            EmulatorSystem::MSX(sys) => sys.debugger().map(|debugger| debugger.get_cpu_state().pc),
            EmulatorSystem::PS1(_) => {
                // R3000A CPU - PC can be exposed here later
                None
            }
            EmulatorSystem::Saturn(sys) => Some(sys.debug_pc()),
            EmulatorSystem::GameAndWatch(sys) => Some(u32::from(sys.cpu().pc())),
            EmulatorSystem::NDS(sys) => Some(sys.arm9().pc()),
            EmulatorSystem::Atari5200(_) => None,
            EmulatorSystem::Atari800(sys) => sys.debugger().map(|d| d.get_cpu_state().pc),
            EmulatorSystem::Atari7800(_) => None,
            EmulatorSystem::MegaDrive(_) => None,
            EmulatorSystem::PcEngine(_) => None,
            EmulatorSystem::C64(sys) => sys.debugger().map(|d| d.get_cpu_state().pc),
        }
    }

    /// Get target CPU frequency in MHz (historical/configured value)
    fn get_cpu_freq_target(&self) -> Option<f64> {
        match self {
            EmulatorSystem::NES(_) => Some(1.79), // NTSC NES CPU (1.789773 MHz)
            EmulatorSystem::GameBoy(_) => Some(4.19), // Game Boy CPU (4.194304 MHz)
            EmulatorSystem::GBA(_) => Some(16.78), // GBA ARM7TDMI (16.78 MHz)
            EmulatorSystem::Atari2600(_) => Some(1.19), // Atari 2600 6507 (1.19 MHz)
            EmulatorSystem::PC(sys) => Some(sys.cpu_speed_mhz()), // Variable based on CPU model
            EmulatorSystem::SNES(_) => Some(3.58), // SNES 65C816 (3.58 MHz)
            EmulatorSystem::N64(_) => Some(93.75), // N64 R4300i (93.75 MHz)
            EmulatorSystem::SMS(_) => Some(3.58), // SMS Z80A (3.58 MHz NTSC)
            EmulatorSystem::Chip8(_) => Some(0.0007), // CHIP-8 runs at ~700 instructions/sec (~0.7 kHz)
            EmulatorSystem::ColecoVision(_) => Some(3.58), // ColecoVision Z80A (3.579545 MHz NTSC)
            EmulatorSystem::SG1000(_) => Some(3.58),  // SG-1000 Z80A (3.579545 MHz NTSC)
            EmulatorSystem::MSX(_) => Some(3.58),     // MSX Z80A (3.579545 MHz)
            EmulatorSystem::PS1(_) => Some(33.87),    // PS1 R3000A (33.8688 MHz)
            EmulatorSystem::Saturn(_) => Some(28.64), // SH-2 (28.64 MHz)
            EmulatorSystem::GameAndWatch(_) => Some(0.033), // Watch crystal (32.768 kHz)
            EmulatorSystem::NDS(_) => Some(67.03),    // ARM946E-S (67.03 MHz)
            EmulatorSystem::Atari5200(_) => Some(1.79), // Atari 5200 6502C (1.79 MHz)
            EmulatorSystem::Atari800(_) => Some(1.79), // Atari 800 6502C (1.79 MHz)
            EmulatorSystem::Atari7800(_) => Some(1.79), // Atari 7800 6502C (1.79 MHz)
            EmulatorSystem::MegaDrive(_) => Some(7.67), // M68000 (7.67 MHz NTSC)
            EmulatorSystem::PcEngine(_) => Some(7.16), // HuC6280 (7.16 MHz)
            EmulatorSystem::C64(_) => Some(0.985),    // MOS 6510 (0.985 MHz PAL)
        }
    }

    /// Get actual CPU frequency in MHz (measured from cycle count)
    /// Returns None if we can't calculate it yet
    fn get_cpu_freq_actual(&self) -> Option<f64> {
        // For now, return None - actual frequency would require tracking cycles over time
        // This could be implemented by tracking cycles per second in the main loop
        None
    }

    fn get_runtime_stats(&self) -> emu_nes::RuntimeStats {
        match self {
            EmulatorSystem::NES(sys) => sys.get_runtime_stats(),
            EmulatorSystem::GameBoy(_) => emu_nes::RuntimeStats::default(),
            EmulatorSystem::GBA(_) => emu_nes::RuntimeStats::default(),
            EmulatorSystem::Atari2600(_) => emu_nes::RuntimeStats::default(),
            EmulatorSystem::PC(_) => emu_nes::RuntimeStats::default(),
            EmulatorSystem::SNES(_) => emu_nes::RuntimeStats::default(),
            EmulatorSystem::N64(_) => emu_nes::RuntimeStats::default(),
            EmulatorSystem::SMS(_) => emu_nes::RuntimeStats::default(),
            EmulatorSystem::Chip8(_) => emu_nes::RuntimeStats::default(),
            EmulatorSystem::ColecoVision(_) => emu_nes::RuntimeStats::default(),
            EmulatorSystem::SG1000(_) => emu_nes::RuntimeStats::default(),
            EmulatorSystem::MSX(_) => emu_nes::RuntimeStats::default(),
            EmulatorSystem::PS1(_) => emu_nes::RuntimeStats::default(),
            EmulatorSystem::Saturn(_) => emu_nes::RuntimeStats::default(),
            EmulatorSystem::GameAndWatch(_) => emu_nes::RuntimeStats::default(),
            EmulatorSystem::NDS(_) => emu_nes::RuntimeStats::default(),
            EmulatorSystem::Atari5200(_) => emu_nes::RuntimeStats::default(),
            EmulatorSystem::Atari800(_) => emu_nes::RuntimeStats::default(),
            EmulatorSystem::Atari7800(_) => emu_nes::RuntimeStats::default(),
            EmulatorSystem::MegaDrive(_) => emu_nes::RuntimeStats::default(),
            EmulatorSystem::PcEngine(_) => emu_nes::RuntimeStats::default(),
            EmulatorSystem::C64(_) => emu_nes::RuntimeStats::default(),
        }
    }

    fn machine_options(&self) -> Vec<emu_core::options::MachineOption> {
        match self {
            EmulatorSystem::NES(sys) => sys.machine_options(),
            EmulatorSystem::GameBoy(sys) => sys.machine_options(),
            EmulatorSystem::GBA(sys) => sys.machine_options(),
            EmulatorSystem::Atari2600(sys) => sys.machine_options(),
            EmulatorSystem::PC(sys) => sys.machine_options(),
            EmulatorSystem::SNES(sys) => sys.machine_options(),
            EmulatorSystem::N64(sys) => sys.machine_options(),
            EmulatorSystem::SMS(sys) => sys.machine_options(),
            EmulatorSystem::Chip8(sys) => sys.machine_options(),
            EmulatorSystem::ColecoVision(sys) => sys.machine_options(),
            EmulatorSystem::SG1000(sys) => sys.machine_options(),
            EmulatorSystem::MSX(sys) => sys.machine_options(),
            EmulatorSystem::PS1(sys) => sys.machine_options(),
            EmulatorSystem::Saturn(sys) => sys.machine_options(),
            EmulatorSystem::GameAndWatch(sys) => sys.machine_options(),
            EmulatorSystem::NDS(sys) => sys.machine_options(),
            EmulatorSystem::Atari5200(sys) => sys.machine_options(),
            EmulatorSystem::Atari800(sys) => sys.machine_options(),
            EmulatorSystem::Atari7800(sys) => sys.machine_options(),
            EmulatorSystem::MegaDrive(sys) => sys.machine_options(),
            EmulatorSystem::PcEngine(sys) => sys.machine_options(),
            EmulatorSystem::C64(sys) => sys.machine_options(),
        }
    }

    fn set_machine_option(
        &mut self,
        id: &str,
        value: &str,
    ) -> Result<(), emu_core::options::OptionError> {
        match self {
            EmulatorSystem::NES(sys) => sys.set_machine_option(id, value),
            EmulatorSystem::GameBoy(sys) => sys.set_machine_option(id, value),
            EmulatorSystem::GBA(sys) => sys.set_machine_option(id, value),
            EmulatorSystem::Atari2600(sys) => sys.set_machine_option(id, value),
            EmulatorSystem::PC(sys) => sys.set_machine_option(id, value),
            EmulatorSystem::SNES(sys) => sys.set_machine_option(id, value),
            EmulatorSystem::N64(sys) => sys.set_machine_option(id, value),
            EmulatorSystem::SMS(sys) => sys.set_machine_option(id, value),
            EmulatorSystem::Chip8(sys) => sys.set_machine_option(id, value),
            EmulatorSystem::ColecoVision(sys) => sys.set_machine_option(id, value),
            EmulatorSystem::SG1000(sys) => sys.set_machine_option(id, value),
            EmulatorSystem::MSX(sys) => sys.set_machine_option(id, value),
            EmulatorSystem::PS1(sys) => sys.set_machine_option(id, value),
            EmulatorSystem::Saturn(sys) => sys.set_machine_option(id, value),
            EmulatorSystem::GameAndWatch(sys) => sys.set_machine_option(id, value),
            EmulatorSystem::NDS(sys) => sys.set_machine_option(id, value),
            EmulatorSystem::Atari5200(sys) => sys.set_machine_option(id, value),
            EmulatorSystem::Atari800(sys) => sys.set_machine_option(id, value),
            EmulatorSystem::Atari7800(sys) => sys.set_machine_option(id, value),
            EmulatorSystem::MegaDrive(sys) => sys.set_machine_option(id, value),
            EmulatorSystem::PcEngine(sys) => sys.set_machine_option(id, value),
            EmulatorSystem::C64(sys) => sys.set_machine_option(id, value),
        }
    }

    fn frame_rate_hz(&self) -> f64 {
        match self {
            EmulatorSystem::NES(sys) => sys.frame_rate_hz(),
            EmulatorSystem::GameBoy(sys) => sys.frame_rate_hz(),
            EmulatorSystem::GBA(sys) => sys.frame_rate_hz(),
            EmulatorSystem::Atari2600(sys) => sys.frame_rate_hz(),
            EmulatorSystem::PC(sys) => sys.frame_rate_hz(),
            EmulatorSystem::SNES(sys) => sys.frame_rate_hz(),
            EmulatorSystem::N64(sys) => sys.frame_rate_hz(),
            EmulatorSystem::SMS(sys) => sys.frame_rate_hz(),
            EmulatorSystem::Chip8(sys) => sys.frame_rate_hz(),
            EmulatorSystem::ColecoVision(sys) => sys.frame_rate_hz(),
            EmulatorSystem::SG1000(sys) => sys.frame_rate_hz(),
            EmulatorSystem::MSX(sys) => sys.frame_rate_hz(),
            EmulatorSystem::Saturn(sys) => sys.frame_rate_hz(),
            EmulatorSystem::GameAndWatch(sys) => sys.frame_rate_hz(),
            EmulatorSystem::NDS(sys) => sys.frame_rate_hz(),
            EmulatorSystem::Atari5200(sys) => sys.frame_rate_hz(),
            EmulatorSystem::Atari800(sys) => sys.frame_rate_hz(),
            EmulatorSystem::Atari7800(sys) => sys.frame_rate_hz(),
            EmulatorSystem::MegaDrive(sys) => sys.frame_rate_hz(),
            EmulatorSystem::PcEngine(sys) => sys.frame_rate_hz(),
            EmulatorSystem::C64(sys) => sys.frame_rate_hz(),
            EmulatorSystem::PS1(sys) => sys.timing().frame_rate_hz(),
        }
    }

    /// Emulated time that the last frame took
    fn last_frame_seconds(&self) -> f64 {
        match self {
            // The program decides how many lines a frame has
            EmulatorSystem::Atari2600(sys) => sys.last_frame_seconds(),
            _ => 1.0 / self.frame_rate_hz(),
        }
    }

    fn get_audio_samples(&mut self, count: usize) -> Vec<i16> {
        match self {
            EmulatorSystem::NES(sys) => sys.get_audio_samples(count),
            EmulatorSystem::GameBoy(sys) => sys.get_audio_samples(count),
            EmulatorSystem::GBA(sys) => sys.get_audio_samples(count),
            EmulatorSystem::Atari2600(sys) => sys.get_audio_samples(count),
            EmulatorSystem::PC(sys) => sys.get_audio_samples(count),
            EmulatorSystem::SNES(sys) => sys.get_audio_samples(count),
            EmulatorSystem::N64(sys) => sys.get_audio_samples(count),
            EmulatorSystem::Chip8(sys) => sys.get_audio_samples(count),
            EmulatorSystem::SMS(sys) => sys.get_audio_samples(count),
            EmulatorSystem::ColecoVision(sys) => sys.get_audio_samples(count),
            EmulatorSystem::SG1000(sys) => sys.get_audio_samples(count),
            EmulatorSystem::MSX(sys) => sys.get_audio_samples(count),
            EmulatorSystem::PS1(sys) => sys.get_audio_samples(count),
            EmulatorSystem::Saturn(sys) => sys.get_audio_samples(count),
            EmulatorSystem::GameAndWatch(sys) => sys.generate_audio_samples(count),
            EmulatorSystem::NDS(sys) => sys.get_audio_samples(count),
            EmulatorSystem::Atari5200(sys) => sys.get_audio_samples(count),
            EmulatorSystem::Atari800(sys) => sys.get_audio_samples(count),
            EmulatorSystem::Atari7800(sys) => sys.get_audio_samples(count),
            EmulatorSystem::MegaDrive(sys) => sys.get_audio_samples(count),
            EmulatorSystem::PcEngine(sys) => sys.get_audio_samples(count),
            EmulatorSystem::C64(sys) => sys.get_audio_samples(count),
        }
    }

    fn resolution(&self) -> (usize, usize) {
        match self {
            EmulatorSystem::NES(_) => (256, 240),
            EmulatorSystem::GameBoy(_) => (160, 144),
            EmulatorSystem::GBA(_) => (240, 160),
            EmulatorSystem::Atari2600(sys) => sys.display_size(),
            EmulatorSystem::PC(_) => (320, 200),
            EmulatorSystem::SNES(_) => (256, 224),
            EmulatorSystem::N64(_) => (320, 240),
            EmulatorSystem::SMS(sys) => {
                if sys.is_game_gear() {
                    (160, 144)
                } else {
                    (256, 192)
                }
            }
            EmulatorSystem::Chip8(_) => (64, 32),
            EmulatorSystem::ColecoVision(_) => (256, 192), // TMS9918A resolution
            EmulatorSystem::SG1000(_) => (256, 192),       // TMS9918A resolution
            EmulatorSystem::MSX(sys) => sys.resolution(),
            EmulatorSystem::PS1(_) => (320, 240), // PS1 standard resolution
            EmulatorSystem::Saturn(_) => (320, 224), // Most games
            EmulatorSystem::GameAndWatch(sys) => {
                // Size of the artwork
                let (width, height) = sys.resolution();
                (width as usize, height as usize)
            }
            EmulatorSystem::NDS(_) => (
                emu_nds::FRAME_WIDTH as usize,
                emu_nds::FRAME_HEIGHT as usize,
            ),
            EmulatorSystem::Atari5200(_) => (336, 240), // ANTIC with overscan
            EmulatorSystem::Atari800(_) => (336, 240),  // ANTIC with overscan
            EmulatorSystem::Atari7800(sys) => sys.display_size(),
            EmulatorSystem::MegaDrive(_) => (320, 224), // Mega Drive standard resolution
            EmulatorSystem::PcEngine(_) => (256, 224),  // Most games
            EmulatorSystem::C64(sys) => sys.resolution(),
        }
    }

    fn system_name(&self) -> &'static str {
        self.system_type().id()
    }

    /// Name for the user
    fn display_name(&self) -> &'static str {
        self.system_type().name()
    }

    /// Get the SystemType for ROM detection hints
    fn system_type(&self) -> SystemType {
        match self {
            EmulatorSystem::NES(_) => SystemType::NES,
            EmulatorSystem::GameBoy(_) => SystemType::GameBoy,
            EmulatorSystem::GBA(_) => SystemType::GBA,
            EmulatorSystem::Atari2600(_) => SystemType::Atari2600,
            EmulatorSystem::PC(_) => SystemType::PC,
            EmulatorSystem::SNES(_) => SystemType::SNES,
            EmulatorSystem::N64(_) => SystemType::N64,
            EmulatorSystem::SMS(sys) => {
                if sys.is_game_gear() {
                    SystemType::GameGear
                } else {
                    SystemType::SMS
                }
            }
            EmulatorSystem::Chip8(_) => SystemType::Chip8,
            EmulatorSystem::ColecoVision(_) => SystemType::ColecoVision,
            EmulatorSystem::SG1000(sys) => match sys.model() {
                emu_sg1000::Model::Sg1000 => SystemType::SG1000,
                emu_sg1000::Model::Sc3000 => SystemType::SC3000,
            },
            EmulatorSystem::MSX(sys) => match sys.model() {
                emu_msx::Model::Msx => SystemType::MSX,
                emu_msx::Model::Msx2 => SystemType::MSX2,
            },
            EmulatorSystem::PS1(_) => SystemType::PS1,
            EmulatorSystem::Saturn(_) => SystemType::Saturn,
            EmulatorSystem::GameAndWatch(_) => SystemType::GameAndWatch,
            EmulatorSystem::NDS(_) => SystemType::NDS,
            EmulatorSystem::Atari5200(_) => SystemType::Atari5200,
            EmulatorSystem::Atari800(_) => SystemType::Atari800,
            EmulatorSystem::Atari7800(_) => SystemType::Atari7800,
            EmulatorSystem::MegaDrive(_) => SystemType::MegaDrive,
            EmulatorSystem::PcEngine(_) => SystemType::PcEngine,
            EmulatorSystem::C64(_) => SystemType::C64,
        }
    }

    /// Update POST screen for PC system
    fn update_post_screen(&mut self) {
        if let EmulatorSystem::PC(sys) = self {
            sys.update_post_screen();
        }
    }

    /// Writable media the guest has modified since mount/last save
    fn modified_media(&self, mount_id: &str) -> Option<Cow<'_, [u8]>> {
        match self {
            EmulatorSystem::NES(sys) => sys.modified_media(mount_id),
            EmulatorSystem::GameBoy(sys) => sys.modified_media(mount_id),
            EmulatorSystem::GBA(sys) => sys.modified_media(mount_id),
            EmulatorSystem::Atari2600(sys) => sys.modified_media(mount_id),
            EmulatorSystem::PC(sys) => sys.modified_media(mount_id),
            EmulatorSystem::SNES(sys) => sys.modified_media(mount_id),
            EmulatorSystem::N64(sys) => sys.modified_media(mount_id),
            EmulatorSystem::SMS(sys) => sys.modified_media(mount_id),
            EmulatorSystem::Chip8(sys) => sys.modified_media(mount_id),
            EmulatorSystem::ColecoVision(sys) => sys.modified_media(mount_id),
            EmulatorSystem::SG1000(sys) => sys.modified_media(mount_id),
            EmulatorSystem::MSX(sys) => sys.modified_media(mount_id),
            EmulatorSystem::PS1(sys) => sys.modified_media(mount_id),
            EmulatorSystem::Saturn(sys) => sys.modified_media(mount_id),
            EmulatorSystem::GameAndWatch(sys) => sys.modified_media(mount_id),
            EmulatorSystem::NDS(sys) => sys.modified_media(mount_id),
            EmulatorSystem::Atari5200(sys) => sys.modified_media(mount_id),
            EmulatorSystem::Atari800(sys) => sys.modified_media(mount_id),
            EmulatorSystem::Atari7800(sys) => sys.modified_media(mount_id),
            EmulatorSystem::MegaDrive(sys) => sys.modified_media(mount_id),
            EmulatorSystem::PcEngine(sys) => sys.modified_media(mount_id),
            EmulatorSystem::C64(sys) => sys.modified_media(mount_id),
        }
    }

    /// Mount point for the save file of the game, if it can save
    fn save_ram_mount(&self) -> Option<&'static str> {
        match self {
            EmulatorSystem::NES(sys) => sys.save_ram_mount(),
            EmulatorSystem::GameBoy(sys) => sys.save_ram_mount(),
            EmulatorSystem::GBA(sys) => sys.save_ram_mount(),
            EmulatorSystem::Atari2600(sys) => sys.save_ram_mount(),
            EmulatorSystem::PC(sys) => sys.save_ram_mount(),
            EmulatorSystem::SNES(sys) => sys.save_ram_mount(),
            EmulatorSystem::N64(sys) => sys.save_ram_mount(),
            EmulatorSystem::SMS(sys) => sys.save_ram_mount(),
            EmulatorSystem::Chip8(sys) => sys.save_ram_mount(),
            EmulatorSystem::ColecoVision(sys) => sys.save_ram_mount(),
            EmulatorSystem::SG1000(sys) => sys.save_ram_mount(),
            EmulatorSystem::MSX(sys) => sys.save_ram_mount(),
            EmulatorSystem::PS1(sys) => sys.save_ram_mount(),
            EmulatorSystem::Saturn(sys) => sys.save_ram_mount(),
            EmulatorSystem::GameAndWatch(sys) => sys.save_ram_mount(),
            EmulatorSystem::NDS(sys) => sys.save_ram_mount(),
            EmulatorSystem::Atari5200(sys) => sys.save_ram_mount(),
            EmulatorSystem::Atari800(sys) => sys.save_ram_mount(),
            EmulatorSystem::Atari7800(sys) => sys.save_ram_mount(),
            EmulatorSystem::MegaDrive(sys) => sys.save_ram_mount(),
            EmulatorSystem::PcEngine(sys) => sys.save_ram_mount(),
            EmulatorSystem::C64(sys) => sys.save_ram_mount(),
        }
    }

    /// Changed parts of the modified media, if the system knows them
    fn modified_ranges(&self, mount_id: &str) -> Option<Vec<std::ops::Range<usize>>> {
        match self {
            EmulatorSystem::NES(sys) => sys.modified_ranges(mount_id),
            EmulatorSystem::GameBoy(sys) => sys.modified_ranges(mount_id),
            EmulatorSystem::GBA(sys) => sys.modified_ranges(mount_id),
            EmulatorSystem::Atari2600(sys) => sys.modified_ranges(mount_id),
            EmulatorSystem::PC(sys) => sys.modified_ranges(mount_id),
            EmulatorSystem::SNES(sys) => sys.modified_ranges(mount_id),
            EmulatorSystem::N64(sys) => sys.modified_ranges(mount_id),
            EmulatorSystem::SMS(sys) => sys.modified_ranges(mount_id),
            EmulatorSystem::Chip8(sys) => sys.modified_ranges(mount_id),
            EmulatorSystem::ColecoVision(sys) => sys.modified_ranges(mount_id),
            EmulatorSystem::SG1000(sys) => sys.modified_ranges(mount_id),
            EmulatorSystem::MSX(sys) => sys.modified_ranges(mount_id),
            EmulatorSystem::PS1(sys) => sys.modified_ranges(mount_id),
            EmulatorSystem::Saturn(sys) => sys.modified_ranges(mount_id),
            EmulatorSystem::GameAndWatch(sys) => sys.modified_ranges(mount_id),
            EmulatorSystem::NDS(sys) => sys.modified_ranges(mount_id),
            EmulatorSystem::Atari5200(sys) => sys.modified_ranges(mount_id),
            EmulatorSystem::Atari800(sys) => sys.modified_ranges(mount_id),
            EmulatorSystem::Atari7800(sys) => sys.modified_ranges(mount_id),
            EmulatorSystem::MegaDrive(sys) => sys.modified_ranges(mount_id),
            EmulatorSystem::PcEngine(sys) => sys.modified_ranges(mount_id),
            EmulatorSystem::C64(sys) => sys.modified_ranges(mount_id),
        }
    }

    /// Mark writable media as persisted
    fn mark_media_saved(&mut self, mount_id: &str) {
        match self {
            EmulatorSystem::NES(sys) => sys.mark_media_saved(mount_id),
            EmulatorSystem::GameBoy(sys) => sys.mark_media_saved(mount_id),
            EmulatorSystem::GBA(sys) => sys.mark_media_saved(mount_id),
            EmulatorSystem::Atari2600(sys) => sys.mark_media_saved(mount_id),
            EmulatorSystem::PC(sys) => sys.mark_media_saved(mount_id),
            EmulatorSystem::SNES(sys) => sys.mark_media_saved(mount_id),
            EmulatorSystem::N64(sys) => sys.mark_media_saved(mount_id),
            EmulatorSystem::SMS(sys) => sys.mark_media_saved(mount_id),
            EmulatorSystem::Chip8(sys) => sys.mark_media_saved(mount_id),
            EmulatorSystem::ColecoVision(sys) => sys.mark_media_saved(mount_id),
            EmulatorSystem::SG1000(sys) => sys.mark_media_saved(mount_id),
            EmulatorSystem::MSX(sys) => sys.mark_media_saved(mount_id),
            EmulatorSystem::PS1(sys) => sys.mark_media_saved(mount_id),
            EmulatorSystem::Saturn(sys) => sys.mark_media_saved(mount_id),
            EmulatorSystem::GameAndWatch(sys) => sys.mark_media_saved(mount_id),
            EmulatorSystem::NDS(sys) => sys.mark_media_saved(mount_id),
            EmulatorSystem::Atari5200(sys) => sys.mark_media_saved(mount_id),
            EmulatorSystem::Atari800(sys) => sys.mark_media_saved(mount_id),
            EmulatorSystem::Atari7800(sys) => sys.mark_media_saved(mount_id),
            EmulatorSystem::MegaDrive(sys) => sys.mark_media_saved(mount_id),
            EmulatorSystem::PcEngine(sys) => sys.mark_media_saved(mount_id),
            EmulatorSystem::C64(sys) => sys.mark_media_saved(mount_id),
        }
    }

    /// Whether the system has a keyboard that gets every key press. Shortcuts of the
    /// emulator then need the host key.
    fn has_keyboard(&self) -> bool {
        match self {
            EmulatorSystem::PC(_)
            | EmulatorSystem::C64(_)
            | EmulatorSystem::MSX(_)
            | EmulatorSystem::Atari800(_) => true,
            EmulatorSystem::SG1000(sys) => sys.model() == emu_sg1000::Model::Sc3000,
            _ => false,
        }
    }

    /// Whether a program turned the machine off
    fn is_off(&self) -> bool {
        matches!(self, EmulatorSystem::PC(sys) if sys.is_off())
    }

    /// Names of the processors that the debugger can show, if there are several
    fn processors(&self) -> &'static [&'static str] {
        self.debugger()
            .map_or(&[], |debugger| debugger.processors())
    }

    /// The one of them that it shows
    fn processor(&self) -> usize {
        self.debugger().map_or(0, |debugger| debugger.processor())
    }

    fn select_processor(&mut self, processor: usize) {
        if let EmulatorSystem::NDS(sys) = self {
            sys.select_processor(processor);
        }
    }

    /// The breakpoints of a processor, by its place in [`Self::processors`]
    fn breakpoint_manager(&self, processor: usize) -> &emu_core::breakpoints::BreakpointManager {
        match self {
            EmulatorSystem::NES(sys) => sys.get_breakpoint_manager(),
            EmulatorSystem::GameBoy(sys) => sys.get_breakpoint_manager(),
            EmulatorSystem::GBA(sys) => sys.get_breakpoint_manager(),
            EmulatorSystem::Atari2600(sys) => sys.get_breakpoint_manager(),
            EmulatorSystem::PC(sys) => sys.get_breakpoint_manager(),
            EmulatorSystem::SNES(sys) => sys.get_breakpoint_manager(),
            EmulatorSystem::N64(sys) => sys.get_breakpoint_manager(),
            EmulatorSystem::SMS(sys) => sys.get_breakpoint_manager(),
            EmulatorSystem::Chip8(sys) => sys.get_breakpoint_manager(),
            EmulatorSystem::ColecoVision(sys) => sys.get_breakpoint_manager(),
            EmulatorSystem::SG1000(sys) => sys.get_breakpoint_manager(),
            EmulatorSystem::MSX(sys) => sys.get_breakpoint_manager(),
            EmulatorSystem::PS1(sys) => sys.get_breakpoint_manager(),
            EmulatorSystem::Saturn(sys) => sys.get_breakpoint_manager(),
            EmulatorSystem::GameAndWatch(sys) => sys.get_breakpoint_manager(),
            EmulatorSystem::Atari5200(sys) => sys.get_breakpoint_manager(),
            EmulatorSystem::Atari800(sys) => sys.get_breakpoint_manager(),
            EmulatorSystem::Atari7800(sys) => sys.get_breakpoint_manager(),
            EmulatorSystem::MegaDrive(sys) => sys.get_breakpoint_manager(),
            EmulatorSystem::PcEngine(sys) => sys.get_breakpoint_manager(),
            EmulatorSystem::C64(sys) => sys.get_breakpoint_manager(),
            EmulatorSystem::NDS(sys) => sys.get_breakpoint_manager(processor),
        }
    }

    /// The breakpoint that stopped the last frame before its end, as text: "the
    /// breakpoint at $8000", or "$8000, after a write to $0200". With several
    /// processors, "ARM7: " and so on goes first.
    fn check_breakpoint(&self) -> Option<String> {
        use emu_core::breakpoints::BreakpointType;

        // The debugger shows the processor that stopped
        let manager = self.breakpoint_manager(self.processor());
        let pc = manager.stopped_at()?;
        let processor = self.processors().get(self.processor());
        let processor = processor.map_or(String::new(), |name| format!("{name}: "));
        let stop = match manager.stopped_by() {
            None => format!("the breakpoint at ${pc:04X}"),
            Some(data) => {
                let access = match data.breakpoint_type {
                    BreakpointType::Write => "write to",
                    _ => "read from",
                };
                format!("${pc:04X}, after a {access} ${:04X}", data.address)
            }
        };
        Some(processor + &stop)
    }

    /// All breakpoints, with their processors
    fn get_breakpoints(&self) -> Vec<(usize, emu_core::breakpoints::Breakpoint)> {
        let processors = 0..self.processors().len().max(1);
        let of = |processor| self.breakpoint_manager(processor).get_all();
        processors
            .flat_map(|processor| of(processor).into_iter().map(move |bp| (processor, bp)))
            .collect()
    }

    /// The breakpoints of a processor, to change them
    fn breakpoint_manager_mut(
        &mut self,
        processor: usize,
    ) -> &mut emu_core::breakpoints::BreakpointManager {
        match self {
            EmulatorSystem::NES(sys) => sys.breakpoint_manager_mut(),
            EmulatorSystem::GameBoy(sys) => sys.breakpoint_manager_mut(),
            EmulatorSystem::Atari2600(sys) => sys.breakpoint_manager_mut(),
            EmulatorSystem::PC(sys) => sys.breakpoint_manager_mut(),
            EmulatorSystem::SNES(sys) => sys.breakpoint_manager_mut(),
            EmulatorSystem::N64(sys) => sys.breakpoint_manager_mut(),
            EmulatorSystem::SMS(sys) => sys.breakpoint_manager_mut(),
            EmulatorSystem::Chip8(sys) => sys.breakpoint_manager_mut(),
            EmulatorSystem::ColecoVision(sys) => sys.breakpoint_manager_mut(),
            EmulatorSystem::SG1000(sys) => sys.breakpoint_manager_mut(),
            EmulatorSystem::MSX(sys) => sys.breakpoint_manager_mut(),
            EmulatorSystem::PS1(sys) => sys.breakpoint_manager_mut(),
            EmulatorSystem::Saturn(sys) => sys.breakpoint_manager_mut(),
            EmulatorSystem::Atari5200(sys) => sys.breakpoint_manager_mut(),
            EmulatorSystem::Atari800(sys) => sys.breakpoint_manager_mut(),
            EmulatorSystem::Atari7800(sys) => sys.breakpoint_manager_mut(),
            EmulatorSystem::MegaDrive(sys) => sys.breakpoint_manager_mut(),
            EmulatorSystem::PcEngine(sys) => sys.breakpoint_manager_mut(),
            EmulatorSystem::C64(sys) => sys.breakpoint_manager_mut(),
            EmulatorSystem::GBA(sys) => sys.breakpoint_manager_mut(),
            EmulatorSystem::GameAndWatch(sys) => sys.breakpoint_manager_mut(),
            EmulatorSystem::NDS(sys) => sys.breakpoint_manager_mut(processor),
        }
    }

    /// Get the instruction tracer for dumping trace to file
    fn get_instruction_tracer(&self) -> Option<&emu_core::instruction_tracer::InstructionTracer> {
        match self {
            EmulatorSystem::NES(sys) => Some(sys.get_instruction_tracer()),
            EmulatorSystem::GameBoy(sys) => Some(sys.get_instruction_tracer()),
            EmulatorSystem::GBA(sys) => Some(sys.get_instruction_tracer()),
            EmulatorSystem::Atari2600(sys) => Some(sys.get_instruction_tracer()),
            EmulatorSystem::PC(sys) => Some(sys.get_instruction_tracer()),
            EmulatorSystem::SNES(sys) => Some(sys.get_instruction_tracer()),
            EmulatorSystem::N64(sys) => Some(sys.get_instruction_tracer()),
            EmulatorSystem::SMS(sys) => Some(sys.get_instruction_tracer()),
            EmulatorSystem::Chip8(sys) => Some(sys.get_instruction_tracer()),
            EmulatorSystem::ColecoVision(sys) => Some(sys.get_instruction_tracer()),
            EmulatorSystem::SG1000(sys) => Some(sys.get_instruction_tracer()),
            EmulatorSystem::MSX(sys) => Some(sys.get_instruction_tracer()),
            EmulatorSystem::PS1(sys) => Some(sys.get_instruction_tracer()),
            EmulatorSystem::Saturn(sys) => Some(sys.get_instruction_tracer()),
            EmulatorSystem::GameAndWatch(_) => None,
            EmulatorSystem::NDS(sys) => Some(sys.get_instruction_tracer()),
            EmulatorSystem::Atari5200(sys) => Some(sys.get_instruction_tracer()),
            EmulatorSystem::Atari800(sys) => Some(sys.get_instruction_tracer()),
            EmulatorSystem::Atari7800(sys) => Some(sys.get_instruction_tracer()),
            EmulatorSystem::MegaDrive(sys) => Some(sys.get_instruction_tracer()),
            EmulatorSystem::PcEngine(sys) => Some(sys.get_instruction_tracer()),
            EmulatorSystem::C64(sys) => Some(sys.get_instruction_tracer()),
        }
    }

    /// Get mutable access to the instruction tracers, one for each processor
    fn instruction_tracers_mut(
        &mut self,
    ) -> Vec<&mut emu_core::instruction_tracer::InstructionTracer> {
        let tracer = match self {
            EmulatorSystem::NES(sys) => sys.get_instruction_tracer_mut(),
            EmulatorSystem::GameBoy(sys) => sys.get_instruction_tracer_mut(),
            EmulatorSystem::GBA(sys) => sys.get_instruction_tracer_mut(),
            EmulatorSystem::Atari2600(sys) => sys.get_instruction_tracer_mut(),
            EmulatorSystem::PC(sys) => sys.get_instruction_tracer_mut(),
            EmulatorSystem::SNES(sys) => sys.get_instruction_tracer_mut(),
            EmulatorSystem::N64(sys) => sys.get_instruction_tracer_mut(),
            EmulatorSystem::SMS(sys) => sys.get_instruction_tracer_mut(),
            EmulatorSystem::Chip8(sys) => sys.get_instruction_tracer_mut(),
            EmulatorSystem::ColecoVision(sys) => sys.get_instruction_tracer_mut(),
            EmulatorSystem::SG1000(sys) => sys.get_instruction_tracer_mut(),
            EmulatorSystem::MSX(sys) => sys.get_instruction_tracer_mut(),
            EmulatorSystem::PS1(sys) => sys.get_instruction_tracer_mut(),
            EmulatorSystem::Saturn(sys) => sys.get_instruction_tracer_mut(),
            EmulatorSystem::GameAndWatch(_) => return Vec::new(),
            EmulatorSystem::NDS(sys) => return sys.instruction_tracers_mut().into(),
            EmulatorSystem::Atari5200(sys) => sys.get_instruction_tracer_mut(),
            EmulatorSystem::Atari800(sys) => sys.get_instruction_tracer_mut(),
            EmulatorSystem::Atari7800(sys) => sys.get_instruction_tracer_mut(),
            EmulatorSystem::MegaDrive(sys) => sys.get_instruction_tracer_mut(),
            EmulatorSystem::PcEngine(sys) => sys.get_instruction_tracer_mut(),
            EmulatorSystem::C64(sys) => sys.get_instruction_tracer_mut(),
        };
        vec![tracer]
    }
}

/// Read all players' input (keyboard + gamepads) and feed it to the
/// emulated controllers. Every system goes through the same generic
/// bindings (`settings::InputConfig::resolve`); only the conversion to the
/// system's controller format differs (`EmulatorSystem::set_pad`).
fn apply_controller_input(
    sys: &mut EmulatorSystem,
    window: &dyn WindowBackend,
    input: &settings::InputConfig,
) {
    let system = sys.system_name().to_string();
    let pads = if input.bindings.gamepad_enabled {
        window.gamepads()
    } else {
        Vec::new()
    };
    for port in 0..sys.controller_ports() {
        // TODO: Let the user pin a specific controller to a player (see TODO.md)
        let pad = pads.get(port).map(|(id, _)| *id);
        let bindings = input.resolve(Some(&system), port);
        let state = input_mapper::read_pad_state(window, &bindings, pad, input.bindings.deadzone);
        // Ports beyond the first count as plugged in when a gamepad is
        // assigned to them (matters for systems that detect controllers)
        let connected = match sys {
            EmulatorSystem::PC(_) => bindings.keys.values().any(|keys| !keys.is_empty()),
            _ => port == 0,
        };
        sys.set_pad(port, &state, connected || pad.is_some());
    }
}

/// Feed keys and controllers to a C64. `keys` are the changes on the host's
/// keyboard as scancodes; `typing` is off while they belong to a dialog.
fn apply_c64_input(
    sys: &mut emu_c64::C64System,
    window: &dyn WindowBackend,
    input: &settings::InputConfig,
    config: c64::InputConfig,
    keys: &[(sdl2::keyboard::Scancode, bool)],
    typing: bool,
) {
    let is_joystick = config.is_joystick(sys);
    let first = input.resolve(Some("c64"), 0);
    let joystick_keys = if is_joystick {
        c64::joystick_keys(&first)
    } else {
        Vec::new()
    };
    for &(scancode, pressed) in keys {
        let steers = window_backend::key_of_scancode(scancode)
            .is_some_and(|key| joystick_keys.contains(&key));
        if !pressed || typing && !steers {
            sys.key_event(scancode as u32, pressed);
        }
    }

    let pads = if input.bindings.gamepad_enabled {
        window.gamepads()
    } else {
        Vec::new()
    };
    for player in 0..c64::player_count(sys) {
        let mut bindings = input.resolve(Some("c64"), player);
        if !is_joystick || !typing {
            bindings.keys.clear();
        }
        let pad = pads.get(player).map(|(id, _)| *id);
        let state = input_mapper::read_pad_state(window, &bindings, pad, input.bindings.deadzone);
        c64::apply(sys, player, &state, config);
    }
}

/// Names of the systems for `--system`
fn system_ids() -> String {
    SystemType::ALL.map(SystemType::id).join(", ")
}

/// Create a system without media.
fn create_system(system: SystemType, settings: &Settings) -> EmulatorSystem {
    use emu_msx::MsxSystem;
    use emu_sg1000::{Model, Sg1000System};
    let mut sys = match system {
        SystemType::NES => EmulatorSystem::NES(Box::default()),
        SystemType::GameBoy => EmulatorSystem::GameBoy(Box::new(emu_gb::GbSystem::new())),
        SystemType::GBA => EmulatorSystem::GBA(Box::new(hemu_gba::GbaSystem::new())),
        SystemType::Atari2600 => {
            EmulatorSystem::Atari2600(Box::new(create_atari2600_system(settings)))
        }
        SystemType::PC => EmulatorSystem::PC(Box::new(emu_pc::PcSystem::new())),
        SystemType::SNES => EmulatorSystem::SNES(Box::new(emu_snes::SnesSystem::new())),
        SystemType::N64 => EmulatorSystem::N64(Box::new(create_n64_system(settings))),
        SystemType::SMS => EmulatorSystem::SMS(Box::new(emu_sms::SmsSystem::new())),
        SystemType::GameGear => EmulatorSystem::SMS(Box::new(emu_sms::SmsSystem::new_game_gear())),
        SystemType::Chip8 => EmulatorSystem::Chip8(Box::new(emu_chip8::Chip8System::new())),
        SystemType::ColecoVision => {
            EmulatorSystem::ColecoVision(Box::new(emu_colecovision::ColecoVisionSystem::new()))
        }
        SystemType::SG1000 => {
            EmulatorSystem::SG1000(Box::new(Sg1000System::with_model(Model::Sg1000)))
        }
        SystemType::SC3000 => {
            EmulatorSystem::SG1000(Box::new(Sg1000System::with_model(Model::Sc3000)))
        }
        SystemType::MSX => EmulatorSystem::MSX(Box::new(MsxSystem::new(emu_msx::Model::Msx))),
        SystemType::MSX2 => EmulatorSystem::MSX(Box::new(MsxSystem::new(emu_msx::Model::Msx2))),
        SystemType::PS1 => EmulatorSystem::PS1(Box::new(emu_ps1::Ps1System::new())),
        SystemType::Saturn => {
            let mut sys = emu_saturn::SaturnSystem::new();
            let now = chrono::Local::now();
            sys.set_clock(now.timestamp() + i64::from(now.offset().local_minus_utc()));
            EmulatorSystem::Saturn(Box::new(sys))
        }
        SystemType::GameAndWatch => {
            EmulatorSystem::GameAndWatch(Box::new(emu_gameandwatch::GameAndWatchSystem::new()))
        }
        SystemType::NDS => EmulatorSystem::NDS(Box::new(emu_nds::NdsSystem::new())),
        SystemType::Atari5200 => {
            EmulatorSystem::Atari5200(Box::new(create_atari5200_system(settings)))
        }
        SystemType::Atari800 => {
            EmulatorSystem::Atari800(Box::new(emu_atari800::Atari800System::new()))
        }
        SystemType::Atari7800 => {
            EmulatorSystem::Atari7800(Box::new(emu_atari7800::Atari7800System::new()))
        }
        SystemType::MegaDrive => {
            EmulatorSystem::MegaDrive(Box::new(create_megadrive_system(settings)))
        }
        SystemType::PcEngine => {
            EmulatorSystem::PcEngine(Box::new(emu_pcengine::PcEngineSystem::new()))
        }
        SystemType::C64 => EmulatorSystem::C64(Box::new(create_c64_system(settings))),
    };
    machine::restore(&mut sys, settings);
    sys
}

/// Ask for a file and save the running system as a project. `window` is the
/// size of the window. Returns nothing if the user cancels.
fn save_project(
    sys: &EmulatorSystem,
    runtime_state: &RuntimeState,
    settings: &Settings,
    window: (usize, usize),
) -> Option<Result<PathBuf, String>> {
    let mut dialog = rfd::FileDialog::new().add_filter("Hemulator Project", &["hemu"]);
    let default_name = format!("{}_project.hemu", sys.system_name());
    let current = runtime_state.current_project_path.as_deref();
    if let Some(dir) = current.and_then(Path::parent) {
        dialog = dialog.set_directory(dir);
    }
    let name = current.and_then(Path::file_name);
    let name = name.map_or(default_name.into(), |name| name.to_string_lossy());
    let path = dialog.set_file_name(name).save_file()?;

    let dir = path.parent().unwrap_or(Path::new("."));
    let project = project::capture(sys, runtime_state, settings, window, dir);
    Some(match project.save(&path) {
        Ok(()) => Ok(path),
        Err(e) => Err(format!("Failed to save project: {e}")),
    })
}

/// Window size for a project: the one to come back to is that of the normal window.
fn project_window(backend: &Sdl2EguiBackend, settings: &Settings) -> (usize, usize) {
    if backend.is_window_enlarged() {
        (settings.window_width, settings.window_height)
    } else {
        backend.get_size()
    }
}

fn report_project_loaded(egui_app: &mut EguiApp, path: &Path, problems: &[String]) {
    let name = path.file_name().unwrap_or_default().to_string_lossy();
    if problems.is_empty() {
        egui_app
            .status_bar
            .set_message(format!("Project loaded: {name}"));
        return;
    }
    for problem in problems {
        egui_app.tab_manager.add_log(problem.clone());
    }
    egui_app
        .status_bar
        .set_warning(format!("{name}: {}", problems.join(". ")));
}

/// Save a screenshot to the screenshots directory
/// Format: screenshots/<system-name>/YYYYMMDDHHMMSSRRR.png
/// where RRR is a random number between 000 and 999
fn save_screenshot(frame: &Frame, system_name: &str) -> Result<String, Box<dyn std::error::Error>> {
    use chrono::Local;
    use png::Encoder;
    // Get current local time
    let now = Local::now();

    // Generate random number 000-999
    let random = rand::random_range(0u32..1000);

    // Create filename: YYYYMMDDHHMMSSRRR.png
    let filename = format!("{}{:03}.png", now.format("%Y%m%d%H%M%S"), random);

    // Create screenshots directory structure
    let screenshots_dir = storage::data_dir().join("screenshots").join(system_name);
    fs::create_dir_all(&screenshots_dir)?;

    let filepath = screenshots_dir.join(&filename);

    // Convert RGBA buffer to RGB
    let mut rgb_data = Vec::with_capacity(frame.pixels.len() * 3);
    for pixel in &frame.pixels {
        let r = ((pixel >> 16) & 0xFF) as u8;
        let g = ((pixel >> 8) & 0xFF) as u8;
        let b = (pixel & 0xFF) as u8;
        rgb_data.push(r);
        rgb_data.push(g);
        rgb_data.push(b);
    }

    // Write PNG file
    let file = fs::File::create(&filepath)?;
    let mut encoder = Encoder::new(file, frame.width, frame.height);
    encoder.set_color(png::ColorType::Rgb);
    encoder.set_depth(png::BitDepth::Eight);

    let mut writer = encoder.write_header()?;
    writer.write_image_data(&rgb_data)?;

    Ok(filepath.to_string_lossy().to_string())
}

/// Create a file dialog with individual filters for each file type plus an "All Files" option
/// This improves the user experience by allowing them to filter by specific file types
#[allow(dead_code)]
fn create_file_dialog(mount_point: &emu_core::MountPointInfo) -> rfd::FileDialog {
    let mut dialog = rfd::FileDialog::new();

    // Add individual filters for each extension
    for ext in &mount_point.extensions {
        // Create a user-friendly name for the filter
        let filter_name = match ext.as_str() {
            "nes" => "NES ROM (*.nes)".to_string(),
            "unf" => "UNIF ROM (*.unf)".to_string(),
            "gb" => "Game Boy ROM (*.gb)".to_string(),
            "gbc" => "Game Boy Color ROM (*.gbc)".to_string(),
            "a26" => "Atari 2600 ROM (*.a26)".to_string(),
            "bin" => "Binary ROM (*.bin)".to_string(),
            "com" => "DOS COM Executable (*.com)".to_string(),
            "exe" => "DOS EXE Executable (*.exe)".to_string(),
            _ => {
                // For unknown extensions, create a generic filter
                format!("{} File (*.{})", ext.to_uppercase(), ext)
            }
        };

        dialog = dialog.add_filter(&filter_name, &[ext.as_str()]);
    }

    // Add "All supported files" filter with all extensions
    let extensions: Vec<&str> = mount_point.extensions.iter().map(|s| s.as_str()).collect();
    dialog = dialog.add_filter("All Supported Files", &extensions);

    // Add "All Files" filter
    dialog = dialog.add_filter("All Files (*.*)", &["*"]);

    dialog
}

/// Command-line arguments for the emulator
#[derive(Debug, Default)]
struct CliArgs {
    rom_path: Option<String>,
    bios_path: Option<String>, // BIOS file path (for systems that support BIOS)
    system: Option<String>,    // System to start (pc, nes, gb, atari2600, snes, n64)
    slot1: Option<String>,     // BIOS or primary file
    slot2: Option<String>,     // FloppyA
    slot3: Option<String>,     // FloppyB
    slot4: Option<String>,     // HardDrive
    slot5: Option<String>,     // HardDrive2: an image or a folder
    create_blank_disk: Option<(String, String)>, // (path, format)
    show_help: bool,           // Show help message
    show_version: bool,        // Show version
    benchmark: bool,           // Benchmark mode: disable frame limiter to measure raw performance
    no_gui: bool,              // Show only the picture, without menus and panels
    fullscreen: bool,          // Start in fullscreen
    // Logging configuration
    log_level: Option<String>,      // Global log level
    log_cpu: Option<String>,        // CPU log level
    log_bus: Option<String>,        // Bus log level
    log_ppu: Option<String>,        // PPU log level
    log_apu: Option<String>,        // APU log level
    log_interrupts: Option<String>, // Interrupt log level
    log_stubs: Option<String>,      // Stub/unimplemented log level
    log_file: Option<String>,       // Log file path
    // Debug dump configuration
    debug_dump_pc: Option<u32>,      // PC value to trigger debug dump
    debug_dump_cycles: Option<u64>,  // Cycle count to trigger debug dump
    debug_dump_file: Option<String>, // Output file for debug dump (default: debug_dump.txt)
    // Instruction tracing configuration
    trace_instructions: bool,        // Enable instruction tracing
    trace_limit: Option<usize>,      // Max instructions to keep in trace buffer
    trace_dump_file: Option<String>, // File to dump trace on breakpoint/exit
    // Breakpoint configuration
    breakpoints: Vec<Place>,       // List of execution breakpoint addresses
    read_breakpoints: Vec<Place>,  // List of read breakpoint addresses
    write_breakpoints: Vec<Place>, // List of write breakpoint addresses
}

/// Where a breakpoint is: an address, and the processor if it was named
#[derive(Debug, Clone, PartialEq, Eq)]
struct Place {
    processor: Option<String>,
    address: u32,
}

impl Place {
    /// Parse the value after the option `name`: 0x8000, or arm7:0x8000 on a system
    /// with several processors
    fn parse(name: &str, value: &str) -> Result<Self, String> {
        let (processor, value) = match value.split_once(':') {
            Some((processor, value)) => (Some(processor.to_string()), value),
            None => (None, value),
        };
        let address = address(name, value)?;
        Ok(Self { processor, address })
    }

    /// The processor's place among the `names` of a system. Without a name it is
    /// the first one.
    fn find_processor(&self, names: &[&str]) -> Result<usize, String> {
        let Some(wanted) = &self.processor else {
            return Ok(0);
        };
        let place = names.iter().position(|n| n.eq_ignore_ascii_case(wanted));
        place.ok_or_else(|| {
            if names.is_empty() {
                format!("This system has only one processor to debug. Leave out {wanted}:")
            } else {
                let names = names.join(", ");
                format!("There is no processor {wanted}. This system has {names}")
            }
        })
    }
}

impl std::fmt::Display for Place {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "${:06X}", self.address)?;
        match &self.processor {
            Some(processor) => write!(f, " on the {}", processor.to_uppercase()),
            None => Ok(()),
        }
    }
}

/// A number after the option `name`
fn number<T: std::str::FromStr>(name: &str, value: &str) -> Result<T, String> {
    let number = value.parse();
    number.map_err(|_| format!("{name} needs a number, not {value}"))
}

/// An address after the option `name`: 0x8000 or 32768
fn address(name: &str, value: &str) -> Result<u32, String> {
    let hex = value
        .strip_prefix("0x")
        .or_else(|| value.strip_prefix("0X"));
    let address = match hex {
        Some(digits) => u32::from_str_radix(digits, 16),
        None => value.parse(),
    };
    address.map_err(|_| format!("{name} needs an address such as 0x8000 or 32768, not {value}"))
}

impl CliArgs {
    fn has_breakpoints(&self) -> bool {
        let lists = [
            &self.breakpoints,
            &self.read_breakpoints,
            &self.write_breakpoints,
        ];
        lists.iter().any(|list| !list.is_empty())
    }

    /// Parse the arguments after the name of the program.
    fn parse(arguments: impl IntoIterator<Item = String>) -> Result<Self, String> {
        let mut args = CliArgs::default();
        let mut arguments = arguments.into_iter();

        while let Some(arg) = arguments.next() {
            let mut value = || {
                let value = arguments.next();
                value.ok_or_else(|| format!("{arg} needs a value"))
            };
            match arg.as_str() {
                "--help" | "-h" => args.show_help = true,
                "--version" | "-v" => args.show_version = true,
                "--benchmark" => args.benchmark = true,
                "--no-gui" => args.no_gui = true,
                "--fullscreen" | "-f" => args.fullscreen = true,
                "--system" | "-S" => args.system = Some(value()?),
                "--bios" => args.bios_path = Some(value()?),
                "--slot1" => args.slot1 = Some(value()?),
                "--slot2" => args.slot2 = Some(value()?),
                "--slot3" => args.slot3 = Some(value()?),
                "--slot4" => args.slot4 = Some(value()?),
                "--slot5" => args.slot5 = Some(value()?),
                "--create-blank-disk" => args.create_blank_disk = Some((value()?, value()?)),
                "--log-level" => args.log_level = Some(value()?),
                "--log-cpu" => args.log_cpu = Some(value()?),
                "--log-bus" => args.log_bus = Some(value()?),
                "--log-ppu" => args.log_ppu = Some(value()?),
                "--log-apu" => args.log_apu = Some(value()?),
                "--log-interrupts" => args.log_interrupts = Some(value()?),
                "--log-stubs" => args.log_stubs = Some(value()?),
                "--log-file" => args.log_file = Some(value()?),
                "--debug-dump-pc" => args.debug_dump_pc = Some(address(&arg, &value()?)?),
                "--debug-dump-cycles" => args.debug_dump_cycles = Some(number(&arg, &value()?)?),
                "--debug-dump-file" => args.debug_dump_file = Some(value()?),
                "--trace-instructions" => args.trace_instructions = true,
                "--trace-limit" => args.trace_limit = Some(number(&arg, &value()?)?),
                "--trace-dump-file" => args.trace_dump_file = Some(value()?),
                "--breakpoint" | "-b" => args.breakpoints.push(Place::parse(&arg, &value()?)?),
                "--read-breakpoint" | "-r" => {
                    args.read_breakpoints.push(Place::parse(&arg, &value()?)?);
                }
                "--write-breakpoint" | "-w" => {
                    args.write_breakpoints.push(Place::parse(&arg, &value()?)?);
                }
                _ if arg.starts_with('-') => return Err(format!("Unknown option {arg}")),
                _ if args.rom_path.is_none() => args.rom_path = Some(arg),
                _ => return Err(format!("Only one file can be opened, and {arg} is another")),
            }
        }
        // The emulation stops there, and not only at the end of a frame.
        let dump_pc = args.debug_dump_pc.map(|address| Place {
            processor: None,
            address,
        });
        args.breakpoints.extend(dump_pc);
        Ok(args)
    }

    /// Print usage information
    fn print_usage() {
        eprintln!(
            "Hemulator - Multi-System Emulator v{}",
            env!("CARGO_PKG_VERSION")
        );
        eprintln!();
        eprintln!("Usage: hemu [OPTIONS] [FILE]");
        eprintln!();
        eprintln!("Arguments:");
        eprintln!("  [FILE]                   ROM file or .hemu project file to load");
        eprintln!();
        eprintln!("Options:");
        eprintln!("  -h, --help               Show this help message");
        eprintln!("  -v, --version            Show version information");
        eprintln!(
            "  --benchmark              Disable frame limiter to measure raw emulation performance"
        );
        eprintln!("  --no-gui                 Show only the picture, without menus and panels");
        eprintln!("  -f, --fullscreen         Start in fullscreen");
        eprintln!("  -S, --system <SYSTEM>    Start this system, with the file if there is one:");
        eprintln!("                           {}", system_ids());
        eprintln!(
            "  --bios <file>            Load BIOS file (for PS1, Saturn, PC Engine CD, ColecoVision, SMS, PC)"
        );
        eprintln!("  --slot1 <file>           Load file into slot 1 (BIOS for PC)");
        eprintln!("  --slot2 <file>           Load file into slot 2 (Floppy A for PC)");
        eprintln!("  --slot3 <file>           Load file into slot 3 (Floppy B for PC)");
        eprintln!("  --slot4 <file>           Load file into slot 4 (Hard Drive for PC)");
        eprintln!("  --slot5 <file or folder> Second Hard Drive for PC. A folder becomes a disk");
        eprintln!("                           with its files, and gets what the PC changes");
        eprintln!("  --create-blank-disk <path> <format>");
        eprintln!("                           Create a ready-to-use disk image: 360k, 720k,");
        eprintln!("                           1.2m, 1.44m (FAT12) or 8m-127g (hard disk,");
        eprintln!("                           e.g. 504m); add -raw for an unformatted image");
        eprintln!();
        eprintln!("Logging Options:");
        eprintln!("  --log-level <LEVEL>      Set global log level (off, error, warn, info, debug, trace)");
        eprintln!("  --log-cpu <LEVEL>        Set CPU log level");
        eprintln!("  --log-bus <LEVEL>        Set bus/memory log level");
        eprintln!("  --log-ppu <LEVEL>        Set PPU/graphics log level");
        eprintln!("  --log-apu <LEVEL>        Set APU/audio log level");
        eprintln!("  --log-interrupts <LEVEL> Set interrupt log level");
        eprintln!("  --log-stubs <LEVEL>      Set unimplemented feature log level");
        eprintln!("  --log-file <PATH>        Write logs to file instead of stderr");
        eprintln!();
        eprintln!("Debug Dump Options:");
        eprintln!("  --debug-dump-pc <PC>     Dump debug info when PC reaches value (hex: 0x8000 or decimal)");
        eprintln!("  --debug-dump-cycles <N>  Dump debug info after N cycles");
        eprintln!(
            "  --debug-dump-file <PATH> Output file for debug dump (default: debug_dump.txt)"
        );
        eprintln!("                           Dumps full disassembly and memory contents");
        eprintln!();
        eprintln!("Instruction Tracing Options:");
        eprintln!("  --trace-instructions     Enable instruction tracing");
        eprintln!("                           Supported for all systems: NES, Game Boy, GBA, Atari 2600, SMS, SNES, CHIP-8, N64, ColecoVision, SG-1000, MSX, and PC.");
        eprintln!(
            "  --trace-limit <N>        Max instructions to keep in trace buffer (default: 10,000)"
        );
        eprintln!("                           Note: Configurable at runtime via --trace-limit (default: 10,000 instructions).");
        eprintln!("                           Higher limits provide more history but consume more RAM (~32 bytes per instruction).");
        eprintln!("  --trace-dump-file <PATH> File to dump trace (default: trace_dump.txt)");
        eprintln!("                           Automatically dumps when breakpoint is hit or debug dump is triggered.");
        eprintln!(
            "  -b, --breakpoint <ADDR>  Set execution breakpoint at address (can be used multiple times)"
        );
        eprintln!("                           Stops execution and dumps trace when hit. On the Nintendo DS, arm7:<ADDR>");
        eprintln!("                           is for the ARM7 instead of the ARM9, also for the options below.");
        eprintln!(
            "  -r, --read-breakpoint <ADDR>  Set read breakpoint at address (can be used multiple times)"
        );
        eprintln!("                           Breaks when memory at address is read. Useful for debugging memory corruption.");
        eprintln!(
            "  -w, --write-breakpoint <ADDR> Set write breakpoint at address (can be used multiple times)"
        );
        eprintln!("                           Breaks when memory at address is written. Useful for tracking variable changes.");
        eprintln!();
        eprintln!("Environment:");
        eprintln!("  HEMU_DATA_DIR            Folder for config.json, saves and screenshots");
        eprintln!();
        eprintln!("Disk formats:");
        eprintln!("  360k, 720k, 1.2m, 1.44m  Floppy disks, FAT12-formatted");
        eprintln!("  8m ... 127g (e.g. 504m)  Hard disks: partitioned, ready as C:. FAT16 up to");
        eprintln!("                           2g, FAT32 above");
        eprintln!("  <format>-raw             Unformatted (all zeros), for FDISK/FORMAT");
        eprintln!();
        eprintln!("Examples:");
        eprintln!("  hemu game.nes                                  # Load NES ROM (auto-detect)");
        eprintln!(
            "  hemu --no-gui game.nes                         # Load NES ROM without GUI overlay"
        );
        eprintln!(
            "  hemu --benchmark game.nes                      # Benchmark mode (no frame limiter)"
        );
        eprintln!(
            "  hemu test.com                                  # Load DOS COM file (auto-detect)"
        );
        eprintln!("  hemu --system pc test.bin                      # Load binary to PC FloppyB");
        eprintln!(
            "  hemu --system nes game.bin                     # Load binary as NES cartridge"
        );
        eprintln!("  hemu project.hemu                              # Load project file");
        eprintln!("  hemu --system pc                               # Start clean PC system");
        eprintln!("  hemu --log-cpu debug game.nes                  # Load with CPU debug logging");
        eprintln!(
            "  hemu --log-level info game.nes                 # Load with global info logging"
        );
        eprintln!("  hemu --log-cpu trace --log-file trace.log game.nes # Log CPU trace to file");
        eprintln!(
            "  hemu --debug-dump-pc 0x8000 game.nes           # Dump debug info when PC=0x8000"
        );
        eprintln!(
            "  hemu --debug-dump-cycles 10000 game.nes        # Dump debug info after 10000 cycles"
        );
        eprintln!("  hemu --trace-instructions --breakpoint 0x8100 game.sfc");
        eprintln!(
            "                                                 # Trace SNES execution until breakpoint (auto-dumps trace)"
        );
        eprintln!("  hemu --trace-instructions --trace-limit 5000 game.nes");
        eprintln!(
            "                                                 # Keep last 5000 instructions in trace"
        );
        eprintln!(
            "  hemu --slot2 disk.img                          # Load PC with floppy in drive A"
        );
        eprintln!(
            "  hemu --slot2 boot.img --slot4 hdd.img         # Load PC with floppy and hard drive"
        );
        eprintln!("  hemu --bios coleco.rom game.col                # Load ColecoVision with BIOS");
        eprintln!("  hemu --bios bios.sms game.sms                  # Load SMS with BIOS");
        eprintln!("  hemu --bios 5200.rom game.a52                  # Load Atari 5200 with BIOS");
        eprintln!("  hemu --bios custom.bin --slot2 boot.img       # Load PC with custom BIOS");
        eprintln!("  hemu --create-blank-disk floppy.img 1.44m      # Create 1.44MB floppy image");
        eprintln!(
            "  hemu --create-blank-disk hdd.img 504m          # Create 504MB ready-to-use hard disk"
        );
    }

    /// Print version information
    fn print_version() {
        println!("Hemulator v{}", env!("CARGO_PKG_VERSION"));
        println!("Multi-System Emulator");
        println!(
            "Supported systems: {}",
            SystemType::ALL.map(SystemType::name).join(", ")
        );
    }
}

/// Create an N64 system. The RDP is emulated in software and renders into
/// RDRAM, so no GL context is needed.
fn create_n64_system(settings: &Settings) -> emu_n64::N64System {
    let mut system = emu_n64::N64System::new();

    // Apply system-specific settings from config.json "extra" field
    // Example: "n64_frame_cycles": 100000 in config.json
    if let Some(cycles_value) = settings.extra.get("n64_frame_cycles") {
        if let Some(cycles) = cycles_value.as_u64() {
            system.set_frame_cycles(cycles as u32);
        }
    }
    system
}

/// Create an Atari 2600 system
fn create_atari2600_system(_settings: &Settings) -> emu_atari2600::Atari2600System {
    emu_atari2600::Atari2600System::new()
}

fn create_atari5200_system(_settings: &Settings) -> emu_atari5200::Atari5200System {
    emu_atari5200::Atari5200System::new()
}

fn create_megadrive_system(_settings: &Settings) -> emu_megadrive::MegaDriveSystem {
    emu_megadrive::MegaDriveSystem::new()
}

fn create_c64_system(_settings: &Settings) -> emu_c64::C64System {
    emu_c64::C64System::new()
}

/// Helper to update mount_info in tab_manager after mount/unmount operations
/// Write media the guest has modified (e.g. disk images) back to the files they
/// were mounted from.
///
/// Works for any system that reports writable media through
/// `System::modified_media`; `only` limits the flush to one mount point. Files
/// are replaced via a temporary file and rename so a crash can't truncate them.
/// Returns one log line per image written or failed.
/// Make the disk image the "New disk" dialog asked for, save it where the
/// user picks and mount it
fn create_disk_image(
    egui_app: &mut egui_ui::EguiApp,
    sys: &mut EmulatorSystem,
    runtime_state: &mut RuntimeState,
    request: &egui_ui::property_pane::NewDiskRequest,
) {
    use egui_ui::property_pane::NewDiskKind;
    let filesystem = if request.formatted {
        emu_pc::DiskFilesystem::Fat
    } else {
        emu_pc::DiskFilesystem::None
    };
    let serial = volume_serial();
    let whole = |image: Vec<u8>| emu_pc::NewHardDisk {
        size: image.len() as u64,
        start: image,
    };
    let (default_name, image) = match request.kind {
        NewDiskKind::HardDisk { size_mb } => (
            format!("harddisk-{}mb.img", size_mb),
            emu_pc::new_hard_disk(size_mb, filesystem, serial),
        ),
        NewDiskKind::Floppy(format) => (
            "floppy.img".to_string(),
            Ok(whole(emu_pc::create_floppy(format, filesystem, serial))),
        ),
        NewDiskKind::Cassette => (
            "tape.wav".to_string(),
            Ok(whole(emu_core::cassette::Cassette::default().to_wav())),
        ),
        NewDiskKind::Atari => (
            "disk.atr".to_string(),
            Ok(whole(emu_atari800::Atari800System::blank_disk())),
        ),
        NewDiskKind::Msx => (
            "disk.dsk".to_string(),
            Ok(whole(emu_msx::create_disk(serial))),
        ),
        NewDiskKind::Commodore => {
            // The two characters tell disks apart, as with NEW in DOS
            let id = [serial, serial >> 8].map(|n| b'A' + (n & 0xFF) as u8 % 26);
            let disk = emu_core::commodore::disk::Disk::formatted("HEMULATOR", id);
            ("disk.d64".to_string(), Ok(whole(disk.to_bytes())))
        }
    };
    let (kind_name, extension) = match request.kind {
        NewDiskKind::Cassette => ("Cassette tape", "wav"),
        NewDiskKind::Commodore => ("Disk image", "d64"),
        NewDiskKind::Msx => ("Disk image", "dsk"),
        NewDiskKind::Atari => ("Disk image", "atr"),
        _ => ("Disk image", "img"),
    };
    let image = match image {
        Ok(image) => image,
        Err(e) => {
            egui_app
                .status_bar
                .set_message(format!("Cannot create disk: {}", e));
            return;
        }
    };
    let Some(path) = rfd::FileDialog::new()
        .set_title(format!("Save new {}", kind_name.to_lowercase()))
        .set_file_name(&default_name)
        .add_filter(kind_name, &[extension])
        .save_file()
    else {
        return;
    };
    if let Err(e) = write_disk(&path, &image) {
        egui_app.status_bar.set_message(format!(
            "Error writing {}: {}",
            kind_name.to_lowercase(),
            e
        ));
        return;
    }
    for line in flush_disk_images(sys, runtime_state, Some(&request.mount_id)) {
        egui_app.tab_manager.add_log(line);
    }
    let name = path
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or("disk image")
        .to_string();
    // Not through its path: the extension can be that of an archive.
    let mounted = if media::is_large_disk(&request.mount_id, &path) {
        media::insert(sys, &request.mount_id, &path).map(|_| ())
    } else {
        let mut data = image.start;
        data.resize(image.size as usize, 0);
        sys.mount(&request.mount_id, &data)
            .map_err(|e| e.to_string())
    };
    if let Err(e) = mounted {
        egui_app
            .status_bar
            .set_message(format!("Created {} but could not mount it: {}", name, e));
        return;
    }
    runtime_state.set_mount(request.mount_id.clone(), path.to_string_lossy().to_string());
    let message = format!("Created and mounted {}", name);
    egui_app.tab_manager.add_log(message.clone());
    egui_app.status_bar.set_message(message);
    update_tab_mount_info(egui_app, sys, runtime_state);
}

/// Write a new disk to a file, which is replaced if it exists.
fn write_disk(path: &Path, disk: &emu_pc::NewHardDisk) -> std::io::Result<()> {
    let mut file = fs::File::create(path)?;
    storage::write_start(&mut file, &disk.start, disk.size)
}

/// Serial number for a new disk, from the time as with FORMAT
fn volume_serial() -> u32 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_secs() as u32 ^ d.subsec_nanos())
}

/// Ask for a file or folder for a mount point of a new PC.
fn choose_pc_media(mount_id: &str) -> Option<PathBuf> {
    if mount_id == emu_pc::FOLDER_MOUNT {
        let dialog = rfd::FileDialog::new().set_title("Folder for drive D:");
        return dialog.pick_folder();
    }
    let mount_points = emu_pc::PcSystem::new().mount_points();
    let mount = mount_points.iter().find(|mount| mount.id == mount_id)?;
    media_dialog(mount).pick_file()
}

/// Ask for the file for a mount point.
fn choose_media(sys: &EmulatorSystem, mount_id: &str) -> Option<PathBuf> {
    let mount_points = sys.mount_points();
    let mount = mount_points.iter().find(|mount| mount.id == mount_id)?;
    media_dialog(mount).pick_file()
}

/// A dialog for the files that fit in a mount point, also in a zip archive
fn media_dialog(mount: &emu_core::MountPointInfo) -> rfd::FileDialog {
    let mut extensions = mount.extensions.clone();
    if !extensions.iter().any(|extension| extension == "zip") {
        extensions.push("zip".into());
    }
    rfd::FileDialog::new()
        .add_filter(&mount.name, &extensions)
        .add_filter("All Files", &["*"])
}

/// Put a file that the user chose in a mount point of the running system.
/// Returns its name.
fn mount_file(
    sys: &mut EmulatorSystem,
    runtime_state: &mut RuntimeState,
    rom_hash: &mut Option<String>,
    mount_id: &str,
    path: &Path,
) -> Result<String, String> {
    let name = |path: &Path| {
        let name = path.file_name().unwrap_or_default();
        name.to_string_lossy().into_owned()
    };
    let inserted = media::insert(sys, mount_id, path)
        .map_err(|e| format!("Failed to mount {}: {e}", name(path)))?;
    // The game's saves belong to its hash.
    if ["cartridge", "program", "disc"].contains(&mount_id.to_lowercase().as_str()) {
        let hash = loader::game_hash(sys.system_type(), &inserted.data, &inserted.path);
        *rom_hash = Some(hash);
    }
    runtime_state.drop_unmounted(sys);
    let file = inserted.path.to_string_lossy().into_owned();
    runtime_state.set_mount(mount_id.to_string(), file);
    Ok(name(&inserted.path))
}

/// Ask where to save a new PC. The file always gets the extension of projects.
fn choose_pc_file(name: &str) -> Option<Result<PathBuf, String>> {
    let path = rfd::FileDialog::new()
        .set_title("Save the new PC")
        .add_filter("Hemulator Project", &["hemu"])
        .set_file_name(format!("{name}.hemu"))
        .save_file()?;
    Some(with_extension(path, "hemu"))
}

/// A file that the user chose to save to, with the extension added if it has
/// another one
fn with_extension(mut path: PathBuf, extension: &str) -> Result<PathBuf, String> {
    let has_it = path
        .extension()
        .is_some_and(|e| e.eq_ignore_ascii_case(extension));
    if !has_it {
        path.as_mut_os_string().push(format!(".{extension}"));
        // The user was not asked about replacing this file.
        if path.exists() {
            return Err(format!("{} already exists", path.display()));
        }
    }
    Ok(path)
}

/// Work on files that takes a while. The system stands still meanwhile, so that
/// it does not write to them.
struct FileJob {
    /// For the user, such as "Exporting pc.hemupack..."
    title: String,
    work: std::thread::JoinHandle<FileJobResult>,
}

enum FileJobResult {
    /// The package, or what went wrong
    Exported(Result<PathBuf, String>),
    /// The project in the new folder, or what went wrong
    Imported(Result<PathBuf, String>),
}

impl FileJob {
    /// Show the window until the work is done. Returns the result, and whether
    /// the user has closed the window.
    fn wait(
        self,
        backend: &mut Sdl2EguiBackend,
        egui_app: &mut EguiApp,
        settings: &Settings,
    ) -> (FileJobResult, bool) {
        let mut closed = false;
        while !self.work.is_finished() {
            closed |= !backend.handle_events();
            backend.begin_frame();
            let ctx = backend.egui_ctx();
            egui_app.ui(ctx, settings.scaling_mode);
            egui::Modal::new(egui::Id::unique("file_job")).show(ctx, |ui| {
                ui.horizontal(|ui| {
                    ui.spinner();
                    ui.label(&self.title);
                });
            });
            backend.end_frame();
            std::thread::sleep(Duration::from_millis(30));
        }
        // Nothing that was done meanwhile counts.
        egui_app.menu_bar.take_action();
        backend.take_dropped_files();
        let result = self.work.join();
        let result = result.unwrap_or_else(|panic| std::panic::resume_unwind(panic));
        (result, closed)
    }
}

/// Ask where to save a package, and start writing it. Returns nothing if the user
/// cancels.
fn export_package(
    sys: &EmulatorSystem,
    project: hemu_project::HemuProject,
    items: &[egui_ui::package_dialog::PackageItem],
    current_project: Option<&Path>,
) -> Option<Result<FileJob, String>> {
    let stem = current_project.and_then(Path::file_stem);
    let stem = stem.map_or(sys.system_name().into(), |stem| stem.to_string_lossy());
    let mut dialog = rfd::FileDialog::new()
        .set_title("Export as Package")
        .add_filter("Hemulator Package", &[package::EXTENSION])
        .set_file_name(format!("{stem}.{}", package::EXTENSION));
    if let Some(folder) = current_project.and_then(Path::parent) {
        dialog = dialog.set_directory(folder);
    }
    let path = with_extension(dialog.save_file()?, package::EXTENSION);
    Some(path.and_then(|path| {
        let package = package::prepare(sys, project, items, &stem)?;
        let name = path.file_name().unwrap_or_default().to_string_lossy();
        Ok(FileJob {
            title: format!("Exporting {name}..."),
            work: std::thread::spawn(move || {
                FileJobResult::Exported(package.write(&path).map(|()| path))
            }),
        })
    }))
}

/// Ask where to unpack a package, and start. Returns nothing if the user cancels.
fn import_package(package: PathBuf) -> Option<FileJob> {
    let package = hemu_project::absolute(&package);
    let stem = package.file_stem().unwrap_or_default().to_string_lossy();
    let mut dialog =
        rfd::FileDialog::new().set_title(format!("Choose where to put the new folder \"{stem}\""));
    if let Some(folder) = package.parent() {
        dialog = dialog.set_directory(folder);
    }
    let parent = dialog.pick_folder()?;
    Some(FileJob {
        title: format!("Unpacking {stem}..."),
        work: std::thread::spawn(move || {
            FileJobResult::Imported(package::unpack(&package, &parent))
        }),
    })
}

/// Disk image for `--create-blank-disk <path> <format>`. Formats: floppy
/// sizes 360k, 720k, 1.2m, 1.44m (FAT12) and hard disk sizes such as 100m,
/// 504m or 2g (partitioned, FAT16), or 8g (FAT32). Add "-raw" for an all-zero image.
fn create_disk_from_cli(format: &str) -> Result<(emu_pc::NewHardDisk, String), String> {
    let format = format.to_lowercase();
    let (size, raw) = match format.strip_suffix("-raw") {
        Some(size) => (size, true),
        None => (format.as_str(), false),
    };
    let filesystem = if raw {
        emu_pc::DiskFilesystem::None
    } else {
        emu_pc::DiskFilesystem::Fat
    };
    let kind = if raw { "blank" } else { "formatted" };
    let floppy = match size {
        "360k" => Some(emu_pc::FloppyFormat::Floppy360K),
        "720k" => Some(emu_pc::FloppyFormat::Floppy720K),
        "1.2m" => Some(emu_pc::FloppyFormat::Floppy1_2M),
        "1.44m" => Some(emu_pc::FloppyFormat::Floppy1_44M),
        _ => None,
    };
    if let Some(f) = floppy {
        let start = emu_pc::create_floppy(f, filesystem, 0x4845_4D55);
        let disk = emu_pc::NewHardDisk {
            size: start.len() as u64,
            start,
        };
        return Ok((disk, format!("{} {} floppy", kind, size.to_uppercase())));
    }
    let mb = if let Some(n) = size.strip_suffix('g') {
        n.parse::<u32>().ok().and_then(|g| g.checked_mul(1024))
    } else {
        size.strip_suffix('m').and_then(|n| n.parse::<u32>().ok())
    };
    let mb = mb.ok_or_else(|| format!("Unknown disk format '{}'", format))?;
    // Sizes are rounded down to whole cylinders; "2g" means the FAT16 maximum
    let mb = if mb == 2048 { emu_pc::MAX_FAT16_MB } else { mb };
    let disk = emu_pc::new_hard_disk(mb, filesystem, 0x4845_4D55).map_err(|e| e.to_string())?;
    Ok((disk, format!("{} {} MB hard disk", kind, mb)))
}

fn save_state_to_slot(
    sys: &mut EmulatorSystem,
    rom_hash: Option<&str>,
    runtime_state: &RuntimeState,
    slot: u8,
) -> Result<String, String> {
    let owner = state_owner(sys, rom_hash, runtime_state)?;
    let state = serde_json::to_vec(&sys.save_state()).map_err(|e| e.to_string())?;
    GameSaves::of(&owner)
        .save(slot, &state)
        .map_err(|e| format!("Error saving state: {e}"))?;
    if let EmulatorSystem::PC(pc) = sys {
        keep_pc_disk_pieces(pc, &owner);
    }
    Ok(format!("Saved to slot {slot}"))
}

fn load_state_from_slot(
    sys: &mut EmulatorSystem,
    rom_hash: Option<&str>,
    runtime_state: &RuntimeState,
    slot: u8,
) -> Result<String, String> {
    let owner = state_owner(sys, rom_hash, runtime_state)?;
    let error = |e: &dyn std::fmt::Display| format!("Error loading state: {e}");
    let saves = GameSaves::of(&owner);
    let data = saves.load(slot).map_err(|e| error(&e))?;
    let state = serde_json::from_slice(&data).map_err(|e| error(&e))?;
    let mut disk_back = false;
    if let EmulatorSystem::PC(pc) = sys {
        // What the hard disk held when the state was saved
        let pieces = pc.missing_disk_pieces(&state);
        disk_back = pc.hard_disks_differ(&state);
        for piece in pieces {
            if let Some(data) = saves.piece(&piece.file_name()) {
                pc.give_disk_piece(piece, data);
            }
        }
    }
    sys.load_state(&state).map_err(|e| error(&e))?;
    Ok(match disk_back {
        true => format!("Loaded from slot {slot}, hard disk too"),
        false => format!("Loaded from slot {slot}"),
    })
}

/// Tell the PC which pieces of its hard disks its save states consist of, so
/// that it keeps them when it writes over them, and remove the stored pieces
/// that no state needs any more.
fn keep_pc_disk_pieces(pc: &mut emu_pc::PcSystem, owner: &str) {
    let saves = GameSaves::of(owner);
    let states = saves.states();
    let pieces = states.iter();
    let pieces: Vec<_> = pieces
        .flat_map(|state| emu_pc::PcSystem::disk_pieces_of_state(state))
        .collect();
    saves.keep_only_pieces(&pieces.iter().map(|piece| piece.file_name()).collect());
    pc.keep_disk_pieces(pieces);
}

/// Store the pieces of the hard disks that the PC has kept for its save
/// states. To be done before the changed disk is written to its file.
pub(crate) fn store_pc_disk_pieces(
    sys: &mut EmulatorSystem,
    owner: Option<&str>,
) -> Result<(), String> {
    let EmulatorSystem::PC(pc) = sys else {
        return Ok(());
    };
    let pieces = pc.new_disk_pieces();
    if pieces.is_empty() {
        return Ok(());
    }
    // Without a place for them they stay in memory
    let Some(owner) = owner else {
        return Ok(());
    };
    let saves = GameSaves::of(owner);
    for (piece, data) in pieces {
        let stored = saves.store_piece(&piece.file_name(), data);
        stored.map_err(|e| format!("Failed to keep the hard disk for the save states: {e}"))?;
    }
    pc.disk_pieces_stored();
    Ok(())
}

/// Times of the save states of `owner` for the menu
fn slot_times(owner: &str) -> Vec<Option<String>> {
    let text = |time| {
        let time = chrono::DateTime::<chrono::Local>::from(time);
        time.format("%Y-%m-%d %H:%M").to_string()
    };
    let times = GameSaves::of(owner).times();
    times.map(|time| time.map(text)).into()
}

/// Name of the folder with the save states that can be used now: the hash of
/// the game, or a name for the PC
fn state_owner(
    sys: &EmulatorSystem,
    rom_hash: Option<&str>,
    runtime_state: &RuntimeState,
) -> Result<String, String> {
    if let EmulatorSystem::PC(pc) = sys {
        if !pc.supports_save_states() {
            let large = "Save states cannot be used with a hard disk of 2 GB or more";
            return Err(large.to_string());
        }
        let owner = pc_state_owner(runtime_state);
        return owner.ok_or_else(|| "Insert a disk to use save states".to_string());
    }
    if !sys.supports_save_states() {
        return Err("Save states are not supported for this system".to_string());
    }
    let hash = rom_hash.ok_or_else(|| "Load a game to use save states".to_string())?;
    Ok(hash.to_string())
}

/// A PC has no game that stays the same: its disks change. Its save states
/// belong to its project, or without one to its first disk, by the place of
/// that file.
pub(crate) fn pc_state_owner(runtime_state: &RuntimeState) -> Option<String> {
    let project = runtime_state.current_project_path.clone();
    let disks = [
        "HardDrive",
        emu_pc::FOLDER_MOUNT,
        "FloppyA",
        "FloppyB",
        "CDROM",
    ];
    let mut disks = disks.iter().filter_map(|id| runtime_state.get_mount(id));
    let path = project.or_else(|| disks.next().map(PathBuf::from))?;
    let path = std::path::absolute(&path).unwrap_or(path);
    let place = path.to_string_lossy();
    Some(format!("pc-{}", GameSaves::rom_hash(place.as_bytes())))
}

fn update_tab_mount_info(
    egui_app: &mut egui_ui::EguiApp,
    sys: &EmulatorSystem,
    runtime_state: &RuntimeState,
) {
    let mount_points = sys.mount_points();
    let mount_info: Vec<egui_ui::MountInfo> = mount_points
        .into_iter()
        .map(|mp| {
            let mounted_file = runtime_state.current_mounts.get(&mp.id).cloned();
            egui_ui::MountInfo {
                id: mp.id,
                name: mp.name,
                extensions: mp.extensions,
                required: mp.required,
                mounted_file,
            }
        })
        .collect();
    egui_app.tab_manager.update_mount_info(mount_info);
}

/// Helper to configure UI state after system creation
/// This consolidates common state updates that happen for all systems
fn configure_system_ui(
    egui_app: &mut egui_ui::EguiApp,
    sys: &EmulatorSystem,
    system_name: &str,
    rom_loaded: &mut bool,
    status_message: &str,
    runtime_state: &RuntimeState,
) {
    *rom_loaded = true;
    // The last picture of the previous system
    egui_app.screen.clear();
    egui_app.property_pane.reset_choices();
    egui_app.property_pane.system_name = system_name.to_string();
    egui_app.status_bar.set_message(status_message.to_string());

    // Update tab_manager state immediately so welcome screen shows correctly
    egui_app.set_system_loaded(*rom_loaded, system_name);

    // Update mount_info immediately so the welcome screen can check if cartridge is needed
    update_tab_mount_info(egui_app, sys, runtime_state);
}

/// Helper function to create EnhancedDebugState from a Debugger
fn create_enhanced_debug_state(
    system_name: &str,
    debugger: &dyn emu_core::debug::Debugger,
    system: &EmulatorSystem,
) -> system_adapter::EnhancedDebugState {
    let cpu_state = debugger.get_cpu_state();
    let memory_regions = debugger.get_memory_regions();

    // Disassemble instructions around the current PC.
    //
    // Note: this is an *approximate* centering:
    // - We start 32 bytes before PC (clamped to 0 via `saturating_sub`).
    // - We request 20 instructions from that starting address.
    //
    // On CPUs with variable-length instructions (e.g. 1–3 bytes), this does
    // not guarantee that PC will appear exactly in the middle of the rendered
    // disassembly, and early addresses (PC < 32) cannot be centered at all.
    // This trade-off keeps the implementation simple while still providing
    // useful context around the current PC.
    let pc = cpu_state.pc;
    let disassembly = debugger.disassemble_range(pc.saturating_sub(32), 20);

    let mut enhanced_state = system_adapter::EnhancedDebugState::new(system_name);
    enhanced_state.cpu_state = Some(cpu_state);
    enhanced_state.memory_regions = memory_regions;
    enhanced_state.disassembly = disassembly;
    enhanced_state.current_pc = pc;
    enhanced_state.breakpoints = system.get_breakpoints();
    enhanced_state.processors = debugger.processors();
    enhanced_state.processor = debugger.processor();

    enhanced_state
}

/// Apply CLI debugging options to a system
fn apply_debug_options(sys: &mut EmulatorSystem, cli_args: &CliArgs) -> Result<(), String> {
    if cli_args.trace_instructions {
        for tracer in sys.instruction_tracers_mut() {
            tracer.set_enabled(true);
            if let Some(limit) = cli_args.trace_limit {
                tracer.set_max_history(limit);
            }
        }
    }

    use emu_core::breakpoints::{Breakpoint, BreakpointType};
    for (places, breakpoint_type) in [
        (&cli_args.breakpoints, BreakpointType::Execute),
        (&cli_args.read_breakpoints, BreakpointType::Read),
        (&cli_args.write_breakpoints, BreakpointType::Write),
    ] {
        for place in places {
            let processor = place.find_processor(sys.processors())?;
            sys.breakpoint_manager_mut(processor).add(Breakpoint {
                address: place.address,
                breakpoint_type,
            });
        }
    }
    Ok(())
}

/// Generate a comprehensive debug dump with disassembly and memory contents
/// Also captures a screenshot of the current frame state
fn generate_debug_dump(
    system_adapter: &EmulatorSystem,
    output_file: &str,
    cycle_count: u64,
    frame: Option<&Frame>,
) -> std::io::Result<()> {
    use std::fs::File;
    use std::io::Write;

    let mut file = File::create(output_file)?;

    writeln!(file, "===============================================")?;
    writeln!(file, "       HEMULATOR DEBUG DUMP")?;
    writeln!(file, "===============================================")?;
    writeln!(file)?;
    writeln!(
        file,
        "Timestamp: {}",
        chrono::Local::now().format("%Y-%m-%d %H:%M:%S")
    )?;
    writeln!(file, "Cycle Count: {}", cycle_count)?;

    // Save screenshot if frame buffer is available
    if let Some(frame) = frame {
        let system_name = system_adapter.system_name();
        match save_screenshot(frame, system_name) {
            Ok(path) => {
                writeln!(file, "Screenshot: {}", path)?;
            }
            Err(e) => {
                writeln!(file, "Screenshot: Failed to save ({}) ", e)?;
            }
        }
    } else {
        writeln!(file, "Screenshot: No frame buffer available")?;
    }

    writeln!(file)?;

    // Get debugger if available
    if let Some(debugger) = system_adapter.debugger() {
        let cpu_state = debugger.get_cpu_state();

        writeln!(file, "===============================================")?;
        writeln!(file, "       CPU STATE")?;
        writeln!(file, "===============================================")?;
        writeln!(file)?;
        if let Some(name) = debugger.processors().get(debugger.processor()) {
            writeln!(file, "Processor: {name}")?;
        }
        writeln!(file, "Program Counter: ${:04X}", cpu_state.pc)?;
        writeln!(file)?;

        writeln!(file, "Registers:")?;
        for reg in &cpu_state.registers {
            writeln!(
                file,
                "  {} = ${:0width$X}",
                reg.name,
                reg.value,
                width = (reg.width / 4) as usize
            )?;
        }
        writeln!(file)?;

        writeln!(file, "Flags:")?;
        for (name, value) in &cpu_state.flags.flags {
            writeln!(file, "  {} = {}", name, if *value { "1" } else { "0" })?;
        }
        writeln!(file)?;

        // Disassembly around current PC
        writeln!(file, "===============================================")?;
        writeln!(file, "       DISASSEMBLY (±100 instructions from PC)")?;
        writeln!(file, "===============================================")?;
        writeln!(file)?;

        let start_addr = cpu_state.pc.saturating_sub(200);
        let instructions = debugger.disassemble_range(start_addr, 200);

        for instr in instructions {
            let marker = if instr.address == cpu_state.pc {
                "▶"
            } else {
                " "
            };
            let bytes_str: String = instr
                .bytes
                .iter()
                .map(|b| format!("{:02X}", b))
                .collect::<Vec<_>>()
                .join(" ");

            let comment = instr
                .comment
                .as_ref()
                .map(|c| format!(" ; {}", c))
                .unwrap_or_default();

            writeln!(
                file,
                "{} {:04X}  {:12}  {}{}",
                marker, instr.address, bytes_str, instr.mnemonic, comment
            )?;
        }
        writeln!(file)?;

        // Memory dump
        writeln!(file, "===============================================")?;
        writeln!(file, "       MEMORY REGIONS")?;
        writeln!(file, "===============================================")?;
        writeln!(file)?;

        let regions = debugger.get_memory_regions();
        for region in &regions {
            writeln!(
                file,
                "--- {} (${:04X}-${:04X}, {} bytes) ---",
                region.name,
                region.start,
                region.end,
                region.size()
            )?;
            writeln!(file, "Description: {}", region.description)?;
            writeln!(
                file,
                "Access: {}",
                match (region.readable, region.writable) {
                    (true, true) => "R/W",
                    (true, false) => "R",
                    (false, true) => "W",
                    (false, false) => "-",
                }
            )?;
            writeln!(file)?;

            if region.readable {
                // Dump memory in hex format (16 bytes per line)
                let size = region.size().min(256 * 1024) as usize; // Limit to 256KB per region
                if let Some(data) = debugger.read_memory(region.start, size) {
                    for (offset, chunk) in data.chunks(16).enumerate() {
                        let addr: u32 = region.start + (offset * 16) as u32;
                        write!(file, "{:04X}:  ", addr)?;

                        // Hex bytes
                        for (i, byte) in chunk.iter().enumerate() {
                            write!(file, "{:02X} ", byte)?;
                            if i == 7 {
                                write!(file, " ")?; // Extra space at halfway point
                            }
                        }

                        // Padding for incomplete lines
                        for i in chunk.len()..16 {
                            write!(file, "   ")?;
                            if i == 7 {
                                write!(file, " ")?;
                            }
                        }

                        // ASCII representation
                        write!(file, " |")?;
                        for byte in chunk {
                            let ch: char = if *byte >= 32 && *byte < 127 {
                                *byte as char
                            } else {
                                '.'
                            };
                            write!(file, "{}", ch)?;
                        }
                        writeln!(file, "|")?;
                    }
                } else {
                    writeln!(file, "(Memory read failed)")?;
                }
            } else {
                writeln!(file, "(Not readable)")?;
            }
            writeln!(file)?;
        }
    } else {
        writeln!(file, "Debug interface not available for this system.")?;
    }

    writeln!(file, "===============================================")?;
    writeln!(file, "       END OF DEBUG DUMP")?;
    writeln!(file, "===============================================")?;

    Ok(())
}

/// Connect the queue to the sound device. Without one the emulator keeps running
/// silently: the queue has no consumer and drops what exceeds its maximum fill.
fn open_audio(audio: &audio_out::AudioQueue) -> Option<rodio::MixerDeviceSink> {
    match DeviceSinkBuilder::open_default_sink() {
        Ok(sink) => {
            sink.mixer().add(audio.stream());
            Some(sink)
        }
        Err(e) => {
            eprintln!("Warning: Failed to initialize audio: {e}. Audio will be disabled.");
            None
        }
    }
}

/// Emulation goes no further: tell why, and do not try it again every frame. That
/// is done after the next thing the user does, such as a reset or another game.
fn stop_on_error(error: &dyn std::error::Error, state: &mut RuntimeState, app: &mut EguiApp) {
    let message = format!("Emulation stopped: {error}");
    eprintln!("{message}");
    app.tab_manager.add_log(message.clone());
    app.status_bar.set_error(message);
    state.stopped = true;
}

/// Why `--no-gui` has nothing to show
fn nothing_to_run(sys: &EmulatorSystem, system_chosen: bool) -> String {
    if !system_chosen {
        return "--no-gui needs a game, a project or a system. See hemu --help.".to_string();
    }
    let mounts = sys.mount_points().into_iter();
    let missing: Vec<String> = mounts
        .filter(|mount| mount.required && !sys.is_mounted(&mount.id))
        .map(|mount| mount.name)
        .collect();
    format!("{} needs: {}", sys.display_name(), missing.join(", "))
}

fn main() {
    crash::install();

    // Parse command-line arguments
    let cli_args = CliArgs::parse(env::args().skip(1)).unwrap_or_else(|e| {
        eprintln!("Error: {e}. See hemu --help.");
        std::process::exit(1);
    });

    // Handle --help
    if cli_args.show_help {
        CliArgs::print_usage();
        std::process::exit(0);
    }

    // Handle --version
    if cli_args.show_version {
        CliArgs::print_version();
        std::process::exit(0);
    }

    // Handle --create-blank-disk command
    if let Some((path, format_str)) = &cli_args.create_blank_disk {
        match create_disk_from_cli(format_str) {
            Ok((disk, description)) => {
                if let Err(e) = write_disk(Path::new(path), &disk) {
                    eprintln!("Error creating disk image: {}", e);
                    std::process::exit(1);
                }
                println!("Created {}: {}", description, path);
                std::process::exit(0);
            }
            Err(e) => {
                eprintln!("Error: {}", e);
                eprintln!();
                CliArgs::print_usage();
                std::process::exit(1);
            }
        }
    }

    // Initialize the new logging system from command-line arguments
    let log_config = emu_core::logging::LogConfig::global();

    // Parse and set log levels from CLI args
    if let Some(ref level_str) = cli_args.log_level {
        if let Some(level) = emu_core::logging::LogLevel::from_str(level_str) {
            log_config.set_global_level(level);
            eprintln!("Global log level: {:?}", level);
        } else {
            eprintln!("Warning: Invalid log level '{}', using 'off'", level_str);
        }
    }

    // Configure category-specific log levels
    for (opt_level_str, category, name) in [
        (
            &cli_args.log_cpu,
            emu_core::logging::LogCategory::CPU,
            "CPU",
        ),
        (
            &cli_args.log_bus,
            emu_core::logging::LogCategory::Bus,
            "Bus",
        ),
        (
            &cli_args.log_ppu,
            emu_core::logging::LogCategory::PPU,
            "PPU",
        ),
        (
            &cli_args.log_apu,
            emu_core::logging::LogCategory::APU,
            "APU",
        ),
        (
            &cli_args.log_interrupts,
            emu_core::logging::LogCategory::Interrupts,
            "Interrupts",
        ),
        (
            &cli_args.log_stubs,
            emu_core::logging::LogCategory::Stubs,
            "Stubs",
        ),
    ] {
        if let Some(ref level_str) = opt_level_str {
            if let Some(level) = emu_core::logging::LogLevel::from_str(level_str) {
                log_config.set_level(category, level);
                eprintln!("{} log level: {:?}", name, level);
            } else {
                eprintln!(
                    "Warning: Invalid {} log level '{}', using 'off'",
                    name, level_str
                );
            }
        }
    }

    // Configure log file if specified
    if let Some(ref log_file_path) = cli_args.log_file {
        use std::path::PathBuf;
        let path = PathBuf::from(log_file_path);
        match log_config.set_log_file(path) {
            Ok(()) => {
                eprintln!("Logging to file: {}", log_file_path);
            }
            Err(e) => {
                eprintln!("Error: Failed to open log file '{}': {}", log_file_path, e);
                std::process::exit(1);
            }
        }
    }

    // Print benchmark mode message
    if cli_args.benchmark {
        eprintln!("==========================================");
        eprintln!("  BENCHMARK MODE: Frame limiter disabled");
        eprintln!("  Press F10 to see raw FPS performance");
        eprintln!("==========================================");
        eprintln!();
    }

    // Load settings
    let (mut settings, config_problem) = Settings::load();
    if let Some(problem) = &config_problem {
        eprintln!("Warning: {problem}");
    }

    // Save settings immediately to ensure config.json exists
    // (if it didn't exist, Settings::load() created defaults)
    if let Err(e) = settings.save() {
        eprintln!("Warning: Failed to save config.json: {}", e);
    }

    // Configure rate limit from settings
    log_config.set_rate_limit(settings.log_rate_limit);

    // Create runtime state for tracking current project and mounts
    let mut runtime_state = RuntimeState::new();

    let mut sys: EmulatorSystem = EmulatorSystem::NES(Box::default());
    let mut rom_hash: Option<String> = None;
    let mut rom_loaded = false;
    let mut status_message = String::new();

    // The system the user asked for starts even without a game.
    let system = cli_args.system.as_deref().map(|name| {
        SystemType::from_name(name).unwrap_or_else(|| {
            eprintln!("Error: Unknown system '{name}'");
            eprintln!("Valid systems: {}", system_ids());
            std::process::exit(1);
        })
    });
    if let Some(system) = system {
        sys = create_system(system, &settings);
        rom_loaded = true;
        status_message = format!("Clean {} system started", system.name());
        println!("{status_message}");
    }

    let mut load_failed = false;
    let mut project_display = None;
    let mut project_problems = Vec::new();
    let mut package_to_open = None;

    if let Some(path) = cli_args.rom_path.as_ref().map(PathBuf::from) {
        if package::is_package(&path) {
            if cli_args.no_gui {
                eprintln!("Import the package without --no-gui first. Then open its project");
                load_failed = true;
            } else {
                package_to_open = Some(path);
            }
        } else if hemu_project::is_project(&path) {
            match project::open(&path, &settings) {
                Ok(opened) => {
                    for problem in &opened.problems {
                        eprintln!("{problem}");
                    }
                    println!("Loaded project: {}", path.display());
                    sys = opened.sys;
                    runtime_state = opened.runtime_state;
                    rom_hash = opened.rom_hash;
                    rom_loaded = true;
                    project_display = opened.display;
                    project_problems = opened.problems;
                    status_message = "Project loaded".to_string();
                    if let Some(path) = &runtime_state.current_project_path {
                        settings.add_recent_file(path.to_string_lossy().into_owned());
                    }
                    if let Err(e) = settings.save() {
                        eprintln!("Warning: Failed to save settings: {}", e);
                    }
                }
                Err(e) => {
                    status_message = format!("Failed to load project: {e}");
                    eprintln!("{status_message}");
                    load_failed = true;
                }
            }
        } else {
            let request = loader::Request {
                path: &path,
                system,
                current: None,
                bios: cli_args.bios_path.as_deref().map(Path::new),
            };
            match loader::load(request, &settings) {
                Ok(game) => {
                    settings.add_recent_file(game.path.to_string_lossy().into_owned());
                    if let Err(e) = settings.save() {
                        eprintln!("Warning: Failed to save settings: {}", e);
                    }
                    status_message = game.start(&mut sys, &mut runtime_state, &mut rom_hash);
                    rom_loaded = true;
                    println!("{status_message}");
                }
                Err(e) => {
                    eprintln!("{e}");
                    status_message = e;
                    load_failed = true;
                }
            }
        }
    }

    // Apply debug options after ROM loading
    let apply_debug_options = |sys: &mut EmulatorSystem| {
        if let Err(error) = apply_debug_options(sys, &cli_args) {
            eprintln!("Error: {error}");
            std::process::exit(1);
        }
    };
    if rom_loaded {
        apply_debug_options(&mut sys);
    }

    // Handle slot-based loading (primarily for PC system)
    // If any slot arguments or bios argument are provided, auto-select PC mode if no ROM was loaded
    let has_slot_args = cli_args.slot1.is_some()
        || cli_args.slot2.is_some()
        || cli_args.slot3.is_some()
        || cli_args.slot4.is_some()
        || cli_args.slot5.is_some()
        || cli_args.bios_path.is_some();

    if has_slot_args && !rom_loaded {
        // Auto-select PC mode when slot files are provided
        let pc_sys = emu_pc::PcSystem::new();
        sys = EmulatorSystem::PC(Box::new(pc_sys));
        rom_loaded = true;
        println!("Auto-selected PC mode for slot-based loading");
    }

    // Load slot files for PC system
    if let EmulatorSystem::PC(_) = sys {
        let bios = cli_args.bios_path.as_ref().or(cli_args.slot1.as_ref());
        for (id, file) in [
            ("BIOS", bios),
            ("FloppyA", cli_args.slot2.as_ref()),
            ("FloppyB", cli_args.slot3.as_ref()),
            ("HardDrive", cli_args.slot4.as_ref()),
            (emu_pc::FOLDER_MOUNT, cli_args.slot5.as_ref()),
        ] {
            let Some(file) = file else { continue };
            match media::insert(&mut sys, id, Path::new(file)) {
                Ok(inserted) => {
                    for message in inserted.messages {
                        eprintln!("{message}");
                    }
                    let file = inserted.path.to_string_lossy().into_owned();
                    println!("Loaded {id} from: {file}");
                    runtime_state.set_mount(id.to_string(), file);
                }
                Err(e) => {
                    eprintln!("Failed to load {id} from {file}: {e}");
                    load_failed = true;
                }
            }
        }

        // Save settings if any slot was loaded
        if has_slot_args {
            if let Err(e) = settings.save() {
                eprintln!("Warning: Failed to save settings: {}", e);
            }
        }
    }

    // Apply debug options after slot loading
    if has_slot_args {
        apply_debug_options(&mut sys);
    }

    // Get resolution from the system
    let (width, height) = sys.resolution();

    // Window size is user-resizable and persisted; buffer size stays at native resolution.
    let (window_width, window_height) = match &project_display {
        Some(display) => (display.window_width, display.window_height),
        None => (settings.window_width, settings.window_height),
    };
    let window_width = window_width.max(width);
    let window_height = window_height.max(height);

    // ===== HEADLESS MODE FOR DEBUG DUMP =====
    // If debug dump is requested or breakpoints are set, run without GUI for faster execution
    if cli_args.debug_dump_pc.is_some()
        || cli_args.debug_dump_cycles.is_some()
        || cli_args.has_breakpoints()
    {
        eprintln!("Running in headless mode for debug dump...");

        if !rom_loaded {
            eprintln!("Error: No ROM loaded. Debug dump requires a loaded ROM.");
            std::process::exit(1);
        }

        const MAX_FRAMES: u32 = 7200;
        let mut frames = 0;
        let mut total_cycles: u64 = 0;
        let dump_file = cli_args
            .debug_dump_file
            .as_deref()
            .unwrap_or("debug_dump.txt");

        // Determine trigger condition
        let trigger_pc = cli_args.debug_dump_pc;
        let trigger_cycles = cli_args.debug_dump_cycles;

        eprintln!("Debug dump will be triggered:");
        if let Some(pc) = trigger_pc {
            eprintln!("  - When PC = ${:04X}", pc);
        }
        if let Some(cycles) = trigger_cycles {
            eprintln!("  - After {} cycles", cycles);
        }
        if cli_args.has_breakpoints() {
            eprintln!("  - When any breakpoint is hit:");
            for (kind, places) in [
                ("", &cli_args.breakpoints),
                ("read from ", &cli_args.read_breakpoints),
                ("write to ", &cli_args.write_breakpoints),
            ] {
                for place in places {
                    eprintln!("    - {kind}{place}");
                }
            }
        }
        eprintln!("  - Output file: {}", dump_file);
        eprintln!();

        // Apply debug options (tracing, breakpoints) before starting emulation
        apply_debug_options(&mut sys);

        // Track the latest frame for screenshot on dump
        let mut latest_frame: Option<Frame> = None;

        // Run emulation loop until trigger condition is met
        loop {
            // Step one frame
            match sys.step_frame() {
                Ok(frame) => {
                    // Store the latest frame for screenshot (move pixels instead of cloning)
                    latest_frame = Some(frame);

                    // Get actual CPU cycles from the system
                    total_cycles = sys.get_total_cycles();

                    // Check for trigger conditions
                    let breakpoint_hit = sys.check_breakpoint();
                    let should_dump =
                        if let (Some(pc_trigger), Some(debugger)) = (trigger_pc, sys.debugger()) {
                            let cpu_state = debugger.get_cpu_state();
                            cpu_state.pc == pc_trigger
                        } else {
                            false
                        } || if let Some(cycle_trigger) = trigger_cycles {
                            total_cycles >= cycle_trigger
                        } else {
                            false
                        } || breakpoint_hit.is_some();

                    if should_dump {
                        if let Some(stop) = breakpoint_hit {
                            eprintln!("Stopped at {stop} after {total_cycles} cycles");
                        } else {
                            eprintln!("Trigger condition met at {} cycles", total_cycles);
                        }
                        eprintln!("Generating debug dump...");

                        // Dump instruction trace if tracing was enabled
                        if let Some(tracer) = sys.get_instruction_tracer() {
                            if tracer.is_enabled() {
                                let trace_file = cli_args
                                    .trace_dump_file
                                    .as_deref()
                                    .unwrap_or("trace_dump.txt");
                                eprintln!("Dumping instruction trace to {}...", trace_file);
                                match tracer.dump_to_file(trace_file) {
                                    Ok(()) => {
                                        eprintln!("✓ Instruction trace written to {}", trace_file);
                                    }
                                    Err(e) => {
                                        eprintln!("✗ Failed to write trace dump: {}", e);
                                    }
                                }
                            }
                        }

                        match generate_debug_dump(
                            &sys,
                            dump_file,
                            total_cycles,
                            latest_frame.as_ref(),
                        ) {
                            Ok(()) => {
                                eprintln!("✓ Debug dump written successfully to {}", dump_file);
                                std::process::exit(0);
                            }
                            Err(e) => {
                                eprintln!("✗ Failed to write debug dump: {}", e);
                                std::process::exit(1);
                            }
                        }
                    }

                    // Progress indicator every 1000 cycles
                    if total_cycles.is_multiple_of(1000) {
                        eprint!("\rCycles: {}...", total_cycles);
                    }
                }
                Err(e) => {
                    eprintln!("\nEmulation error after {} cycles: {}", total_cycles, e);
                    eprintln!("Generating debug dump at error point...");

                    match generate_debug_dump(&sys, dump_file, total_cycles, latest_frame.as_ref())
                    {
                        Ok(()) => {
                            eprintln!("✓ Debug dump written to {}", dump_file);
                            std::process::exit(1);
                        }
                        Err(dump_err) => {
                            eprintln!("✗ Failed to write debug dump: {}", dump_err);
                            std::process::exit(1);
                        }
                    }
                }
            }

            // An address may never be reached. A number of cycles always is.
            frames += 1;
            if frames > MAX_FRAMES && (trigger_cycles.is_none() || total_cycles == 0) {
                eprintln!("\nNo dump: nothing triggered it in {MAX_FRAMES} frames.");
                eprintln!(
                    "Current PC: ${:04X}",
                    sys.debugger().map(|d| d.get_cpu_state().pc).unwrap_or(0)
                );
                std::process::exit(1);
            }
        }
    }
    // ===== END HEADLESS MODE =====

    // Without the GUI there is no other way to choose a game.
    if cli_args.no_gui && (load_failed || !rom_loaded || !sys.has_required_mounts()) {
        if !load_failed {
            eprintln!("Error: {}", nothing_to_run(&sys, rom_loaded));
        }
        std::process::exit(1);
    }

    let title = if cli_args.no_gui {
        format!("Hemulator - {}", sys.display_name())
    } else {
        "Hemulator - Multi-System Emulator".to_string()
    };

    // Create egui backend
    let mut egui_backend =
        match Sdl2EguiBackend::new(&title, window_width as u32, window_height as u32) {
            Ok(w) => w,
            Err(e) => {
                eprintln!("Failed to create egui window: {}", e);
                std::process::exit(1);
            }
        };
    if cli_args.benchmark {
        egui_backend.disable_vsync();
    }
    if cli_args.fullscreen {
        match egui_backend.set_fullscreen(true) {
            Ok(()) => settings.fullscreen = true,
            Err(e) => eprintln!("Failed to enable fullscreen: {e}"),
        }
    }

    // Ensure egui_extras image loaders are installed for this egui context.
    // Some platforms/paths may create contexts elsewhere; installing here
    // is a defensive measure so `egui::include_image!` works at runtime.
    egui_extras::install_image_loaders(egui_backend.egui_ctx());

    // Initialize egui app
    let mut egui_app = EguiApp::new();
    egui_app.no_gui = cli_args.no_gui;
    egui_app.property_pane.system_name = sys.display_name().to_string();
    egui_app.set_system_loaded(rom_loaded, sys.display_name()); // Initialize menu state based on whether system is loaded

    let gpu_name = egui_backend.gpu_name();
    if window_backend::is_software_gpu(&gpu_name) {
        egui_app.tab_manager.add_log(format!(
            "The window is drawn by the CPU ({gpu_name}). Install a graphics driver if the picture is slow."
        ));
    }
    egui_app.property_pane.gpu_name = gpu_name;
    egui_app.show_panels(settings.panels);
    egui_app.menu_bar.square_pixels = settings.square_pixels;
    egui_app.menu_bar.volume = settings.volume;
    egui_app.menu_bar.muted = settings.muted;
    // Initialize menu bar display filter state from settings
    egui_app.menu_bar.current_filter = runtime_state.display_filter(&settings);
    egui_app.status_bar.set_message(status_message.clone());
    if let Some(path) = &runtime_state.current_project_path {
        report_project_loaded(&mut egui_app, path, &project_problems);
    }
    // Initialize recent files menu
    egui_app.update_recent_files(settings.get_recent_files().to_vec());
    if let Some(problem) = config_problem {
        egui_app.tab_manager.add_log(problem.clone());
        egui_app.status_bar.set_warning(problem);
    }

    let audio = audio_out::AudioQueue::new();
    audio.set_volume(if settings.muted { 0 } else { settings.volume });
    let _stream = open_audio(&audio);
    crash::show_messages();

    // Timing trackers - reset when ROM is loaded
    let mut emulation_start_time = Instant::now(); // Time when emulation started
    let mut total_emulated_time = Duration::ZERO; // Total time emulated so far
    let mut last_frame = Instant::now();
    let mut idle = frame_pacing::Idle::default();
    idle.wake();

    // FPS tracking. The FPS shown is emulated frames per second (60 = full
    // speed for NTSC systems). When the host is slower than real time the
    // loop runs several emulated frames per presented frame, so the
    // presented rate would understate the emulation speed.
    let mut current_fps = 0.0; // Emulated FPS, 0 while nothing runs
    let mut fps_window_start = Instant::now();
    let mut fps_window_emulated: usize = 0;
    let mut fps_window_presented: usize = 0;

    // GUI update throttling
    let mut frame_counter: u64 = 0;
    let mut system_ran = false; // In the last iteration
    const GUI_UPDATE_INTERVAL: u64 = 8; // Update GUI every 8th frame

    // Track when emulation becomes active to reset timing
    let mut was_emulation_active = false;

    // Track emulation speed changes to reset timing
    let mut previous_emulation_speed = settings.emulation_speed;
    let mut resume_speed = 1.0; // The speed before the pause
    let mut fast_forward = false;
    const SPEED_CHANGE_THRESHOLD: f64 = 0.001; // Minimum change to detect speed adjustment

    // Debug dump tracking

    // Audio sample rate
    const SAMPLE_RATE: usize = audio_out::SAMPLE_RATE as usize;
    let mut audio_sample_remainder: f64 = 0.0;

    // Store latest frame buffer for screenshots

    #[allow(dead_code)]
    fn blend_over(base: &[u32], overlay: &[u32]) -> Vec<u32> {
        debug_assert_eq!(base.len(), overlay.len());
        let mut out = Vec::with_capacity(base.len());
        for (b, o) in base.iter().copied().zip(overlay.iter().copied()) {
            let a = (o >> 24) & 0xFF;
            if a == 0 {
                out.push(b);
                continue;
            }
            if a == 255 {
                out.push(0xFF00_0000 | (o & 0x00FF_FFFF));
                continue;
            }

            let inv = 255 - a;
            let br = (b >> 16) & 0xFF;
            let bg = (b >> 8) & 0xFF;
            let bb = b & 0xFF;

            let or = (o >> 16) & 0xFF;
            let og = (o >> 8) & 0xFF;
            let ob = o & 0xFF;

            let r = (or * a + br * inv) / 255;
            let g = (og * a + bg * inv) / 255;
            let b = (ob * a + bb * inv) / 255;

            out.push(0xFF00_0000 | (r << 16) | (g << 8) | b);
        }
        out
    }

    // Track ROM loaded state to run certain updates only on transitions
    // Starts as false so a ROM loaded from the command line / auto-load is treated as
    // a fresh load on the first frame.
    let mut prev_rom_loaded = false;

    // Inspector data (debug state, disassembly, VRAM snapshots) is copied out of the
    // emulator core. Refreshing it every display frame (up to 120 Hz) is wasted work,
    // so cap it to ~30 Hz.
    const INSPECTOR_REFRESH_INTERVAL: Duration = Duration::from_millis(33);
    let mut last_inspector_refresh: Option<Instant> = None;
    let mut media_files = MediaFiles::new();
    let mut last_window_size = egui_backend.get_size();

    // Without the GUI the messages of the status bar go to the terminal. Those from
    // the start are there already.
    let mut printed_message = egui_app.status_bar.message.clone();

    let mut file_job: Option<FileJob> = None;
    let mut imported_project = None;

    // Main event loop with egui
    loop {
        if let Some(job) = file_job.take() {
            let (result, closed) = job.wait(&mut egui_backend, &mut egui_app, &settings);
            match result {
                FileJobResult::Exported(Ok(path)) => {
                    let name = path.file_name().unwrap_or_default().to_string_lossy();
                    let size = std::fs::metadata(&path).map_or(0, |file| file.len());
                    let size = egui_ui::package_dialog::size_text(size);
                    let message = format!("Package saved: {name} ({size})");
                    egui_app.status_bar.set_success(message);
                }
                FileJobResult::Exported(Err(e)) => egui_app
                    .status_bar
                    .set_error(format!("Failed to export package: {e}")),
                FileJobResult::Imported(Ok(project)) => imported_project = Some(project),
                FileJobResult::Imported(Err(e)) => egui_app
                    .status_bar
                    .set_error(format!("Failed to import package: {e}")),
            }
            if closed {
                break;
            }
            // The system does not catch up with the time it stood still.
            was_emulation_active = false;
        }

        // Save files of the game, and what it has written
        let update = media_files.update(&mut sys, rom_hash.as_deref(), &mut runtime_state);
        for line in update.log {
            if cli_args.no_gui {
                println!("{line}");
            }
            egui_app.tab_manager.add_log(line);
        }
        for error in update.errors {
            egui_app.tab_manager.add_log(error.clone());
            egui_app.status_bar.set_error(error);
        }
        if update.saved {
            // The window comes back in the size the user gave it. That of an open
            // project belongs to the project.
            let window_size = egui_backend.get_size();
            if window_size != last_window_size && !egui_backend.is_window_enlarged() {
                last_window_size = window_size;
                if runtime_state.current_project_path.is_none() {
                    (settings.window_width, settings.window_height) = window_size;
                    if let Err(e) = settings.save() {
                        eprintln!("Warning: Failed to save settings: {e}");
                    }
                }
            }
        }

        // Detect transition: ROM has just been loaded or unloaded this frame
        let rom_state_changed = rom_loaded != prev_rom_loaded;

        // Keep inspector tabs in sync with the running system. `update_system` is a
        // no-op unless the system type changed, so this also covers switching from
        // one system to another without unloading in between.
        if rom_loaded {
            egui_app.dock_layout.update_system(sys.system_type());
        }
        if rom_state_changed {
            if rom_loaded && !cli_args.no_gui {
                // Enable GUI message capture for the log tab
                emu_core::logging::LogConfig::global().enable_gui_capture();
            } else if !rom_loaded {
                egui_app.dock_layout.clear_system();
            }
            prev_rom_loaded = rom_loaded;
        }

        // Only increment frame counter when emulation is active
        if rom_loaded && settings.emulation_speed > 0.0 {
            frame_counter = frame_counter.wrapping_add(1);
        }
        // Update GUI more frequently when paused or no ROM loaded
        let should_update_gui = if system_ran {
            frame_counter.is_multiple_of(GUI_UPDATE_INTERVAL)
        } else {
            true // The window is drawn seldom when nothing runs
        };
        // Handle SDL2 events and update egui input
        if !egui_backend.handle_events() {
            break; // Window closed
        }

        // Begin egui frame
        egui_backend.begin_frame();

        // Update egui app state (only periodically to reduce overhead)
        if should_update_gui {
            egui_app.property_pane.update_fps(current_fps);
            let emulation = sys.emulation_info();
            if emulation != egui_app.property_pane.emulation {
                egui_app.status_bar.emulation = emulation.clone();
                egui_app.property_pane.emulation = emulation;
            }
            egui_app.property_pane.paused = settings.emulation_speed == 0.0;
            egui_app.property_pane.speed = settings.emulation_speed as f32;
            egui_app.property_pane.cpu_freq_target = sys.get_cpu_freq_target();
            egui_app.property_pane.emulation_speed_percent =
                (settings.emulation_speed * 100.0) as i32;

            // Update input device counts from backend
            egui_app.property_pane.num_gamepads_detected = egui_backend.num_gamepads();
            egui_app.property_pane.num_joysticks_detected = egui_backend.num_joysticks();

            // Update input configuration from settings
            let input = runtime_state.input(&settings);
            egui_app.property_pane.mouse_enabled = input.mouse_enabled;
            egui_app.property_pane.mouse_sensitivity = input.mouse_sensitivity;
            egui_app.menu_bar.current_filter = runtime_state.display_filter(&settings);

            // Determine input config source
            if runtime_state.input_override.is_some() {
                egui_app.property_pane.input_config_source = egui_ui::InputConfigSource::Project;
            } else {
                egui_app.property_pane.input_config_source = egui_ui::InputConfigSource::Global;
            }

            // Update target FPS from system timing
            if rom_loaded {
                egui_app.property_pane.target_fps = sys.frame_rate_hz() as f32;
            }

            // Update mount points from current system
            // For PC systems, show mount points even when rom_loaded is false
            // because PC can boot from disk images without a ROM file
            let is_pc_system = matches!(sys, EmulatorSystem::PC(_));
            if rom_loaded || is_pc_system {
                use egui_ui::property_pane::MountPoint;
                let mount_points_info = sys.mount_points();
                egui_app.property_pane.mount_points = mount_points_info
                    .iter()
                    .map(|mp| MountPoint {
                        id: mp.id.clone(),
                        name: mp.name.clone(),
                        mounted_file: runtime_state.get_mount(&mp.id).map(|s| {
                            // Show just the filename, not the full path
                            std::path::Path::new(s)
                                .file_name()
                                .and_then(|n| n.to_str())
                                .unwrap_or(s)
                                .to_string()
                        }),
                    })
                    .collect();
            } else {
                egui_app.property_pane.mount_points.clear();
            }

            // Update PC-specific property pane fields if PC is loaded
            if rom_loaded {
                if let EmulatorSystem::PC(pc_sys) = &sys {
                    // Read BDA values
                    use egui_ui::property_pane::PcBdaValues;
                    let bda = pc_sys.read_bda_values();
                    egui_app.property_pane.pc_bda_values = Some(PcBdaValues {
                        equipment_word: bda.equipment_word,
                        memory_size_kb: bda.memory_size_kb,
                        video_mode: bda.video_mode,
                        video_columns: bda.video_columns,
                        num_serial_ports: bda.num_serial_ports,
                        num_parallel_ports: bda.num_parallel_ports,
                        num_hard_drives: bda.num_hard_drives,
                    });
                } else {
                    // Clear PC-specific fields for non-PC systems
                    egui_app.property_pane.pc_bda_values = None;
                }
            }

            egui_app.property_pane.machine_options =
                if rom_loaded && egui_app.property_pane.panels.machine {
                    machine::options(&sys, runtime_state.c64_input)
                } else {
                    Vec::new()
                };
            egui_app.property_pane.presets = match &sys {
                EmulatorSystem::PC(_) => &pc_presets::PC_PRESETS,
                _ => &[],
            };
            egui_app.property_pane.has_freeze_button =
                matches!(&sys, EmulatorSystem::C64(s) if s.has_freeze_button());

            // Update PC config tab if PC is loaded (deprecated, but keep for backward compat)
            if rom_loaded {
                // PC Config tab is deprecated - removed
            }

            // Update menu bar state for new menu features
            let mount_points = sys.mount_points();
            let has_required_mount = mount_points
                .iter()
                .any(|mp| mp.required && sys.is_mounted(&mp.id));
            // An MSX has a game without needing any
            egui_app.menu_bar.rom_loaded = has_required_mount || rom_hash.is_some();
            let slots_of = state_owner(&sys, rom_hash.as_deref(), &runtime_state).ok();
            if slots_of != egui_app.menu_bar.save_slots_of {
                // The pieces that the PC has kept belong to the states it had
                let before = egui_app.menu_bar.save_slots_of.as_deref();
                if let Err(e) = store_pc_disk_pieces(&mut sys, before) {
                    egui_app.status_bar.set_error(e);
                }
                if let (EmulatorSystem::PC(pc), Some(owner)) = (&mut sys, &slots_of) {
                    keep_pc_disk_pieces(pc, owner);
                }
                egui_app.menu_bar.save_slots = slots_of.as_deref().map(slot_times);
                egui_app.menu_bar.save_slots_of = slots_of;
            }
            egui_app.menu_bar.single_mount_system =
                mount_points.iter().filter(|mp| mp.required).count() == 1;
            egui_app.menu_bar.current_speed = egui_app.property_pane.emulation_speed_percent;
        }

        let refresh_inspector = egui_app.dock_layout.inspector_visible
            && last_inspector_refresh.is_none_or(|t| t.elapsed() >= INSPECTOR_REFRESH_INTERVAL);
        if refresh_inspector {
            last_inspector_refresh = Some(Instant::now());
        }

        // Update debug info if inspector is visible (contains Debug tab)
        if refresh_inspector {
            use system_adapter::SystemDebugInfo;
            let debug_info = match &sys {
                EmulatorSystem::NES(s) => SystemDebugInfo::from_nes(&s.get_debug_info()),
                EmulatorSystem::GameBoy(s) => SystemDebugInfo::from_gb(&s.debug_info()),
                EmulatorSystem::GBA(s) => {
                    if let Some(debugger) = s.debugger() {
                        SystemDebugInfo::from_debugger("GBA", debugger)
                    } else {
                        SystemDebugInfo::new("GBA".to_string())
                    }
                }
                EmulatorSystem::Atari2600(s) => SystemDebugInfo::from_atari2600(&s.debug_info()),
                EmulatorSystem::PC(s) => SystemDebugInfo::from_pc(&s.debug_info()),
                EmulatorSystem::SNES(s) => SystemDebugInfo::from_snes(&s.get_debug_info()),
                EmulatorSystem::N64(s) => SystemDebugInfo::from_n64(&s.get_debug_info()),
                EmulatorSystem::SMS(s) => {
                    if let Some(debugger) = s.debugger() {
                        SystemDebugInfo::from_debugger("Sega Master System", debugger)
                    } else {
                        SystemDebugInfo::new("Sega Master System".to_string())
                    }
                }
                EmulatorSystem::Chip8(s) => SystemDebugInfo::from_chip8(&s.debug_info()),
                EmulatorSystem::ColecoVision(s) => {
                    if let Some(debugger) = s.debugger() {
                        SystemDebugInfo::from_debugger("ColecoVision", debugger)
                    } else {
                        SystemDebugInfo::new("ColecoVision".to_string())
                    }
                }
                EmulatorSystem::SG1000(s) => {
                    if let Some(debugger) = s.debugger() {
                        SystemDebugInfo::from_debugger(sys.display_name(), debugger)
                    } else {
                        SystemDebugInfo::new(sys.display_name().to_string())
                    }
                }
                EmulatorSystem::MSX(s) => {
                    if let Some(debugger) = s.debugger() {
                        SystemDebugInfo::from_debugger(sys.display_name(), debugger)
                    } else {
                        SystemDebugInfo::new(sys.display_name().to_string())
                    }
                }
                EmulatorSystem::PS1(s) => {
                    if let Some(debugger) = s.debugger() {
                        SystemDebugInfo::from_debugger("PS1", debugger)
                    } else {
                        SystemDebugInfo::new("PS1".to_string())
                    }
                }
                EmulatorSystem::Saturn(s) => {
                    if let Some(debugger) = s.debugger() {
                        SystemDebugInfo::from_debugger("Saturn", debugger)
                    } else {
                        SystemDebugInfo::new("Saturn".to_string())
                    }
                }
                EmulatorSystem::GameAndWatch(s) => {
                    if let Some(debugger) = s.debugger() {
                        SystemDebugInfo::from_debugger("Game & Watch", debugger)
                    } else {
                        SystemDebugInfo::new("Game & Watch".to_string())
                    }
                }
                EmulatorSystem::NDS(s) => SystemDebugInfo::from_debugger("Nintendo DS", s.as_ref()),
                EmulatorSystem::Atari5200(s) => SystemDebugInfo::from_atari5200(&s.debug_info()),
                EmulatorSystem::Atari800(s) => {
                    SystemDebugInfo::from_debugger(sys.display_name(), s.as_ref())
                }
                EmulatorSystem::Atari7800(s) => SystemDebugInfo::from_atari7800(&s.debug_info()),
                EmulatorSystem::MegaDrive(s) => {
                    if let Some(debugger) = s.debugger() {
                        SystemDebugInfo::from_debugger("Mega Drive", debugger)
                    } else {
                        SystemDebugInfo::new("Mega Drive".to_string())
                    }
                }
                EmulatorSystem::PcEngine(s) => SystemDebugInfo::from_pcengine(&s.debug_info()),
                EmulatorSystem::C64(s) => {
                    if let Some(debugger) = s.debugger() {
                        SystemDebugInfo::from_debugger("C64", debugger)
                    } else {
                        SystemDebugInfo::new("C64".to_string())
                    }
                }
            };
            egui_app.tab_manager.update_debug_info(debug_info);

            // Populate enhanced debug state using the Debugger trait (if available)
            use emu_core::debug::Debugger;
            let enhanced_state_opt = match &sys {
                EmulatorSystem::NES(s) => {
                    let debugger: &dyn Debugger = s.as_ref();
                    Some(create_enhanced_debug_state("NES", debugger, &sys))
                }
                EmulatorSystem::SMS(s) => {
                    let debugger: &dyn Debugger = s.as_ref();
                    Some(create_enhanced_debug_state("SMS", debugger, &sys))
                }
                EmulatorSystem::SNES(s) => {
                    let debugger: &dyn Debugger = s.as_ref();
                    Some(create_enhanced_debug_state("SNES", debugger, &sys))
                }
                EmulatorSystem::GameBoy(s) => {
                    let debugger: &dyn Debugger = s.as_ref();
                    Some(create_enhanced_debug_state("Game Boy", debugger, &sys))
                }
                EmulatorSystem::GBA(s) => {
                    let debugger: &dyn Debugger = s.as_ref();
                    Some(create_enhanced_debug_state("GBA", debugger, &sys))
                }
                EmulatorSystem::Atari2600(s) => {
                    let debugger: &dyn Debugger = s.as_ref();
                    Some(create_enhanced_debug_state("Atari 2600", debugger, &sys))
                }
                EmulatorSystem::PC(s) => {
                    let debugger: &dyn Debugger = s.as_ref();
                    Some(create_enhanced_debug_state("PC", debugger, &sys))
                }
                EmulatorSystem::N64(s) => {
                    let debugger: &dyn Debugger = s.as_ref();
                    Some(create_enhanced_debug_state("N64", debugger, &sys))
                }
                EmulatorSystem::Chip8(s) => {
                    let debugger: &dyn Debugger = s.as_ref();
                    Some(create_enhanced_debug_state("CHIP-8", debugger, &sys))
                }
                EmulatorSystem::ColecoVision(s) => {
                    let debugger: &dyn Debugger = s.as_ref();
                    Some(create_enhanced_debug_state("ColecoVision", debugger, &sys))
                }
                EmulatorSystem::SG1000(s) => {
                    let debugger: &dyn Debugger = s.as_ref();
                    Some(create_enhanced_debug_state(
                        sys.display_name(),
                        debugger,
                        &sys,
                    ))
                }
                EmulatorSystem::MSX(s) => {
                    let debugger: &dyn Debugger = s.as_ref();
                    Some(create_enhanced_debug_state(
                        sys.display_name(),
                        debugger,
                        &sys,
                    ))
                }
                EmulatorSystem::PS1(_) => None,
                EmulatorSystem::Saturn(_) => None,
                EmulatorSystem::GameAndWatch(s) => {
                    let debugger: &dyn Debugger = s.as_ref();
                    Some(create_enhanced_debug_state("Game & Watch", debugger, &sys))
                }
                EmulatorSystem::NDS(s) => {
                    let debugger: &dyn Debugger = s.as_ref();
                    Some(create_enhanced_debug_state("Nintendo DS", debugger, &sys))
                }
                EmulatorSystem::Atari5200(s) => {
                    let debugger: &dyn Debugger = s.as_ref();
                    Some(create_enhanced_debug_state("Atari 5200", debugger, &sys))
                }
                EmulatorSystem::Atari800(s) => {
                    let debugger: &dyn Debugger = s.as_ref();
                    Some(create_enhanced_debug_state("Atari 800", debugger, &sys))
                }
                EmulatorSystem::Atari7800(s) => {
                    let debugger: &dyn Debugger = s.as_ref();
                    Some(create_enhanced_debug_state("Atari 7800", debugger, &sys))
                }
                EmulatorSystem::MegaDrive(s) => {
                    let debugger: &dyn Debugger = s.as_ref();
                    Some(create_enhanced_debug_state("Mega Drive", debugger, &sys))
                }
                EmulatorSystem::PcEngine(s) => {
                    let debugger: &dyn Debugger = s.as_ref();
                    Some(create_enhanced_debug_state("PC Engine", debugger, &sys))
                }
                EmulatorSystem::C64(s) => {
                    let debugger: &dyn Debugger = s.as_ref();
                    Some(create_enhanced_debug_state("C64", debugger, &sys))
                }
            };

            if let Some(enhanced_state) = enhanced_state_opt {
                egui_app
                    .tab_manager
                    .update_enhanced_debug_state(enhanced_state.clone());

                // Update cached memory for the current view
                let debugger: Option<&dyn Debugger> = match &sys {
                    EmulatorSystem::NES(s) => Some(s.as_ref()),
                    EmulatorSystem::SMS(s) => Some(s.as_ref()),
                    EmulatorSystem::SNES(s) => Some(s.as_ref()),
                    EmulatorSystem::GameBoy(s) => Some(s.as_ref()),
                    EmulatorSystem::GBA(s) => Some(s.as_ref()),
                    EmulatorSystem::Atari2600(s) => Some(s.as_ref()),
                    EmulatorSystem::PC(s) => Some(s.as_ref()),
                    EmulatorSystem::N64(s) => Some(s.as_ref()),
                    EmulatorSystem::Chip8(s) => Some(s.as_ref()),
                    EmulatorSystem::ColecoVision(s) => Some(s.as_ref()),
                    EmulatorSystem::SG1000(s) => Some(s.as_ref()),
                    EmulatorSystem::MSX(s) => Some(s.as_ref()),
                    EmulatorSystem::PS1(_) => None,
                    EmulatorSystem::Saturn(_) => None,
                    EmulatorSystem::GameAndWatch(s) => Some(s.as_ref()),
                    EmulatorSystem::NDS(s) => Some(s.as_ref()),
                    EmulatorSystem::Atari5200(s) => Some(s.as_ref()),
                    EmulatorSystem::Atari800(s) => Some(s.as_ref()),
                    EmulatorSystem::Atari7800(s) => Some(s.as_ref()),
                    EmulatorSystem::MegaDrive(s) => Some(s.as_ref()),
                    EmulatorSystem::PcEngine(s) => Some(s.as_ref()),
                    EmulatorSystem::C64(s) => Some(s.as_ref()),
                };

                if let Some(debugger) = debugger {
                    // Read memory for the current view (512 bytes centered around current address)
                    let memory_address = egui_app.tab_manager.memory_view_address;
                    let bytes_to_read = 512;

                    // Align to 16-byte boundary
                    let aligned_address = (memory_address / 16) * 16;

                    if let Some(memory_data) = debugger.read_memory(aligned_address, bytes_to_read)
                    {
                        egui_app
                            .tab_manager
                            .update_cached_memory(memory_data, aligned_address);
                    }
                }
            }
        }

        // Update tile viewer data if inspector is visible (contains Tiles tab)
        if refresh_inspector {
            match &sys {
                EmulatorSystem::NES(s) => {
                    let nes_data = s.get_tile_viewer_data();
                    let tile_data = egui_ui::SystemTileData::NES(egui_ui::NesTileData {
                        chr_data: nes_data.chr_data,
                        palette: nes_data.palette,
                        master_palette: nes_data.master_palette,
                        oam: nes_data.oam,
                        vram: nes_data.vram,
                        chr_is_ram: nes_data.chr_is_ram,
                        ppuctrl: nes_data.ppuctrl,
                        ppumask: nes_data.ppumask,
                        scroll_x: nes_data.scroll_x,
                        scroll_y: nes_data.scroll_y,
                        mirroring: nes_data.mirroring,
                        sprite0_status: nes_data.sprite0_status,
                        sprite0_config: nes_data.sprite0_config,
                    });
                    egui_app.tab_manager.update_system_tile_data(tile_data);

                    // Update cartridge info
                    if let Some(cart_info) = s.get_cartridge_info() {
                        let cart_data = egui_ui::CartridgeData {
                            system_name: "NES".to_string(),
                            crc32: cart_info.crc32,
                            rom_size: cart_info.prg_size + cart_info.chr_size,
                            nes_mapper: Some(cart_info.mapper),
                            nes_submapper: Some(cart_info.submapper),
                            nes_mapper_name: Some(cart_info.mapper_name),
                            nes_mirroring: Some(cart_info.mirroring),
                            nes_timing: Some(format!("{:?}", cart_info.timing)),
                            nes_prg_size: Some(cart_info.prg_size),
                            nes_chr_size: Some(cart_info.chr_size),
                            nes_header_mapper: Some(cart_info.header_mapper),
                            nes_header_submapper: Some(cart_info.header_submapper),
                            nes_header_mirroring: Some(cart_info.header_mirroring),
                            nes_db_mapper_override: cart_info.db_mapper_override,
                            nes_db_mirroring_override: cart_info.db_mirroring_override,
                            nes_board_name: cart_info.board_name,
                            snes_has_smc_header: None,
                            snes_mapping_mode: None,
                            snes_chip_type: None,
                        };
                        egui_app.tab_manager.update_cartridge_data(cart_data);
                    }
                }
                EmulatorSystem::GameBoy(s) => {
                    let gb_data = s.get_tile_viewer_data();
                    let tile_data = egui_ui::SystemTileData::GameBoy(egui_ui::GbTileData {
                        vram_bank0: gb_data.vram_bank0,
                        vram_bank1: gb_data.vram_bank1,
                        oam: gb_data.oam,
                        bg_palettes: gb_data.bg_palettes,
                        obj_palettes: gb_data.obj_palettes,
                        lcdc: gb_data.lcdc,
                        scx: gb_data.scx,
                        scy: gb_data.scy,
                        wx: gb_data.wx,
                        wy: gb_data.wy,
                        is_cgb_mode: gb_data.is_cgb_mode,
                    });
                    egui_app.tab_manager.update_system_tile_data(tile_data);
                }
                EmulatorSystem::GBA(s) => {
                    let gba_data = s.get_tile_viewer_data();
                    let tile_data = egui_ui::SystemTileData::GBA(egui_ui::GbaTileData {
                        vram: gba_data.vram,
                        palette_ram: gba_data.palette_ram,
                        oam: gba_data.oam,
                        master_palette: gba_data.master_palette,
                        dispcnt: gba_data.dispcnt,
                        bg0cnt: gba_data.bg0cnt,
                        bg1cnt: gba_data.bg1cnt,
                        bg2cnt: gba_data.bg2cnt,
                        bg3cnt: gba_data.bg3cnt,
                        bg_scroll: gba_data.bg_scroll,
                        bldcnt: gba_data.bldcnt,
                        bldalpha: gba_data.bldalpha,
                    });
                    egui_app.tab_manager.update_system_tile_data(tile_data);

                    // Update cartridge info if available
                    if let Some(header) = s.cartridge_header() {
                        let cart_data = egui_ui::CartridgeData {
                            system_name: "GBA".to_string(),
                            crc32: 0, // TODO: Calculate CRC32 if needed
                            rom_size: s.rom_size(),
                            nes_mapper: None,
                            nes_submapper: None,
                            nes_mapper_name: None,
                            nes_mirroring: None,
                            nes_timing: None,
                            nes_prg_size: None,
                            nes_chr_size: None,
                            nes_header_mapper: None,
                            nes_header_submapper: None,
                            nes_header_mirroring: None,
                            nes_db_mapper_override: false,
                            nes_db_mirroring_override: false,
                            nes_board_name: Some(format!(
                                "{} - {}",
                                header.title, header.game_code
                            )),
                            snes_has_smc_header: None,
                            snes_mapping_mode: None,
                            snes_chip_type: None,
                        };
                        egui_app.tab_manager.update_cartridge_data(cart_data);
                    }
                }
                EmulatorSystem::SMS(s) => {
                    let sms_data = s.get_tile_viewer_data();
                    let tile_data = egui_ui::SystemTileData::SMS(egui_ui::SmsTileData {
                        vram: sms_data.vram,
                        cram: sms_data.cram,
                        palette: sms_data.palette,
                        registers: sms_data.registers,
                    });
                    egui_app.tab_manager.update_system_tile_data(tile_data);
                }
                EmulatorSystem::ColecoVision(s) => {
                    let coleco_data = s.get_tile_viewer_data();
                    let tile_data =
                        egui_ui::SystemTileData::ColecoVision(egui_ui::ColecoVisionTileData {
                            vram: coleco_data.vram,
                            palette: coleco_data.palette,
                            registers: coleco_data.registers,
                        });
                    egui_app.tab_manager.update_system_tile_data(tile_data);
                }
                EmulatorSystem::SNES(s) => {
                    let snes_data = s.get_tile_viewer_data();
                    let tile_data = egui_ui::SystemTileData::SNES(egui_ui::SnesTileData {
                        vram: snes_data.vram,
                        cgram: snes_data.cgram,
                        oam: snes_data.oam,
                        palette: snes_data.palette,
                        bg_mode: snes_data.bg_mode,
                        screen_enabled: snes_data.screen_enabled,
                        bg1sc: snes_data.bg1sc,
                        bg2sc: snes_data.bg2sc,
                        bg3sc: snes_data.bg3sc,
                        bg4sc: snes_data.bg4sc,
                        bg12nba: snes_data.bg12nba,
                        bg34nba: snes_data.bg34nba,
                        bg1_hofs: snes_data.bg1_hofs,
                        bg1_vofs: snes_data.bg1_vofs,
                        bg2_hofs: snes_data.bg2_hofs,
                        bg2_vofs: snes_data.bg2_vofs,
                        bg3_hofs: snes_data.bg3_hofs,
                        bg3_vofs: snes_data.bg3_vofs,
                        bg4_hofs: snes_data.bg4_hofs,
                        bg4_vofs: snes_data.bg4_vofs,
                        tm: snes_data.tm,
                    });
                    egui_app.tab_manager.update_system_tile_data(tile_data);

                    // Update cartridge info
                    if let Some(cart_info) = s.get_cartridge_info() {
                        let cart_data = egui_ui::CartridgeData {
                            system_name: "SNES".to_string(),
                            crc32: cart_info.crc32,
                            rom_size: cart_info.rom_size,
                            nes_mapper: None,
                            nes_submapper: None,
                            nes_mapper_name: None,
                            nes_mirroring: None,
                            nes_timing: None,
                            nes_prg_size: None,
                            nes_chr_size: None,
                            nes_header_mapper: None,
                            nes_header_submapper: None,
                            nes_header_mirroring: None,
                            nes_db_mapper_override: false,
                            nes_db_mirroring_override: false,
                            nes_board_name: None,
                            snes_has_smc_header: Some(cart_info.has_smc_header),
                            snes_mapping_mode: Some(cart_info.mapping_mode),
                            snes_chip_type: Some(cart_info.chip_type),
                        };
                        egui_app.tab_manager.update_cartridge_data(cart_data);
                    }
                }
                EmulatorSystem::Atari2600(s) => {
                    let inspector_data = s.get_inspector_data();
                    let tile_data =
                        egui_ui::SystemTileData::Atari2600(egui_ui::Atari2600TileData {
                            pf0: inspector_data.pf0,
                            pf1: inspector_data.pf1,
                            pf2: inspector_data.pf2,
                            playfield_reflect: inspector_data.playfield_reflect,
                            playfield_score_mode: inspector_data.playfield_score_mode,
                            playfield_priority: inspector_data.playfield_priority,
                            grp0: inspector_data.grp0,
                            grp1: inspector_data.grp1,
                            player0_x: inspector_data.player0_x,
                            player1_x: inspector_data.player1_x,
                            player0_reflect: inspector_data.player0_reflect,
                            player1_reflect: inspector_data.player1_reflect,
                            nusiz0: inspector_data.nusiz0,
                            nusiz1: inspector_data.nusiz1,
                            enam0: inspector_data.enam0,
                            enam1: inspector_data.enam1,
                            missile0_x: inspector_data.missile0_x,
                            missile1_x: inspector_data.missile1_x,
                            enabl: inspector_data.enabl,
                            ball_x: inspector_data.ball_x,
                            ball_size: inspector_data.ball_size,
                            colubk: inspector_data.colubk,
                            colupf: inspector_data.colupf,
                            colup0: inspector_data.colup0,
                            colup1: inspector_data.colup1,
                            master_palette: inspector_data.palette,
                            cxm0p: inspector_data.cxm0p,
                            cxm1p: inspector_data.cxm1p,
                            cxp0fb: inspector_data.cxp0fb,
                            cxp1fb: inspector_data.cxp1fb,
                            cxm0fb: inspector_data.cxm0fb,
                            cxm1fb: inspector_data.cxm1fb,
                            cxblpf: inspector_data.cxblpf,
                            cxppmm: inspector_data.cxppmm,
                            vblank: inspector_data.vblank,
                            vsync: inspector_data.vsync,
                        });
                    egui_app.tab_manager.update_system_tile_data(tile_data);
                }
                EmulatorSystem::PC(s) => {
                    // Update PC BDA data for inspector
                    let bda_data = s.read_bda_inspector_data();
                    let pc_bda = egui_ui::PcBdaData {
                        equipment_word: bda_data.equipment_word,
                        memory_size_kb: bda_data.memory_size_kb,
                        video_mode: bda_data.video_mode,
                        video_columns: bda_data.video_columns,
                        num_serial_ports: bda_data.num_serial_ports,
                        num_parallel_ports: bda_data.num_parallel_ports,
                        num_hard_drives: bda_data.num_hard_drives,
                        bda_raw: bda_data.bda_raw,
                        ebda_raw: bda_data.ebda_raw,
                        ebda_segment: bda_data.ebda_segment,
                    };
                    egui_app.tab_manager.update_pc_bda_data(pc_bda);
                }
                EmulatorSystem::Chip8(s) => {
                    let inspector_data = s.get_inspector_data();
                    let tile_data = egui_ui::SystemTileData::Chip8(egui_ui::Chip8TileData {
                        v_registers: inspector_data.v_registers,
                        i: inspector_data.i,
                        pc: inspector_data.pc,
                        sp: inspector_data.sp,
                        stack: inspector_data.stack,
                        delay_timer: inspector_data.delay_timer,
                        sound_timer: inspector_data.sound_timer,
                        display_plane0: inspector_data.display_plane0,
                        display_plane1: inspector_data.display_plane1,
                        display_width: inspector_data.display_width,
                        display_height: inspector_data.display_height,
                        mode: inspector_data.mode,
                        selected_plane: inspector_data.selected_plane,
                        high_res: inspector_data.high_res,
                        waiting_for_key: inspector_data.waiting_for_key,
                        keys: inspector_data.keys,
                    });
                    egui_app.tab_manager.update_system_tile_data(tile_data);
                }
                EmulatorSystem::PS1(s) => {
                    let gpu_data = s.get_gpu_inspector_data();
                    let ps1_gpu = egui_ui::Ps1GpuData {
                        gpustat: gpu_data.gpustat,
                        display_vram_x: gpu_data.display_vram_x,
                        display_vram_y: gpu_data.display_vram_y,
                        display_horiz_start: gpu_data.display_horiz_start,
                        display_horiz_end: gpu_data.display_horiz_end,
                        display_vert_start: gpu_data.display_vert_start,
                        display_vert_end: gpu_data.display_vert_end,
                        hres: gpu_data.hres_str,
                        vres: gpu_data.vres_str,
                        is_pal: gpu_data.is_pal,
                        display_24bit: gpu_data.display_24bit,
                        interlace: gpu_data.interlace,
                        display_disabled: gpu_data.display_disabled,
                        draw_area_left: gpu_data.draw_area_left,
                        draw_area_top: gpu_data.draw_area_top,
                        draw_area_right: gpu_data.draw_area_right,
                        draw_area_bottom: gpu_data.draw_area_bottom,
                        draw_offset_x: gpu_data.draw_offset_x,
                        draw_offset_y: gpu_data.draw_offset_y,
                        texpage_x: gpu_data.texpage_x,
                        texpage_y: gpu_data.texpage_y,
                        tex_depth: gpu_data.tex_depth_str,
                        semi_transparency: gpu_data.semi_transparency_str,
                        dithering: gpu_data.dithering,
                        set_mask_bit: gpu_data.set_mask_bit,
                        check_mask_bit: gpu_data.check_mask_bit,
                        tex_window_mask_x: gpu_data.tex_window_mask_x,
                        tex_window_mask_y: gpu_data.tex_window_mask_y,
                        tex_window_offset_x: gpu_data.tex_window_offset_x,
                        tex_window_offset_y: gpu_data.tex_window_offset_y,
                        scanline: gpu_data.scanline,
                        in_vblank: gpu_data.in_vblank,
                        irq: gpu_data.irq,
                    };
                    egui_app.tab_manager.update_ps1_gpu_data(ps1_gpu);
                }
                EmulatorSystem::SG1000(s) => {
                    let sg_data = s.get_tile_viewer_data();
                    let tile_data = egui_ui::SystemTileData::Vdp(egui_ui::VdpTileData {
                        system: sys.display_name(),
                        vram: sg_data.vram,
                        palette: sg_data.palette,
                        registers: sg_data.registers,
                    });
                    egui_app.tab_manager.update_system_tile_data(tile_data);
                }
                EmulatorSystem::MSX(s) => {
                    let (vram, palette, registers) = s.video_memory();
                    let tile_data = egui_ui::SystemTileData::Vdp(egui_ui::VdpTileData {
                        system: sys.display_name(),
                        vram: vram.to_vec(),
                        palette,
                        registers: registers.to_vec(),
                    });
                    egui_app.tab_manager.update_system_tile_data(tile_data);
                }
                EmulatorSystem::MegaDrive(s) => {
                    let md_data = s.get_tile_viewer_data();
                    let tile_data =
                        egui_ui::SystemTileData::MegaDrive(egui_ui::MegaDriveTileData {
                            vram: md_data.vram,
                            cram: md_data.cram,
                            palette: md_data.palette,
                            registers: md_data.registers,
                        });
                    egui_app.tab_manager.update_system_tile_data(tile_data);
                }
                EmulatorSystem::PcEngine(s) => {
                    let chips = (0..).map_while(|n| s.video_memory(n));
                    let chips = chips.map(|(vram, sprites)| (vram.to_vec(), sprites.to_vec()));
                    let tile_data = egui_ui::SystemTileData::PcEngine(egui_ui::PcEngineTileData {
                        chips: chips.collect(),
                        colors: s.colors(),
                    });
                    egui_app.tab_manager.update_system_tile_data(tile_data);
                }
                EmulatorSystem::C64(s) => {
                    let info = s.debug_info();
                    let tile_data = egui_ui::SystemTileData::C64(egui_ui::C64InspectorData {
                        vic_regs: info.vic,
                        sid_regs: info.sid,
                        raster_line: info.raster as u32,
                        total_cycles: s.get_total_cycles(),
                    });
                    egui_app.tab_manager.update_system_tile_data(tile_data);
                }
                EmulatorSystem::N64(sys) => {
                    let vi_data = sys.get_vi_inspector_data();
                    let rdp_data = sys.get_rdp_inspector_data();

                    egui_app.tab_manager.update_n64_vi_data(egui_ui::N64ViData {
                        status: vi_data.status,
                        origin: vi_data.origin,
                        width: vi_data.width,
                        intr: vi_data.intr,
                        current: vi_data.current,
                        v_sync: vi_data.v_sync,
                        h_sync: vi_data.h_sync,
                        h_start: vi_data.h_start,
                        v_start: vi_data.v_start,
                        x_scale: vi_data.x_scale,
                        y_scale: vi_data.y_scale,
                        display_width: vi_data.display_width,
                        display_height: vi_data.display_height,
                        color_depth: vi_data.color_depth,
                        display_enabled: vi_data.display_enabled,
                        video_standard: vi_data.video_standard,
                    });

                    egui_app
                        .tab_manager
                        .update_n64_rdp_data(egui_ui::N64RdpData {
                            status: rdp_data.status,
                            color_image_addr: rdp_data.color_image_addr,
                            color_image_width: rdp_data.color_image_width,
                            color_image_size: rdp_data.color_image_size,
                            zbuffer_enabled: rdp_data.zbuffer_enabled,
                            renderer_name: rdp_data.renderer_name,
                            rsp_halted: rdp_data.rsp_halted,
                            rsp_pc: rdp_data.rsp_pc,
                            dpc_start: rdp_data.dpc_start,
                            dpc_end: rdp_data.dpc_end,
                        });

                    // Update cartridge data
                    let debug = sys.get_debug_info();
                    let cart_data = egui_ui::CartridgeData {
                        system_name: "N64".to_string(),
                        crc32: 0, // N64 ROM CRC requires specific algorithm; not computed yet
                        rom_size: (debug.rom_size_mb * 1024.0 * 1024.0) as usize,
                        nes_mapper: None,
                        nes_submapper: None,
                        nes_mapper_name: None,
                        nes_mirroring: None,
                        nes_timing: None,
                        nes_prg_size: None,
                        nes_chr_size: None,
                        nes_header_mapper: None,
                        nes_header_submapper: None,
                        nes_header_mirroring: None,
                        nes_db_mapper_override: false,
                        nes_db_mirroring_override: false,
                        nes_board_name: None,
                        snes_has_smc_header: None,
                        snes_mapping_mode: None,
                        snes_chip_type: None,
                    };
                    egui_app.tab_manager.update_cartridge_data(cart_data);
                }
                _ => {
                    // Other systems don't have tile viewers yet
                }
            }

            // Update mount point information for Mounts tab
            let mount_points = sys.mount_points();
            let mount_info: Vec<egui_ui::MountInfo> = mount_points
                .into_iter()
                .map(|mp| {
                    let mounted_file = runtime_state.current_mounts.get(&mp.id).cloned();
                    egui_ui::MountInfo {
                        id: mp.id,
                        name: mp.name,
                        extensions: mp.extensions,
                        required: mp.required,
                        mounted_file,
                    }
                })
                .collect();
            egui_app.tab_manager.update_mount_info(mount_info);
        }

        // Update menu bar system loaded state before rendering UI
        egui_app.set_system_loaded(rom_loaded, sys.display_name());

        // Render egui UI
        egui_app.screen.square_pixels = settings.square_pixels;
        // Without menus there is only the picture, unless there is none or it has
        // stopped for something that the user must see
        egui_app.picture_only = (cli_args.no_gui
            || egui_backend.is_fullscreen() && !settings.fullscreen_with_gui)
            && rom_loaded
            && sys.has_required_mounts()
            && !runtime_state.stopped;
        egui_app.ui(egui_backend.egui_ctx(), settings.scaling_mode);

        // Input configuration dialog (edits the active input config)
        if egui_app.input_dialog.open {
            let system_id = sys.system_name().to_string();
            let system_id = (system_id != "pc").then_some(system_id.as_str());
            let pads = egui_backend.gamepads();
            let global = runtime_state.input_override.is_none();
            let cfg = match runtime_state.input_override.as_mut() {
                Some(c) => c,
                None => &mut settings.input,
            };
            let mut changed = egui_app
                .input_dialog
                .poll_capture(&egui_backend, cfg, system_id);
            changed |= egui_app
                .input_dialog
                .show(egui_backend.egui_ctx(), cfg, system_id, &pads);
            if changed && global {
                if let Err(e) = settings.save() {
                    eprintln!("Failed to save input config: {}", e);
                }
            }
        }

        // Keyboard shortcuts do the same as the menus. While a text is edited or a
        // binding is captured the keys belong to the GUI.
        let host_key = &runtime_state.input(&settings).host_modifier;
        let needs_host_key = rom_loaded && sys.has_keyboard();
        egui_app.menu_bar.shortcut_host_key = needs_host_key.then(|| host_key.clone());
        let shortcut = shortcuts::pressed(
            |key| egui_backend.is_key_down(key),
            |key| egui_backend.is_key_pressed(key, false),
            string_to_key(host_key),
            needs_host_key,
        );
        if let Some((key, command)) = shortcut {
            if !egui_backend.egui_ctx().egui_wants_keyboard_input()
                && !egui_app.input_dialog.is_capturing()
            {
                egui_backend.consume_key(key);
                egui_app.menu_bar.run(command);
            }
        }

        // Tab makes the system run faster while it is held, unless a game uses the key
        let free = rom_loaded
            && !egui_backend.egui_ctx().egui_wants_keyboard_input()
            && !egui_app.input_dialog.is_capturing()
            && (needs_host_key || {
                let input = runtime_state.input(&settings);
                !input.uses_key(Some(sys.system_name()), shortcuts::FAST_FORWARD)
            });
        egui_backend.tab_is_shortcut = free;
        if free
            && egui_backend.is_key_pressed(shortcuts::FAST_FORWARD, false)
            && shortcuts::fast_forward(
                |key| egui_backend.is_key_down(key),
                string_to_key(host_key),
                needs_host_key,
            )
        {
            egui_backend.hide_key_events(shortcuts::FAST_FORWARD);
            fast_forward = true;
        }
        fast_forward &= egui_backend.is_key_down(shortcuts::FAST_FORWARD);

        // Handle menu actions
        let mut project_to_open = imported_project.take();
        let mut game_to_open = None;
        let mut file_to_mount = None;
        if let Some(action) = egui_app.menu_bar.take_action() {
            runtime_state.stopped = false;
            use egui_ui::menu_bar::MenuAction;
            // Actions that replace the running system: save disk writes first.
            if matches!(
                action,
                MenuAction::NewProjectSystem(_)
                    | MenuAction::NewProjectAutoDetect
                    | MenuAction::OpenRecentFile(_)
                    | MenuAction::OpenProject
                    | MenuAction::ImportPackage
                    | MenuAction::ExportPackage
                    | MenuAction::EjectCartridge
            ) {
                for line in flush_disk_images(&mut sys, &runtime_state, None) {
                    egui_app.tab_manager.add_log(line);
                }
            }
            match action {
                MenuAction::NewProjectSystem(system_name) => {
                    egui_app.archive_dialog.close();
                    match SystemType::from_name(&system_name) {
                        Some(system) => {
                            sys = create_system(system, &settings);
                            rom_hash = None;
                            runtime_state.clear_mounts();
                            egui_app.tab_manager.clear_debug_state();
                            let message = match system {
                                SystemType::C64 => {
                                    "New C64: mount the KERNAL, BASIC and character ROM".to_string()
                                }
                                _ => format!("Created new {} system", system.name()),
                            };
                            configure_system_ui(
                                &mut egui_app,
                                &sys,
                                system.name(),
                                &mut rom_loaded,
                                &message,
                                &runtime_state,
                            );
                        }
                        None => egui_app
                            .status_bar
                            .set_error(format!("Unknown system: {system_name}")),
                    }
                }
                MenuAction::NewProjectAutoDetect => {
                    let mut all_games = archive::GAME_EXTENSIONS.to_vec();
                    all_games.push("zip");
                    let file = rfd::FileDialog::new()
                        .add_filter("All ROM Files", &all_games)
                        .add_filter("NES ROMs", &["nes", "unf"])
                        .add_filter("Game Boy ROMs", &["gb", "gbc"])
                        .add_filter("GBA ROMs", &["gba"])
                        .add_filter("Atari 2600 ROMs", &["a26", "bin"])
                        .add_filter("Atari 5200 ROMs", &["a52", "car", "bin", "rom"])
                        .add_filter(
                            "Atari 8-bit programs, disks, tapes and cartridges",
                            &[
                                "xex", "atr", "xfd", "cas", "car", "com", "exe", "obx", "rom",
                                "bin",
                            ],
                        )
                        .add_filter("Atari 7800 ROMs", &["a78", "bin", "rom"])
                        .add_filter("Mega Drive ROMs", &["md", "gen", "smd", "bin"])
                        .add_filter(
                            "PC Engine HuCards and discs",
                            &["pce", "sgx", "cue", "iso", "bin"],
                        )
                        .add_filter(
                            "C64 programs, disks, tapes and cartridges",
                            &["prg", "p00", "t64", "d64", "g64", "tap", "crt"],
                        )
                        .add_filter("SNES ROMs", &["smc", "sfc", "bin"])
                        .add_filter("N64 ROMs", &["z64", "n64", "v64", "bin"])
                        .add_filter("SMS ROMs", &["sms", "bin"])
                        .add_filter("Game Gear ROMs", &["gg"])
                        .add_filter("ColecoVision ROMs", &["col", "bin"])
                        .add_filter("SG-1000 ROMs", &["sg", "sc", "bin"])
                        .add_filter(
                            "MSX ROMs, tapes and disks",
                            &["rom", "mx1", "mx2", "cas", "dsk", "bin"],
                        )
                        .add_filter("CHIP-8 Programs", &["ch8", "c8"])
                        .add_filter("Game & Watch ROMs", &["zip", "gw", "mgw"])
                        .add_filter("PC Executables", &["com", "exe", "bin"])
                        .add_filter("All Files", &["*"])
                        .pick_file();
                    match file {
                        Some(file) if hemu_project::is_project(&file) => {
                            project_to_open = Some(file);
                        }
                        file => game_to_open = file,
                    }
                }
                MenuAction::NewPc => egui_app.new_pc_dialog.open(),
                MenuAction::OpenRecentFile(file) => {
                    let file = PathBuf::from(file);
                    if hemu_project::is_project(&file) {
                        project_to_open = Some(file);
                    } else {
                        game_to_open = Some(file);
                    }
                }
                MenuAction::ClearRecentFiles => {
                    settings.clear_recent_files();
                    if let Err(e) = settings.save() {
                        eprintln!("Warning: Failed to save settings: {}", e);
                    }
                    egui_app.update_recent_files(Vec::new());
                    egui_app
                        .status_bar
                        .set_message("Recent files cleared".to_string());
                }
                MenuAction::Reset => {
                    if rom_loaded {
                        sys.reset();
                        egui_app.status_bar.set_message("System reset".to_string());
                    } else {
                        egui_app.status_bar.set_message("No ROM loaded".to_string());
                    }
                }
                MenuAction::Pause => {
                    if rom_loaded {
                        settings.emulation_speed = 0.0;
                        egui_app.property_pane.emulation_speed_percent = 0;
                        egui_app.status_bar.set_message("Paused".to_string());
                    } else {
                        egui_app.status_bar.set_message("No ROM loaded".to_string());
                    }
                }
                MenuAction::Resume => {
                    if rom_loaded {
                        settings.emulation_speed = resume_speed;
                        egui_app.property_pane.emulation_speed_percent =
                            (resume_speed * 100.0) as i32;
                        egui_app.status_bar.set_message("Resumed".to_string());
                    } else {
                        egui_app.status_bar.set_message("No ROM loaded".to_string());
                    }
                }
                MenuAction::Step => {
                    // Step one frame when paused
                    if rom_loaded && settings.emulation_speed == 0.0 {
                        match sys.step_frame() {
                            Ok(frame) => {
                                let pixel_aspect = sys.pixel_aspect(&frame);
                                egui_app.screen.show(frame, pixel_aspect);
                                let message = match sys.check_breakpoint() {
                                    Some(stop) => format!("Stopped at {stop}"),
                                    None => "Stepped one frame".to_string(),
                                };
                                egui_app.status_bar.set_message(message);
                            }
                            Err(e) => stop_on_error(e.as_ref(), &mut runtime_state, &mut egui_app),
                        }
                    }
                }
                MenuAction::SaveState(slot) => {
                    let saved =
                        save_state_to_slot(&mut sys, rom_hash.as_deref(), &runtime_state, slot);
                    let owner = state_owner(&sys, rom_hash.as_deref(), &runtime_state).ok();
                    egui_app.menu_bar.save_slots = owner.as_deref().map(slot_times);
                    match saved {
                        Ok(message) => {
                            egui_app.tab_manager.add_log(message.clone());
                            egui_app.status_bar.set_message(message);
                        }
                        Err(e) => egui_app.status_bar.set_error(e),
                    }
                }
                MenuAction::LoadState(slot) => {
                    let loaded =
                        load_state_from_slot(&mut sys, rom_hash.as_deref(), &runtime_state, slot);
                    match loaded {
                        Ok(message) => {
                            egui_app.tab_manager.add_log(message.clone());
                            egui_app.status_bar.set_message(message);
                        }
                        Err(e) => egui_app.status_bar.set_error(e),
                    }
                }
                MenuAction::SetSpeed(speed) => {
                    settings.emulation_speed = speed as f64 / 100.0;
                    egui_app.property_pane.emulation_speed_percent = speed;
                    egui_app.menu_bar.current_speed = speed;
                    egui_app
                        .status_bar
                        .set_message(format!("Speed set to {}%", speed));
                }
                action @ (MenuAction::SetVolume(..) | MenuAction::ToggleMute) => {
                    let mut done = true;
                    if let MenuAction::SetVolume(volume, last) = action {
                        settings.volume = volume;
                        settings.muted = false;
                        done = last;
                    } else {
                        settings.muted = !settings.muted;
                    }
                    let volume = if settings.muted { 0 } else { settings.volume };
                    audio.set_volume(volume);
                    egui_app.menu_bar.volume = settings.volume;
                    egui_app.menu_bar.muted = settings.muted;
                    let message = if settings.muted {
                        "Sound muted".to_string()
                    } else {
                        format!("Volume {volume}%")
                    };
                    egui_app.status_bar.set_message(message);
                    if done {
                        if let Err(e) = settings.save() {
                            eprintln!("Warning: Failed to save settings: {}", e);
                        }
                    }
                }
                MenuAction::EjectCartridge => {
                    // Find the first required mount point and eject it
                    let mount_points = sys.mount_points();
                    if let Some(mp) = mount_points.iter().find(|mp| mp.required) {
                        if let Err(e) = sys.unmount(&mp.id) {
                            egui_app
                                .status_bar
                                .set_message(format!("Error ejecting: {}", e));
                        } else {
                            runtime_state.drop_unmounted(&sys);
                            rom_hash = None;
                            egui_app
                                .status_bar
                                .set_message("Cartridge ejected".to_string());
                            egui_app.tab_manager.add_log(format!("Ejected {}", mp.name));
                            update_tab_mount_info(&mut egui_app, &sys, &runtime_state);
                        }
                    }
                }
                MenuAction::SetDisplayFilter(filter) => {
                    if runtime_state.display_filter.is_some() {
                        runtime_state.display_filter = Some(filter);
                    } else {
                        settings.display_filter = filter;
                        if let Err(e) = settings.save() {
                            eprintln!("Warning: Failed to save settings: {}", e);
                        }
                    }
                    egui_app.menu_bar.current_filter = filter;
                    egui_app
                        .status_bar
                        .set_message(format!("Filter: {}", filter.name()));
                }
                MenuAction::ShowPanels(panels) => {
                    egui_app.show_panels(panels);
                    settings.panels = panels;
                    if let Err(e) = settings.save() {
                        eprintln!("Warning: Failed to save settings: {e}");
                    }
                }
                MenuAction::ConfigureInput => {
                    let id = sys.system_name().to_string();
                    egui_app
                        .input_dialog
                        .open((id != "pc").then_some(id.as_str()));
                }
                MenuAction::Screenshot => {
                    // Take screenshot of current frame
                    if rom_loaded {
                        if egui_app.screen.frame().is_some() {
                            let system_name = egui_app.property_pane.system_name.replace(" ", "_");
                            let pixels_per_point = egui_backend.egui_ctx().pixels_per_point();
                            let picture = egui_app
                                .screen
                                .capture(egui_backend.gl(), pixels_per_point)
                                .map_err(Into::into);
                            match picture.and_then(|frame| save_screenshot(&frame, &system_name)) {
                                Ok(filename) => {
                                    egui_app
                                        .status_bar
                                        .set_message(format!("Screenshot saved: {}", filename));
                                    egui_app
                                        .tab_manager
                                        .add_log(format!("Screenshot saved: {}", filename));
                                }
                                Err(e) => {
                                    egui_app
                                        .status_bar
                                        .set_message(format!("Error saving screenshot: {}", e));
                                    egui_app
                                        .tab_manager
                                        .add_log(format!("Error saving screenshot: {}", e));
                                }
                            }
                        } else {
                            egui_app
                                .status_bar
                                .set_message("No frame to capture".to_string());
                        }
                    } else {
                        egui_app.status_bar.set_message("No ROM loaded".to_string());
                    }
                }
                MenuAction::ShowHelp => {
                    if let Err(e) = open::that("https://hemulator.56k.guru/user") {
                        egui_app
                            .status_bar
                            .set_error(format!("Failed to open help URL: {}", e));
                    } else {
                        egui_app
                            .status_bar
                            .set_message("Opened help in default browser".to_string());
                    }
                }

                MenuAction::OpenDataFolder => {
                    let dir = storage::data_dir();
                    match open::that(dir) {
                        Ok(()) => egui_app
                            .status_bar
                            .set_message(format!("Data folder: {}", dir.display())),
                        Err(e) => egui_app
                            .status_bar
                            .set_error(format!("Cannot open {}: {e}", dir.display())),
                    }
                }
                MenuAction::About => {
                    egui_app.tab_manager.show_about_tab();
                }
                MenuAction::SetScaling(mode) => {
                    settings.scaling_mode = mode;
                    if let Err(e) = settings.save() {
                        eprintln!("Warning: Failed to save settings: {e}");
                    }
                    egui_app
                        .status_bar
                        .set_message(format!("Scaling: {}", mode.name()));
                }
                MenuAction::ToggleSquarePixels => {
                    settings.square_pixels = !settings.square_pixels;
                    egui_app.menu_bar.square_pixels = settings.square_pixels;
                    if let Err(e) = settings.save() {
                        eprintln!("Warning: Failed to save settings: {}", e);
                    }
                    let shape = if settings.square_pixels {
                        "Square pixels"
                    } else {
                        "Pixels as on the original screen"
                    };
                    egui_app.status_bar.set_message(shape.to_string());
                }
                MenuAction::Fullscreen => {
                    settings.fullscreen = !settings.fullscreen;
                    settings.fullscreen_with_gui = false;
                    if let Err(e) = egui_backend.set_fullscreen(settings.fullscreen) {
                        eprintln!("Failed to toggle fullscreen: {}", e);
                        egui_app
                            .status_bar
                            .set_message(format!("Fullscreen error: {}", e));
                    } else {
                        let msg = if settings.fullscreen {
                            "Fullscreen enabled"
                        } else {
                            "Fullscreen disabled"
                        };
                        egui_app.status_bar.set_message(msg.to_string());
                    }
                }
                MenuAction::FullscreenWithGui => {
                    settings.fullscreen = !settings.fullscreen;
                    settings.fullscreen_with_gui = settings.fullscreen;
                    if let Err(e) = egui_backend.set_fullscreen(settings.fullscreen) {
                        eprintln!("Failed to toggle fullscreen: {}", e);
                        egui_app
                            .status_bar
                            .set_message(format!("Fullscreen error: {}", e));
                    } else {
                        let msg = if settings.fullscreen {
                            "Fullscreen (With GUI) enabled"
                        } else {
                            "Fullscreen disabled"
                        };
                        egui_app.status_bar.set_message(msg.to_string());
                    }
                }
                MenuAction::ShowInspector => {
                    // Toggle inspector dock visibility
                    egui_app.dock_layout.toggle_inspector();
                    let msg = if egui_app.dock_layout.inspector_visible {
                        "Inspector panel shown"
                    } else {
                        "Inspector panel hidden"
                    };
                    egui_app.status_bar.set_message(msg.to_string());
                }
                MenuAction::ExportPackage => {
                    let items = package::contents(&sys, &runtime_state);
                    egui_app.package_dialog.open(items);
                }
                MenuAction::ImportPackage => {
                    package_to_open = rfd::FileDialog::new()
                        .add_filter("Hemulator Package", &[package::EXTENSION])
                        .pick_file();
                }
                MenuAction::OpenProject => {
                    project_to_open = rfd::FileDialog::new()
                        .add_filter("Hemulator Project", &["hemu", package::EXTENSION])
                        .add_filter("All Files", &["*"])
                        .pick_file();
                }
                MenuAction::SaveProject if !rom_loaded => {
                    egui_app
                        .status_bar
                        .set_message("No system loaded to save".to_string());
                }
                MenuAction::SaveProject => {
                    let window = project_window(&egui_backend, &settings);
                    match save_project(&sys, &runtime_state, &settings, window) {
                        Some(Ok(path)) => {
                            settings.add_recent_file(path.to_string_lossy().into_owned());
                            // It is on in the running machine because the user
                            // turned it on.
                            if machine::reaches_local_network(&sys) {
                                settings.allow_local_network(&path);
                            }
                            if let Err(e) = settings.save() {
                                eprintln!("Warning: Failed to save settings: {}", e);
                            }
                            egui_app.update_recent_files(settings.get_recent_files().to_vec());
                            let name = path.file_name().unwrap_or_default().to_string_lossy();
                            egui_app
                                .status_bar
                                .set_success(format!("Project saved: {name}"));
                            // From now on the filter is the project's own.
                            runtime_state.display_filter =
                                Some(runtime_state.display_filter(&settings));
                            runtime_state.current_project_path = Some(path);
                        }
                        Some(Err(e)) => egui_app.status_bar.set_error(e),
                        None => {}
                    }
                }
                MenuAction::Exit => {
                    // Exit the application by breaking out of the main loop
                    break;
                }
            }
        }

        use egui_ui::new_pc_dialog::NewPcAction;
        match egui_app.new_pc_dialog.show(egui_backend.egui_ctx()) {
            Some(NewPcAction::ChooseMedia(id)) => {
                if let Some(path) = choose_pc_media(id) {
                    egui_app.new_pc_dialog.set_media(id, path);
                }
            }
            Some(NewPcAction::Create(request)) => {
                let created = choose_pc_file(request.preset.name).map(|path| {
                    let path = path?;
                    let window = project_window(&egui_backend, &settings);
                    new_pc::create(&request, &path, window, volume_serial())?;
                    Ok::<_, String>(path)
                });
                match created {
                    Some(Ok(path)) => {
                        // It replaces the running system: save disk writes first.
                        for line in flush_disk_images(&mut sys, &runtime_state, None) {
                            egui_app.tab_manager.add_log(line);
                        }
                        egui_app.new_pc_dialog.close();
                        project_to_open = Some(path);
                    }
                    Some(Err(e)) => egui_app.status_bar.set_error(e),
                    None => {}
                }
            }
            None => {}
        }

        for file in egui_backend.take_dropped_files() {
            for line in flush_disk_images(&mut sys, &runtime_state, None) {
                egui_app.tab_manager.add_log(line);
            }
            if hemu_project::is_project(&file) {
                project_to_open = Some(file);
            } else {
                game_to_open = Some(file);
            }
        }
        if let Some(items) = egui_app.package_dialog.show(egui_backend.egui_ctx()) {
            // The system has run on since the dialog was opened.
            for line in flush_disk_images(&mut sys, &runtime_state, None) {
                egui_app.tab_manager.add_log(line);
            }
            let window = project_window(&egui_backend, &settings);
            let project = project::capture(&sys, &runtime_state, &settings, window, Path::new("."));
            let current_project = runtime_state.current_project_path.as_deref();
            match export_package(&sys, project, &items, current_project) {
                Some(Ok(job)) => {
                    egui_app.package_dialog.close();
                    file_job = Some(job);
                }
                Some(Err(e)) => egui_app
                    .status_bar
                    .set_error(format!("Failed to export package: {e}")),
                None => {}
            }
        }
        let is_package = |path: &mut PathBuf| package::is_package(path);
        let package = game_to_open.take_if(is_package);
        let package = package.or_else(|| project_to_open.take_if(is_package));
        if let Some(package) = package.or_else(|| package_to_open.take()) {
            file_job = import_package(package);
        }

        use egui_ui::archive_dialog::FilePurpose;
        if let Some(path) = game_to_open.take() {
            // An archive with several games: ask which one, where that is possible.
            match loader::choices(&path, None) {
                Ok(files) if files.len() > 1 && !egui_app.no_gui => {
                    egui_app.archive_dialog.open(FilePurpose::Game, path, files);
                }
                _ => game_to_open = Some(path),
            }
        }
        match egui_app.archive_dialog.show(egui_backend.egui_ctx()) {
            Some((FilePurpose::Game, path)) => {
                for line in flush_disk_images(&mut sys, &runtime_state, None) {
                    egui_app.tab_manager.add_log(line);
                }
                game_to_open = Some(path);
            }
            Some((FilePurpose::Mount(id), path)) => file_to_mount = Some((id, path)),
            None => {}
        }
        if game_to_open.is_some() || project_to_open.is_some() {
            // They were about the last system.
            egui_app.archive_dialog.close();
            egui_app.package_dialog.close();
        }
        if let Some(path) = game_to_open {
            let request = loader::Request {
                path: &path,
                system: None,
                current: rom_loaded.then_some((&mut sys, &runtime_state)),
                bios: cli_args.bios_path.as_deref().map(Path::new),
            };
            match loader::load(request, &settings) {
                Ok(game) => {
                    settings.add_recent_file(game.path.to_string_lossy().into_owned());
                    if let Err(e) = settings.save() {
                        eprintln!("Warning: Failed to save settings: {}", e);
                    }
                    egui_app.update_recent_files(settings.get_recent_files().to_vec());
                    let message = game.start(&mut sys, &mut runtime_state, &mut rom_hash);
                    egui_app.tab_manager.clear_debug_state();
                    configure_system_ui(
                        &mut egui_app,
                        &sys,
                        sys.display_name(),
                        &mut rom_loaded,
                        &message,
                        &runtime_state,
                    );
                }
                Err(e) => egui_app.status_bar.set_error(e),
            }
        }

        if let Some(path) = project_to_open {
            match project::open(&path, &settings) {
                Ok(opened) => {
                    sys = opened.sys;
                    runtime_state = opened.runtime_state;
                    rom_hash = opened.rom_hash;
                    egui_app.tab_manager.clear_debug_state();
                    configure_system_ui(
                        &mut egui_app,
                        &sys,
                        sys.display_name(),
                        &mut rom_loaded,
                        "",
                        &runtime_state,
                    );
                    let display = opened.display.as_ref();
                    if let Some(display) = display.filter(|_| !egui_backend.is_window_enlarged()) {
                        egui_backend.set_size(display.window_width, display.window_height);
                    }
                    settings.add_recent_file(path.to_string_lossy().into_owned());
                    if let Err(e) = settings.save() {
                        eprintln!("Warning: Failed to save settings: {}", e);
                    }
                    egui_app.update_recent_files(settings.get_recent_files().to_vec());
                    report_project_loaded(&mut egui_app, &path, &opened.problems);
                }
                Err(e) => egui_app
                    .status_bar
                    .set_error(format!("Failed to load project: {e}")),
            }
        }

        // Handle property pane actions
        if let Some(action) = egui_app.property_pane.take_action() {
            runtime_state.stopped = false;
            use egui_ui::property_pane::PropertyAction;
            match action {
                PropertyAction::MountFile(mount_id) => {
                    let path = choose_media(&sys, &mount_id);
                    file_to_mount = path.map(|path| (mount_id, path));
                }
                PropertyAction::MountFolder(mount_id) => {
                    let folder = rfd::FileDialog::new()
                        .set_title("Folder for the hard drive")
                        .pick_folder();
                    if let Some(path) = folder {
                        for line in flush_disk_images(&mut sys, &runtime_state, None) {
                            egui_app.tab_manager.add_log(line);
                        }
                        match media::insert(&mut sys, &mount_id, &path) {
                            Ok(media::Inserted {
                                messages: skipped, ..
                            }) => {
                                let folder = path.to_string_lossy().into_owned();
                                let mut message = format!("Mounted {folder}");
                                if !skipped.is_empty() {
                                    let count = skipped.len();
                                    message += &format!(". {count} files left out, see the log");
                                }
                                egui_app.tab_manager.add_log(message.clone());
                                for line in skipped {
                                    egui_app.tab_manager.add_log(line);
                                }
                                egui_app.status_bar.set_message(message);
                                runtime_state.set_mount(mount_id, folder);
                                update_tab_mount_info(&mut egui_app, &sys, &runtime_state);
                            }
                            Err(e) => egui_app.status_bar.set_error(e),
                        }
                    }
                }
                PropertyAction::EjectFile(mount_id) => {
                    for line in flush_disk_images(&mut sys, &runtime_state, None) {
                        egui_app.tab_manager.add_log(line);
                    }
                    if let Err(e) = sys.unmount(&mount_id) {
                        egui_app
                            .status_bar
                            .set_message(format!("Error ejecting: {}", e));
                    } else {
                        runtime_state.current_mounts.remove(&mount_id);
                        runtime_state.missing_mounts.remove(&mount_id);
                        runtime_state.drop_unmounted(&sys);
                        egui_app.status_bar.set_message("Ejected".to_string());
                        egui_app
                            .tab_manager
                            .add_log(format!("Ejected {}", mount_id));
                        // Update mount_info so welcome screen shows ready state
                        update_tab_mount_info(&mut egui_app, &sys, &runtime_state);
                    }
                }
                PropertyAction::CreateDisk(request) => {
                    create_disk_image(&mut egui_app, &mut sys, &mut runtime_state, &request);
                }
                PropertyAction::SetMachineOptions { changes, filter } => {
                    let mut restarted = false;
                    // The type of the machine decides what the others can be.
                    let mut changes = changes;
                    let options = sys.machine_options();
                    let model = emu_core::options::machine_model(&options).map(|option| option.id);
                    changes.sort_by_key(|(id, _)| model != Some(*id));
                    for (id, value) in changes {
                        let input = &mut runtime_state.c64_input;
                        if let Err(e) = machine::set(&mut sys, input, id, &value) {
                            egui_app.status_bar.set_message(format!("Not changed: {e}"));
                            continue;
                        }
                        let options = machine::options(&sys, runtime_state.c64_input);
                        let Some(option) = options.iter().find(|option| option.id == id) else {
                            continue;
                        };
                        restarted |= option.restarts;
                        // The choice is the user's from now on.
                        runtime_state.closed_local_network.remove(id);
                        // The user opens the local network to this project.
                        if machine::opens_local_network(id, &option.value) {
                            if let Some(project) = &runtime_state.current_project_path {
                                settings.allow_local_network(project);
                            }
                        }
                        let value = option.label_of(&option.value);
                        egui_app
                            .tab_manager
                            .add_log(format!("{}: {value}", option.label));
                        // A project has settings of its own.
                        if runtime_state.current_project_path.is_none() {
                            machine::remember(&mut settings, &sys, option);
                        }
                    }
                    if let Err(e) = settings.save() {
                        eprintln!("Warning: Failed to save config.json: {e}");
                    }
                    if let Some(filter) = filter {
                        // It belongs to this machine and not to other systems.
                        runtime_state.display_filter = Some(filter);
                        egui_app.menu_bar.current_filter = filter;
                        egui_app
                            .status_bar
                            .set_message(format!("Filter: {}", filter.name()));
                    }
                    if restarted {
                        egui_app
                            .status_bar
                            .set_message("Restarted with the new settings".to_string());
                        update_tab_mount_info(&mut egui_app, &sys, &runtime_state);
                    }
                }
                PropertyAction::PressFreeze => {
                    if let EmulatorSystem::C64(s) = &mut sys {
                        s.press_freeze();
                    }
                }
                PropertyAction::ConfigureInput => {
                    let id = sys.system_name().to_string();
                    egui_app
                        .input_dialog
                        .open((id != "pc").then_some(id.as_str()));
                }
                PropertyAction::SetInputSource(source) => {
                    use egui_ui::InputConfigSource;
                    match source {
                        InputConfigSource::Global => {
                            // Clear project-specific input override
                            runtime_state.input_override = None;
                            egui_app.property_pane.input_config_source = InputConfigSource::Global;
                            // Update property pane to show current global settings
                            egui_app.property_pane.mouse_enabled = settings.input.mouse_enabled;
                            egui_app.property_pane.mouse_sensitivity =
                                settings.input.mouse_sensitivity;
                            egui_app
                                .status_bar
                                .set_message("Using global input config".to_string());
                            egui_app
                                .tab_manager
                                .add_log("Switched to global input configuration".to_string());
                        }
                        InputConfigSource::Project => {
                            // Create project-specific input override if not exists
                            if runtime_state.input_override.is_none() {
                                runtime_state.input_override = Some(settings.input.clone());
                            }
                            egui_app.property_pane.input_config_source = InputConfigSource::Project;
                            // Update property pane to show project-specific settings
                            if let Some(ref input_override) = runtime_state.input_override {
                                egui_app.property_pane.mouse_enabled = input_override.mouse_enabled;
                                egui_app.property_pane.mouse_sensitivity =
                                    input_override.mouse_sensitivity;
                            }
                            egui_app.status_bar.set_message(
                                "Using project-specific input config (save project to persist)"
                                    .to_string(),
                            );
                            egui_app.tab_manager.add_log(
                                "Switched to project-specific input configuration".to_string(),
                            );
                        }
                    }
                }
            }
        }

        // Handle emulation speed changes from property pane
        settings.emulation_speed = (egui_app.property_pane.emulation_speed_percent as f64) / 100.0;

        if settings.emulation_speed > 0.0 {
            resume_speed = settings.emulation_speed;
        }

        // Display filter is now managed via menu, not property pane

        // Handle log rate limit changes
        let current_rate_limit = emu_core::logging::LogConfig::global().get_rate_limit();
        if settings.log_rate_limit != current_rate_limit {
            settings.log_rate_limit = current_rate_limit;
            // Auto-save settings when rate limit changes
            if let Err(e) = settings.save() {
                eprintln!("Failed to save log rate limit: {}", e);
            }
        }

        // Handle input configuration changes from property pane
        // Sync mouse settings back to the appropriate config (global or project-specific)
        let input = runtime_state.input(&settings);
        let input_config_changed = input.mouse_enabled != egui_app.property_pane.mouse_enabled
            || (input.mouse_sensitivity - egui_app.property_pane.mouse_sensitivity).abs() > 0.01;

        if input_config_changed {
            match egui_app.property_pane.input_config_source {
                egui_ui::InputConfigSource::Global => {
                    // Update global settings
                    settings.input.mouse_enabled = egui_app.property_pane.mouse_enabled;
                    settings.input.mouse_sensitivity = egui_app.property_pane.mouse_sensitivity;
                    // Auto-save global config
                    if let Err(e) = settings.save() {
                        eprintln!("Failed to save global input config: {}", e);
                        egui_app
                            .status_bar
                            .set_message(format!("Failed to save config: {}", e));
                    } else {
                        egui_app
                            .status_bar
                            .set_message("Global input config saved".to_string());
                    }
                }
                egui_ui::InputConfigSource::Project => {
                    // Update project-specific override
                    if let Some(ref mut input_override) = runtime_state.input_override {
                        input_override.mouse_enabled = egui_app.property_pane.mouse_enabled;
                        input_override.mouse_sensitivity = egui_app.property_pane.mouse_sensitivity;
                        // Note: Project will be saved when user explicitly saves the project
                        egui_app.status_bar.set_message(
                            "Project input config updated (save project to persist)".to_string(),
                        );
                    }
                }
            }
        }

        // Handle tab actions (e.g., create new project)
        if let Some(action) = egui_app.tab_manager.take_action() {
            runtime_state.stopped = false;
            use egui_ui::TabAction;
            match action {
                TabAction::SelectCartridge => {
                    // Find the first required mount point that's not mounted (cartridge/rom)
                    let mount_points = sys.mount_points();
                    let mount_point = mount_points.into_iter().find(|mp| {
                        let id = mp.id.to_lowercase();
                        let is_game = id.contains("cartridge") || id.contains("rom");
                        mp.required && !sys.is_mounted(&mp.id) && is_game
                    });
                    if let Some(mount_point) = mount_point {
                        let path = choose_media(&sys, &mount_point.id);
                        file_to_mount = path.map(|path| (mount_point.id, path));
                    }
                }
            }
        }

        if let Some((mount_id, path)) = file_to_mount {
            match media::choices(&sys, &mount_id, &path) {
                Ok(files) if files.len() > 1 => {
                    let purpose = FilePurpose::Mount(mount_id);
                    egui_app.archive_dialog.open(purpose, path, files);
                }
                _ => {
                    for line in flush_disk_images(&mut sys, &runtime_state, None) {
                        egui_app.tab_manager.add_log(line);
                    }
                    match mount_file(
                        &mut sys,
                        &mut runtime_state,
                        &mut rom_hash,
                        &mount_id,
                        &path,
                    ) {
                        Ok(name) => {
                            egui_app.status_bar.set_message(format!("Mounted {name}"));
                            egui_app
                                .tab_manager
                                .add_log(format!("Mounted {name} to {mount_id}"));
                            update_tab_mount_info(&mut egui_app, &sys, &runtime_state);
                        }
                        Err(e) => egui_app.status_bar.set_error(e),
                    }
                }
            }
        }

        // Handle debug tab actions (pause, resume, step)
        if let Some(debug_action) = egui_app.tab_manager.take_debug_action() {
            runtime_state.stopped = false;
            use egui_ui::DebugAction;
            match debug_action {
                DebugAction::Pause => {
                    if rom_loaded {
                        settings.emulation_speed = 0.0;
                        egui_app.property_pane.emulation_speed_percent = 0;
                        egui_app.status_bar.set_message("Paused".to_string());
                    } else {
                        egui_app.status_bar.set_message("No ROM loaded".to_string());
                    }
                }
                DebugAction::Resume => {
                    if rom_loaded {
                        settings.emulation_speed = resume_speed;
                        egui_app.property_pane.emulation_speed_percent =
                            (resume_speed * 100.0) as i32;
                        egui_app.status_bar.set_message("Resumed".to_string());
                    } else {
                        egui_app.status_bar.set_message("No ROM loaded".to_string());
                    }
                }
                DebugAction::Step => {
                    // Step one frame when paused
                    if rom_loaded && settings.emulation_speed == 0.0 {
                        match sys.step_frame() {
                            Ok(frame) => {
                                let pixel_aspect = sys.pixel_aspect(&frame);
                                egui_app.screen.show(frame, pixel_aspect);
                                let message = match sys.check_breakpoint() {
                                    Some(stop) => format!("Stopped at {stop}"),
                                    None => "Stepped one frame".to_string(),
                                };
                                egui_app.status_bar.set_message(message);
                            }
                            Err(e) => stop_on_error(e.as_ref(), &mut runtime_state, &mut egui_app),
                        }
                    }
                }
                DebugAction::StartTrace(filename) => {
                    if rom_loaded {
                        let tracers = sys.instruction_tracers_mut();
                        if !tracers.is_empty() {
                            for tracer in tracers {
                                tracer.clear();
                                tracer.set_enabled(true);
                            }
                            egui_app
                                .status_bar
                                .set_message(format!("Started trace: {}", filename));
                        } else {
                            egui_app
                                .status_bar
                                .set_message("Trace not supported for this system".to_string());
                        }
                    } else {
                        egui_app.status_bar.set_message("No ROM loaded".to_string());
                    }
                }
                DebugAction::StopTrace => {
                    if rom_loaded {
                        for tracer in sys.instruction_tracers_mut() {
                            tracer.set_enabled(false);
                        }
                        // Of the processor that the debugger shows
                        if let Some(tracer) = sys.get_instruction_tracer() {
                            if let Some(filename) = &egui_app.tab_manager.trace_filename {
                                match tracer.dump_to_file(filename) {
                                    Ok(_) => {
                                        egui_app
                                            .status_bar
                                            .set_message(format!("Trace saved to {}", filename));
                                    }
                                    Err(e) => {
                                        egui_app
                                            .status_bar
                                            .set_message(format!("Failed to save trace: {}", e));
                                    }
                                }
                            }
                        }
                    }
                }
                DebugAction::SetGbAudioChannels(mask) => {
                    if rom_loaded {
                        if let EmulatorSystem::GameBoy(sys) = &mut sys {
                            sys.set_audio_channel_mask(mask);
                            egui_app
                                .status_bar
                                .set_message("Updated GB audio channels".to_string());
                        }
                    }
                }
                DebugAction::SetNesPpuConfig(cfg) => {
                    if rom_loaded {
                        if let EmulatorSystem::NES(sys) = &mut sys {
                            sys.set_sprite0_config(cfg);
                            egui_app
                                .status_bar
                                .set_message("Updated NES sprite 0 hit configuration".to_string());
                        }
                    }
                }
                DebugAction::SelectProcessor(processor) => {
                    sys.select_processor(processor);
                    // Show it at once, also when paused
                    last_inspector_refresh = None;
                }
                DebugAction::AddBreakpoint(processor, breakpoint) => {
                    let message = if rom_loaded {
                        let message = format!("Added {breakpoint}");
                        sys.breakpoint_manager_mut(processor).add(breakpoint);
                        message
                    } else {
                        "No ROM loaded".to_string()
                    };
                    egui_app.status_bar.set_message(message);
                }
                DebugAction::RemoveBreakpoint(processor, breakpoint) => {
                    let message = if !rom_loaded {
                        "No ROM loaded".to_string()
                    } else if sys.breakpoint_manager_mut(processor).remove(&breakpoint) {
                        format!("Removed {breakpoint}")
                    } else {
                        format!("There is no {breakpoint}")
                    };
                    egui_app.status_bar.set_message(message);
                }
            }
        }

        // Handle host key + fullscreen toggle (switch between Fullscreen and Fullscreen with GUI)
        if let Some(host_key) = string_to_key(&runtime_state.input(&settings).host_modifier) {
            if egui_backend.is_key_down(host_key) && egui_backend.is_key_pressed(Key::F11, false) {
                egui_backend.consume_key(Key::F11);
                // Toggle between fullscreen modes
                if !settings.fullscreen {
                    // Currently windowed, enable fullscreen with GUI if there is one
                    settings.fullscreen = true;
                    settings.fullscreen_with_gui = !cli_args.no_gui;
                    if let Err(e) = egui_backend.set_fullscreen(true) {
                        eprintln!("Failed to enable fullscreen: {}", e);
                    } else {
                        let gui = if cli_args.no_gui { "" } else { " (With GUI)" };
                        egui_app
                            .status_bar
                            .set_message(format!("Fullscreen{gui} enabled"));
                    }
                } else if settings.fullscreen_with_gui {
                    // Currently fullscreen with GUI, switch to fullscreen without GUI
                    settings.fullscreen_with_gui = false;
                    egui_app
                        .status_bar
                        .set_message("Fullscreen enabled".to_string());
                } else {
                    // Currently fullscreen without GUI, disable fullscreen
                    settings.fullscreen = false;
                    if let Err(e) = egui_backend.set_fullscreen(false) {
                        eprintln!("Failed to disable fullscreen: {}", e);
                    } else {
                        egui_app
                            .status_bar
                            .set_message("Fullscreen disabled".to_string());
                    }
                }
            }
        }

        egui_app
            .screen
            .set_filter(runtime_state.display_filter(&settings));

        // When the next frame of the system is due, if it runs
        let mut next_frame_due = None;

        // Step emulation frame if ROM is loaded, all required mounts are satisfied, and not paused
        if rom_loaded
            && sys.has_required_mounts()
            && settings.emulation_speed > 0.0
            && !runtime_state.stopped
        {
            // Reset timing when emulation becomes active or speed changes
            let is_emulation_active = true;
            let emulation_speed = if fast_forward {
                let fast = egui_ui::menu_bar::FAST_FORWARD_SPEED as f64 / 100.0;
                settings.emulation_speed.max(fast)
            } else {
                settings.emulation_speed
            };
            let speed_changed =
                (emulation_speed - previous_emulation_speed).abs() > SPEED_CHANGE_THRESHOLD;

            if (!was_emulation_active && is_emulation_active) || speed_changed {
                emulation_start_time = Instant::now();
                total_emulated_time = Duration::ZERO;
                previous_emulation_speed = emulation_speed;
            }
            was_emulation_active = is_emulation_active;

            // Calculate time since emulation started
            let time_since_start = emulation_start_time.elapsed();

            // Get target frame time
            let frame_rate = sys.frame_rate_hz();
            let target_frame_duration = Duration::from_secs_f64(1.0 / frame_rate);

            // Calculate how many frames we need to emulate to catch up
            // Emulation speed affects the target emulated time, not the frame count
            let desired_emulated_time_secs = time_since_start.as_secs_f64() * emulation_speed;
            let current_emulated_time_secs = total_emulated_time.as_secs_f64();
            let time_diff_secs = (desired_emulated_time_secs - current_emulated_time_secs).max(0.0);

            // Determine how many frames to step based on time difference
            // Calculate the actual number of frames we need to catch up
            // We step all necessary frames but only the last one gets drawn
            let frames_behind = (time_diff_secs / target_frame_duration.as_secs_f64()) as usize;

            // Step due frames within the iteration's time budget, so a host
            // that cannot keep up still presents (nearly) every frame.
            let step_start = Instant::now();
            let mut frames_to_step: usize = 0;
            loop {
                let spent = step_start.elapsed();
                let another = if cli_args.benchmark {
                    frame_pacing::step_another_in_benchmark(spent)
                } else {
                    frame_pacing::step_another(frames_to_step, frames_behind, spent)
                };
                if !another {
                    break;
                }
                frames_to_step += 1;
                // Step the frame
                match sys.step_frame() {
                    Ok(frame) => {
                        let pixel_aspect = sys.pixel_aspect(&frame);
                        egui_app.screen.show(frame, pixel_aspect);

                        // Handle audio for each stepped frame
                        let frame_seconds = sys.last_frame_seconds();
                        total_emulated_time += Duration::from_secs_f64(frame_seconds);
                        let samples_per_frame_f =
                            SAMPLE_RATE as f64 * frame_seconds + audio_sample_remainder;
                        let samples_per_frame = samples_per_frame_f.floor() as usize;
                        audio_sample_remainder = samples_per_frame_f - samples_per_frame as f64;
                        let audio_samples = sys.get_audio_samples(samples_per_frame);
                        let gain = audio_out::system_gain(sys.system_type());
                        audio.push_frame_samples(&audio_samples, samples_per_frame, gain);

                        if let Some(stop) = sys.check_breakpoint() {
                            settings.emulation_speed = 0.0;
                            egui_app.property_pane.emulation_speed_percent = 0;
                            egui_app.status_bar.set_message(format!("Paused at {stop}"));
                            break;
                        }
                        if sys.is_off() {
                            let message = "The PC is off. Reset starts it";
                            egui_app.status_bar.set_message(message.to_string());
                        }
                    }
                    Err(e) => {
                        stop_on_error(e.as_ref(), &mut runtime_state, &mut egui_app);
                        break;
                    }
                }
            }

            fps_window_emulated += frames_to_step;

            // A host slower than real time runs the emulation slower instead
            // of accumulating an ever-growing backlog.
            total_emulated_time = frame_pacing::drop_backlog(
                total_emulated_time,
                Duration::from_secs_f64(desired_emulated_time_secs),
            );
            let next_frame = (total_emulated_time + target_frame_duration).as_secs_f64();
            next_frame_due =
                Some(emulation_start_time + Duration::from_secs_f64(next_frame / emulation_speed));

            // Handle keyboard input for emulator
            // We check if egui wants input (e.g., text field focused) and only skip controller updates then.
            // This allows controller input to work even when docked panels are visible.
            let egui_wants_input = egui_backend.egui_ctx().egui_wants_keyboard_input();

            if let EmulatorSystem::SG1000(sg1000_sys) = &mut sys {
                // Keyboard of the SC-3000, with the same rules as for the PC below
                for &(scancode, pressed) in egui_backend.get_sdl2_key_events() {
                    if !(pressed && egui_wants_input) {
                        sg1000_sys.key_event(scancode as u32, pressed);
                    }
                }
                if egui_backend.take_keyboard_focus_lost() {
                    sg1000_sys.release_all_keys();
                }
            }
            if let EmulatorSystem::MSX(msx_sys) = &mut sys {
                for &(scancode, pressed) in egui_backend.get_sdl2_key_events() {
                    if !(pressed && egui_wants_input) {
                        msx_sys.key_event(scancode as u32, pressed);
                    }
                }
                if egui_backend.take_keyboard_focus_lost() {
                    msx_sys.release_all_keys();
                }
            }
            if let EmulatorSystem::Atari800(atari_sys) = &mut sys {
                for &(scancode, pressed) in egui_backend.get_sdl2_key_events() {
                    if !(pressed && egui_wants_input) {
                        atari_sys.key_event(scancode as u32, pressed);
                    }
                }
                if egui_backend.take_keyboard_focus_lost() {
                    atari_sys.release_all_keys();
                }
            }
            if let EmulatorSystem::C64(c64_sys) = &mut sys {
                let input_cfg = runtime_state.input(&settings);
                let keys = egui_backend.get_sdl2_key_events().to_vec();
                let typing = !egui_wants_input && !egui_app.input_dialog.is_capturing();
                let config = runtime_state.c64_input;
                apply_c64_input(c64_sys, &egui_backend, input_cfg, config, &keys, typing);
                if egui_backend.take_keyboard_focus_lost() {
                    c64_sys.release_all_keys();
                }
            } else {
                // Always update, even if egui has focus
                let input_cfg = runtime_state.input(&settings);
                // While a binding is captured the press must not reach the game
                if !egui_app.input_dialog.is_capturing() {
                    apply_controller_input(&mut sys, &egui_backend, input_cfg);
                }
            }
            if let EmulatorSystem::PC(pc_sys) = &mut sys {
                // PC keys go to the emulated keyboard by physical position, in
                // order. Presses only while egui does not want the keyboard;
                // releases always, so no key stays down in the guest.
                for &(scancode, pressed) in egui_backend.get_sdl2_key_events() {
                    if pressed && egui_wants_input {
                        continue;
                    }
                    pc_sys.key_event_sdl2(scancode as u32, pressed);
                }
                if egui_backend.take_keyboard_focus_lost() {
                    pc_sys.release_all_keys();
                }
            }
        } else {
            // Emulation is not active
            was_emulation_active = false;
        }

        // Mouse capture for the emulated mouse of the PC, C64, MSX and PC Engine and for paddles
        // and balls:
        // click the display to capture, Ctrl+F10 to release
        let has_mouse = match &sys {
            EmulatorSystem::PC(_) => true,
            EmulatorSystem::Atari2600(s) => atari2600_input::uses_mouse(s),
            EmulatorSystem::C64(s) => c64::uses_mouse(s),
            EmulatorSystem::MSX(s) => s.uses_mouse(),
            EmulatorSystem::Atari800(s) => s.uses_mouse(),
            EmulatorSystem::PcEngine(s) => s.uses_mouse(),
            _ => false,
        };
        let mouse_allowed = egui_app.property_pane.mouse_enabled
            && has_mouse
            && rom_loaded
            && sys.has_required_mounts()
            && settings.emulation_speed > 0.0;
        if std::mem::take(&mut egui_app.tab_manager.emulator_clicked)
            && has_mouse
            && !egui_backend.is_mouse_captured()
        {
            if mouse_allowed {
                egui_backend.set_mouse_captured(true);
                egui_app
                    .status_bar
                    .set_message("Mouse captured - press Ctrl+F10 to release".to_string());
            } else if !egui_app.property_pane.mouse_enabled {
                egui_app.status_bar.set_message(
                    "Enable \"Mouse Input Enabled\" in the Input pane to use the mouse".to_string(),
                );
            }
        }
        if egui_backend.take_mouse_release_request() {
            egui_app
                .status_bar
                .set_message("Mouse released".to_string());
        }
        if egui_backend.is_mouse_captured() {
            if !mouse_allowed {
                egui_backend.set_mouse_captured(false);
            } else if let EmulatorSystem::PC(pc_sys) = &mut sys {
                let (dx, dy) = egui_backend.take_mouse_motion();
                let scale = egui_app.property_pane.mouse_sensitivity;
                if dx != 0 || dy != 0 {
                    pc_sys.mouse_motion(
                        (dx as f32 * scale).round() as i32,
                        (dy as f32 * scale).round() as i32,
                    );
                }
                let [left, right, middle] = egui_backend.mouse_buttons();
                pc_sys.mouse_buttons(left, right, middle);
                pc_sys.mouse_wheel(egui_backend.take_mouse_wheel());
            } else if let EmulatorSystem::MSX(msx_sys) = &mut sys {
                let (dx, dy) = egui_backend.take_mouse_motion();
                let scale = egui_app.property_pane.mouse_sensitivity;
                let [x, y] = [dx, dy].map(|motion| (motion as f32 * scale).round() as i32);
                msx_sys.move_mouse(x, y);
                let [left, right, _] = egui_backend.mouse_buttons();
                msx_sys.set_mouse_buttons(left, right);
            } else if let EmulatorSystem::PcEngine(pce_sys) = &mut sys {
                let (dx, dy) = egui_backend.take_mouse_motion();
                let scale = egui_app.property_pane.mouse_sensitivity;
                let [x, y] = [dx, dy].map(|motion| (motion as f32 * scale).round() as i32);
                pce_sys.move_mouse(x, y);
                let [left, right, _] = egui_backend.mouse_buttons();
                pce_sys.set_mouse_buttons(left, right);
            } else if let EmulatorSystem::Atari800(atari_sys) = &mut sys {
                // Both paddles of a pair: one for each axis
                let (dx, dy) = egui_backend.take_mouse_motion();
                let scale = egui_app.property_pane.mouse_sensitivity;
                let buttons = egui_backend.mouse_buttons();
                for (paddle, motion) in [dx, dy].into_iter().enumerate() {
                    let steps = (motion as f32 * scale * 0.5).round() as i32;
                    atari_sys.turn_paddle(paddle, steps);
                    if buttons[paddle] {
                        atari_sys.press_paddle_button(paddle);
                    }
                }
            } else if let EmulatorSystem::Atari2600(atari_sys) = &mut sys {
                let (dx, dy) = egui_backend.take_mouse_motion();
                let scale = egui_app.property_pane.mouse_sensitivity;
                let motion = [dx as f32 * scale, dy as f32 * scale];
                let button = egui_backend.mouse_buttons()[0];
                atari2600_input::apply_mouse(atari_sys, motion, button);
            } else if let EmulatorSystem::C64(c64_sys) = &mut sys {
                let (dx, dy) = egui_backend.take_mouse_motion();
                let scale = egui_app.property_pane.mouse_sensitivity;
                let motion = [dx as f32 * scale, dy as f32 * scale];
                let [left, right, _] = egui_backend.mouse_buttons();
                c64::apply_mouse(c64_sys, motion, [left, right], runtime_state.c64_input);
            }
        } else if let EmulatorSystem::PcEngine(pce_sys) = &mut sys {
            pce_sys.set_mouse_buttons(false, false);
        }

        // A light gun and the DS's pen point at the pointer, so the mouse stays free
        let pointer = egui_app
            .tab_manager
            .emulator_pointer
            .filter(|_| egui_app.property_pane.mouse_enabled);
        if let EmulatorSystem::NDS(nds_sys) = &mut sys {
            nds_sys.set_pen(pointer.and_then(|(position, pressed)| pressed.then_some(position)));
        }
        if let EmulatorSystem::Atari2600(atari_sys) = &mut sys {
            atari2600_input::apply_pointer(
                atari_sys,
                pointer.map(|(position, _)| position),
                pointer.is_some_and(|(_, button)| button),
            );
        }

        // End egui frame and render
        egui_backend.end_frame();
        if let Some(problem) = egui_app.screen.take_problem() {
            egui_app.tab_manager.add_log(problem.clone());
            egui_app.status_bar.set_error(problem);
        }

        if cli_args.no_gui {
            if runtime_state.stopped {
                break; // The error has been printed
            }
            if egui_app.status_bar.message != printed_message {
                printed_message.clone_from(&egui_app.status_bar.message);
                println!("{printed_message}");
            }
        }

        let frame_dt = last_frame.elapsed();
        fps_window_presented += 1;
        // Emulated FPS, averaged over windows of half a second.
        let window = fps_window_start.elapsed();
        if window >= Duration::from_millis(500) {
            let secs = window.as_secs_f64();
            current_fps = (fps_window_emulated as f64 / secs) as f32;
            if cli_args.benchmark && fps_window_emulated > 0 {
                eprintln!(
                    "emulated {:.1} fps, presented {:.1} fps",
                    current_fps,
                    fps_window_presented as f64 / secs
                );
            }
            fps_window_start = Instant::now();
            fps_window_emulated = 0;
            fps_window_presented = 0;
        }

        system_ran = next_frame_due.is_some();

        // Frame timing - skip sleep in benchmark mode
        if !cli_args.benchmark {
            if let Some(due) = next_frame_due {
                idle.wake();
                let due_in = due.saturating_duration_since(Instant::now());
                std::thread::sleep(frame_pacing::sleep_while_running(frame_dt, due_in));
            } else {
                let repaint_after = egui_backend.repaint_after();
                if egui_backend.wait_for_event(idle.wait(frame_dt, repaint_after)) {
                    idle.wake();
                }
            }
        }
        last_frame = Instant::now();
    }

    // Persist guest writes to mounted disk images before exiting.
    for line in flush_disk_images(&mut sys, &runtime_state, None) {
        println!("{}", line);
    }
    if cli_args.no_gui && runtime_state.stopped {
        std::process::exit(1);
    }
}

#[cfg(test)]
mod pixel_aspect_tests {
    use super::*;

    /// Proportions of the whole picture, which is how one notices an error
    #[test]
    fn systems_have_the_pixels_of_their_screens() {
        use SystemType as S;
        for (system, width, height, expected) in [
            (S::NES, 256, 240, 8.0 / 7.0),
            (S::SNES, 256, 224, 8.0 / 7.0),
            (S::SNES, 512, 224, 4.0 / 7.0),
            (S::SMS, 256, 192, 8.0 / 7.0),
            (S::ColecoVision, 256, 192, 8.0 / 7.0),
            (S::SG1000, 256, 192, 8.0 / 7.0),
            (S::MSX, 272, 240, 8.0 / 7.0),
            (S::MSX2, 544, 240, 4.0 / 7.0),
            (S::MSX2, 544, 480, 8.0 / 7.0),
            (S::MegaDrive, 320, 224, 32.0 / 35.0),
            (S::MegaDrive, 256, 224, 8.0 / 7.0),
            (S::MegaDrive, 320, 448, 64.0 / 35.0),
            (S::PcEngine, 256, 224, 8.0 / 7.0),
            (S::PcEngine, 512, 224, 4.0 / 7.0),
            (S::Atari2600, 320, 228, 6.0 / 7.0),
            (S::Atari5200, 336, 240, 6.0 / 7.0),
            (S::Atari800, 336, 240, 6.0 / 7.0),
            (S::Atari7800, 320, 240, 6.0 / 7.0),
            (S::PC, 320, 200, 5.0 / 6.0),
            (S::PC, 720, 400, 20.0 / 27.0),
            (S::PC, 640, 480, 1.0),
            (S::GameBoy, 160, 144, 1.0),
            (S::GBA, 240, 160, 1.0),
            (S::N64, 640, 480, 1.0),
        ] {
            let sys = create_system(system, &Settings::default());
            let aspect = sys.pixel_aspect(&Frame::new(width, height));
            assert!(
                (aspect - expected).abs() < 0.002,
                "{} {width}x{height}: {aspect}, not {expected}",
                system.name()
            );
        }
        // Their first model or mode decides here
        for system in [S::C64, S::PS1, S::Saturn] {
            let sys = create_system(system, &Settings::default());
            let aspect = sys.pixel_aspect(&Frame::new(320, 240));
            assert!((0.74..1.12).contains(&aspect), "{}", system.name());
        }
    }
}

#[cfg(test)]
mod cli_tests {
    use super::*;

    fn parse(arguments: &str) -> Result<CliArgs, String> {
        CliArgs::parse(arguments.split_whitespace().map(String::from))
    }

    #[test]
    fn options_and_the_file_are_read() {
        let args = parse("--no-gui -f -S pc game.img -b 0x7C00 --debug-dump-pc 32768").unwrap();
        assert!(args.no_gui && args.fullscreen);
        assert_eq!(args.system.as_deref(), Some("pc"));
        assert_eq!(args.rom_path.as_deref(), Some("game.img"));
        let addresses: Vec<_> = args.breakpoints.iter().map(|b| b.address).collect();
        assert_eq!(addresses, [0x7C00, 0x8000]);
        let args = parse("--create-blank-disk a.img 360k").unwrap();
        assert_eq!(args.create_blank_disk.unwrap().1, "360k");
    }

    #[test]
    fn breakpoints_can_name_a_processor() {
        let args = parse("game.nds -b 0x2000000 -w arm7:0x4000180 -r ARM9:16").unwrap();
        let mut sys = EmulatorSystem::NDS(Box::new(emu_nds::NdsSystem::new()));
        apply_debug_options(&mut sys, &args).unwrap();
        use emu_core::breakpoints::Breakpoint;
        let mut breakpoints = sys.get_breakpoints();
        breakpoints.sort_by_key(|(_, breakpoint)| breakpoint.address);
        assert_eq!(
            breakpoints,
            [
                (0, Breakpoint::new_read(16)),
                (0, Breakpoint::new_execute(0x0200_0000)),
                (1, Breakpoint::new_write(0x0400_0180)),
            ]
        );
        // Names that the system does not have
        let args = parse("-b z80:0").unwrap();
        let error = apply_debug_options(&mut sys, &args).unwrap_err();
        assert!(error.contains("ARM9, ARM7"), "{error}");
        let mut sys = EmulatorSystem::NES(Box::default());
        assert!(apply_debug_options(&mut sys, &args).is_err());
        assert!(parse("-b arm7:").is_err());
    }

    #[test]
    fn what_is_missing_without_the_gui_is_named() {
        let settings = Settings::default();
        let nes = create_system(SystemType::NES, &settings);
        assert!(nothing_to_run(&nes, false).contains("--no-gui needs"));
        assert!(nothing_to_run(&nes, true).starts_with("NES needs: "));
        // These start without a file.
        assert!(create_system(SystemType::PC, &settings).has_required_mounts());
    }

    #[test]
    fn mistakes_are_reported() {
        for (arguments, expected) in [
            ("--fullscren game.nes", "--fullscren"),
            ("--slot2", "--slot2 needs a value"),
            ("--create-blank-disk a.img", "needs a value"),
            ("-b 0xZZ", "0xZZ"),
            ("--trace-limit many", "needs a number"),
            ("a.nes b.nes", "b.nes"),
        ] {
            let error = parse(arguments).err().unwrap();
            assert!(error.contains(expected), "{arguments}: {error}");
        }
    }
}

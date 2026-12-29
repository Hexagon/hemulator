//! The console as a whole

use crate::bus::{Hardware, Model, Region};
use crate::card::{CardError, CardState, HuCard};
use crate::cd::CdMemory;
use crate::memory_base::{self, MemoryBase};
use crate::mouse::MousePort;
use crate::pad::{PadKind, PADS};
use emu_core::apu::TimingMode;
use emu_core::cpu_huc6280::{CpuHuc6280, Registers};
use emu_core::debug::Debugger;
use emu_core::huc6260::{Colors, LINE_CLOCKS, MASTER_HZ};
use emu_core::logging::{log, LogCategory, LogLevel};
use emu_core::optical::{Disc, DiscError};
use emu_core::options::{parse, MachineOption, OptionError};
use emu_core::types::Frame;
use emu_core::{MountKind, MountPointInfo, System};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::borrow::Cow;
use std::sync::Arc;
use thiserror::Error;

/// Mount points
const CARD: &str = "Cartridge";
const SAVE_RAM: &str = "SaveRam";
const SYSTEM_CARD: &str = "bios";
const DISC: &str = "disc";
const MEMORY_BASE: &str = "memory_base";

const STATE_SYSTEM: &str = "pcengine";
const STATE_VERSION: u32 = 1;

/// PC Engine emulator errors
#[derive(Debug, Error)]
pub enum PcEngineError {
    #[error("Invalid mount point: {0}")]
    InvalidMountPoint(String),
    #[error(transparent)]
    Card(#[from] CardError),
    #[error(transparent)]
    Disc(#[from] DiscError),
    #[error("A Memory Base 128 has {} bytes, not {0}", memory_base::SIZE)]
    MemoryBase(usize),
}

/// What a save state consists of
#[derive(Serialize, Deserialize)]
struct SaveState {
    system: String,
    version: u32,
    cpu: Registers,
    hardware: Value,
    card: Option<CardState>,
}

/// PC Engine, TurboGrafx-16 or SuperGrafx
pub struct PcEngineSystem {
    pub(crate) cpu: CpuHuc6280<Hardware>,
    /// Console that was asked for. Without one the card decides.
    chosen_model: Option<Model>,
    /// Console that the card is for
    card_model: Model,
    /// The game on a card. It takes the slot of the system card.
    cartridge: Option<HuCard>,
    system_card: Option<HuCard>,
    cd_memory: CdMemory,
    /// The game has got its save file.
    has_save_file: bool,

    pub(crate) instruction_tracer: emu_core::instruction_tracer::InstructionTracer,
    pub(crate) breakpoint_manager: emu_core::breakpoints::BreakpointManager,
}

impl Default for PcEngineSystem {
    fn default() -> Self {
        Self::new()
    }
}

impl PcEngineSystem {
    pub fn new() -> Self {
        Self {
            cpu: CpuHuc6280::new(Hardware::new(Model::default())),
            chosen_model: None,
            card_model: Model::default(),
            cartridge: None,
            system_card: None,
            cd_memory: CdMemory::default(),
            has_save_file: false,
            instruction_tracer: emu_core::instruction_tracer::InstructionTracer::new(),
            breakpoint_manager: emu_core::breakpoints::BreakpointManager::new(),
        }
    }

    pub(crate) fn hardware(&self) -> &Hardware {
        &self.cpu.bus
    }

    fn hardware_mut(&mut self) -> &mut Hardware {
        &mut self.cpu.bus
    }

    fn power_on(&mut self, model: Model) {
        self.cpu.bus.power_on(model);
        self.cpu.regs = Registers::default();
        self.cpu.reset();
    }

    // --- Settings ---

    pub fn model(&self) -> Model {
        self.hardware().model
    }

    /// Choose the console, or let the card decide. Turns it off and on if it is another
    /// one.
    pub fn set_model(&mut self, model: Option<Model>) {
        self.chosen_model = model;
        if self.wanted_model() != self.model() {
            self.power_on(self.wanted_model());
        }
    }

    fn wanted_model(&self) -> Model {
        self.chosen_model.unwrap_or(self.card_model)
    }

    /// Insert a card that is for the SuperGrafx. Nothing in the card says so, but its
    /// file often has the extension `sgx`.
    pub fn mount_supergrafx_card(&mut self, data: &[u8]) -> Result<(), PcEngineError> {
        self.insert_card(data, Model::SuperGrafx)
    }

    fn insert_card(&mut self, data: &[u8], model: Model) -> Result<(), PcEngineError> {
        let card = HuCard::new(data)?;
        log(LogCategory::Bus, LogLevel::Info, || {
            format!("PC Engine: HuCard of {} bytes for {model:?}", card.size())
        });
        self.cartridge = Some(card);
        self.card_model = model;
        self.start_game();
        Ok(())
    }

    /// Insert a disc in the CD-ROM unit, and turn the console off and on. It stays on
    /// if a disc was taken out before, since some games have two.
    pub fn insert_disc(&mut self, disc: Disc) {
        log(LogCategory::Bus, LogLevel::Info, || {
            format!("PC Engine: disc with {} tracks", disc.tracks().len())
        });
        let hardware = self.hardware_mut();
        hardware.disc = Some(Arc::new(disc));
        if hardware.waits_for_disc {
            hardware.change_disc();
        } else {
            self.start_game();
        }
    }

    fn insert_system_card(&mut self, data: &[u8]) -> Result<(), PcEngineError> {
        self.system_card = Some(HuCard::new(data)?);
        self.connect();
        Ok(())
    }

    /// There is another game: it has its own save file.
    fn start_game(&mut self) {
        self.hardware_mut().backup.load(&[]);
        self.has_save_file = false;
        self.connect();
    }

    /// Connect what is there, and turn the console on. The CD-ROM unit comes with a
    /// system card or a disc.
    fn connect(&mut self) {
        let is_system_card = self.cartridge.is_none() && self.system_card.is_some();
        let card = self.cartridge.as_ref().or(self.system_card.as_ref());
        let card = card.cloned();
        let has_unit = self.system_card.is_some() || self.hardware().disc.is_some();
        let cd_memory = has_unit.then_some(self.cd_memory);
        let hardware = self.hardware_mut();
        hardware.card = card;
        hardware.is_system_card = is_system_card;
        hardware.cd_memory = cd_memory;
        self.power_on(self.wanted_model());
    }

    /// Choose the RAM of the CD-ROM unit. Turns the console off and on if it is another.
    pub fn set_cd_memory(&mut self, memory: CdMemory) {
        if memory != self.cd_memory {
            self.cd_memory = memory;
            self.connect();
        }
    }

    pub fn region(&self) -> Region {
        self.hardware().region
    }

    /// Choose where the console is from. Turns it off and on if that is somewhere else.
    pub fn set_region(&mut self, region: Region) {
        if region != self.region() {
            self.hardware_mut().region = region;
            self.power_on(self.model());
        }
    }

    /// Choose the kind of all pads.
    pub fn set_pad_kind(&mut self, kind: PadKind) {
        self.hardware_mut().port.kind = kind;
    }

    /// Connect a multitap for five pads. Without it there is one.
    pub fn set_multitap(&mut self, has_multitap: bool) {
        self.hardware_mut().port.has_multitap = has_multitap;
    }

    /// Connect the backup memory. Turns the console off and on if that is new.
    pub fn set_backup(&mut self, has_backup: bool) {
        if has_backup != self.hardware().has_backup {
            self.hardware_mut().has_backup = has_backup;
            self.power_on(self.model());
        }
    }

    /// Set the pressed buttons of the pad `n` from 0 to 4, see [`crate::buttons`].
    pub fn set_buttons(&mut self, n: usize, pressed: u16) {
        debug_assert!(n < PADS);
        if let Some(buttons) = self.hardware_mut().port.buttons.get_mut(n) {
            *buttons = pressed;
        }
    }

    /// Connect the mouse in the place of a pad, or take it away.
    pub fn set_mouse(&mut self, port: MousePort) {
        self.hardware_mut().port.mouse.port = port;
    }

    pub fn uses_mouse(&self) -> bool {
        self.hardware().port.mouse.port != MousePort::None
    }

    /// The mouse has moved, to the right and down.
    pub fn move_mouse(&mut self, x: i32, y: i32) {
        self.hardware_mut().port.mouse.move_by(x, y);
    }

    /// Set the buttons of the mouse. Run and Select are those of the pad that it is in the
    /// place of.
    pub fn set_mouse_buttons(&mut self, left: bool, right: bool) {
        self.hardware_mut().port.mouse.set_buttons(left, right);
    }

    pub fn memory_base(&self) -> &MemoryBase {
        &self.hardware().port.memory_base
    }

    /// Connect the Memory Base 128. It keeps its contents.
    pub fn set_memory_base(&mut self, is_connected: bool) {
        if is_connected != self.memory_base().is_connected() {
            self.hardware_mut().port.memory_base.connect(is_connected);
        }
    }

    // --- Output ---

    /// Choose the output for the picture.
    pub fn set_colors(&mut self, colors: Colors) {
        self.hardware_mut().picture.colors = colors;
    }

    /// Take the audio for `count` samples at 44.1 kHz, left and right in turns.
    pub fn get_audio_samples(&mut self, count: usize) -> Vec<i16> {
        self.hardware_mut().take_samples(count)
    }

    // --- Debugging ---

    /// Video memory and sprite table of video controller `n` (1 is in the SuperGrafx)
    pub fn video_memory(&self, n: usize) -> Option<(&[u16], &[u16])> {
        let vdc = self.hardware().vdcs.get(n)?;
        Some((vdc.vram(), vdc.sprite_table()))
    }

    /// The 512 colours as 0xAARRGGBB
    pub fn colors(&self) -> Vec<u32> {
        let hardware = self.hardware();
        emu_core::huc6260::palette(hardware.vce.colors(), hardware.picture.colors)
    }

    emu_core::impl_instruction_tracer_methods!();
    emu_core::impl_breakpoint_methods!();

    pub fn get_breakpoint_manager(&self) -> &emu_core::breakpoints::BreakpointManager {
        &self.breakpoint_manager
    }

    fn step(&mut self) {
        if self.instruction_tracer.is_enabled() {
            self.trace_instruction();
        }
        emu_core::watched_call!(self.breakpoint_manager, self.cpu.step());
    }
}

impl System for PcEngineSystem {
    type Error = PcEngineError;

    fn frame_rate_hz(&self) -> f64 {
        MASTER_HZ / (LINE_CLOCKS * self.hardware().vce.lines() as u32) as f64
    }

    fn pixel_aspect(&self, frame: &Frame) -> f64 {
        let dot_hz = MASTER_HZ / emu_core::huc6260::divider_of(frame.width as usize) as f64;
        emu_core::pixel_aspect::television(dot_hz, TimingMode::Ntsc)
    }

    fn emulation_info(&self) -> emu_core::emulation::EmulationInfo {
        use emu_core::emulation::{Component as C, EmulationInfo, Execution::*};
        let video = match self.model() {
            Model::PcEngine => "HuC6270 + HuC6260",
            Model::SuperGrafx => "Two HuC6270 + HuC6202 + HuC6260",
        };
        let mut parts = vec![
            C::processor("CPU", "Hudson HuC6280", Interpreter),
            C::lle("Video", video),
            C::lle("Audio", "HuC6280 PSG"),
            C::lle("I/O", "Pads, multitap, mouse and Memory Base 128"),
        ];
        if self.hardware().cd.is_some() {
            parts.push(C::hle("CD-ROM", "Drive with SCSI commands"));
            parts.push(C::lle("CD-ROM audio", "MSM5205 and CD audio"));
        }
        EmulationInfo::new(parts)
    }

    fn reset(&mut self) {
        // The console has no reset button.
        self.power_on(self.wanted_model());
        log(LogCategory::Bus, LogLevel::Info, || {
            "PC Engine: power off and on".to_string()
        });
    }

    fn step_frame(&mut self) -> Result<Frame, Self::Error> {
        if self.hardware().card.is_some() {
            let field = self.hardware().vce.fields();
            while self.hardware().vce.fields() == field {
                let pc = self.cpu.regs.pc as u32;
                if self.breakpoint_manager.stops_at(pc) {
                    break;
                }
                self.step();
            }
        }
        Ok(self.hardware().picture.frame())
    }

    fn supports_save_states(&self) -> bool {
        true
    }

    fn save_state(&self) -> Value {
        let hardware = self.hardware();
        let state = SaveState {
            system: STATE_SYSTEM.to_string(),
            version: STATE_VERSION,
            cpu: self.cpu.regs,
            hardware: serde_json::to_value(hardware).unwrap_or_default(),
            card: hardware.card.as_ref().map(|card| card.state().clone()),
        };
        serde_json::to_value(state).unwrap_or_default()
    }

    fn load_state(&mut self, state: &Value) -> Result<(), serde_json::Error> {
        let error = <serde_json::Error as serde::de::Error>::custom;
        let state = SaveState::deserialize(state)?;
        if state.system != STATE_SYSTEM || state.version != STATE_VERSION {
            return Err(error("not a state of this emulator"));
        }
        let hardware = Hardware::deserialize(state.hardware)?;
        let mut card = self.hardware().card.clone();
        if let (Some(card), Some(state)) = (&mut card, state.card) {
            if !card.set_state(state) {
                return Err(error("a state of another game"));
            }
        }
        if !self.hardware_mut().restore(hardware) {
            return Err(error("the state is damaged"));
        }
        self.hardware_mut().card = card;
        self.cpu.regs = state.cpu;
        Ok(())
    }

    fn machine_options(&self) -> Vec<MachineOption> {
        let hardware = self.hardware();
        vec![
            MachineOption::new("model", "Console", self.chosen_model)
                .automatic_is(hardware.model)
                .restarts(),
            MachineOption::new("region", "Region", hardware.region).restarts(),
            MachineOption::new("pads", "Pads", hardware.port.kind),
            MachineOption::new("turbo_1", "Turbo for button I", hardware.port.turbo[0]),
            MachineOption::new("turbo_2", "Turbo for button II", hardware.port.turbo[1]),
            MachineOption::new(
                "multitap",
                "Multitap (5 players)",
                hardware.port.has_multitap,
            ),
            // A game that does not know the mouse sees all directions pressed.
            MachineOption::new("mouse", "Mouse", hardware.port.mouse.port).per_game(),
            MachineOption::new(
                "memory_base",
                "Memory Base 128",
                hardware.port.memory_base.is_connected(),
            ),
            MachineOption::new("backup", "Backup memory", hardware.has_backup).restarts(),
            MachineOption::new("cd_memory", "CD-ROM² memory", self.cd_memory).restarts(),
            MachineOption::new("colors", "Colors", hardware.picture.colors),
        ]
    }

    fn set_machine_option(&mut self, id: &str, value: &str) -> Result<(), OptionError> {
        match id {
            "model" => self.set_model(parse(id, value)?),
            "region" => self.set_region(parse(id, value)?),
            "pads" => self.set_pad_kind(parse(id, value)?),
            "turbo_1" => self.hardware_mut().port.turbo[0] = parse(id, value)?,
            "turbo_2" => self.hardware_mut().port.turbo[1] = parse(id, value)?,
            "multitap" => self.set_multitap(parse(id, value)?),
            "mouse" => self.set_mouse(parse(id, value)?),
            "memory_base" => self.set_memory_base(parse(id, value)?),
            "backup" => self.set_backup(parse(id, value)?),
            "cd_memory" => self.set_cd_memory(parse(id, value)?),
            "colors" => self.set_colors(parse(id, value)?),
            _ => return Err(OptionError::unknown_option(id)),
        }
        Ok(())
    }

    fn mount_points(&self) -> Vec<MountPointInfo> {
        let extensions = |list: &[&str]| list.iter().map(|e| e.to_string()).collect();
        // A game is on a card or on a disc, and a disc needs a card in the slot. A system
        // card alone plays audio CDs.
        let has_disc = self.hardware().disc.is_some();
        let has_cartridge = self.cartridge.is_some();
        vec![
            MountPointInfo {
                id: CARD.to_string(),
                name: "HuCard".to_string(),
                extensions: extensions(&["pce", "sgx", "bin"]),
                required: has_cartridge || !(has_disc || self.system_card.is_some()),
                kind: MountKind::Game,
            },
            MountPointInfo {
                id: DISC.to_string(),
                name: "CD-ROM".to_string(),
                extensions: extensions(&["cue", "chd", "iso", "bin", "img"]),
                required: has_disc && !has_cartridge,
                kind: MountKind::Disc,
            },
            MountPointInfo {
                id: SYSTEM_CARD.to_string(),
                name: "System Card".to_string(),
                extensions: extensions(&["pce", "bin", "rom"]),
                required: has_disc && !has_cartridge,
                kind: MountKind::Firmware,
            },
            MountPointInfo {
                id: SAVE_RAM.to_string(),
                name: "Save RAM".to_string(),
                extensions: extensions(&["srm", "sav"]),
                required: false,
                kind: MountKind::Save,
            },
            MountPointInfo {
                id: MEMORY_BASE.to_string(),
                name: "Memory Base 128".to_string(),
                extensions: extensions(&["mb128", "sav", "bin"]),
                required: false,
                kind: MountKind::Save,
            },
        ]
    }

    fn mount(&mut self, mount_point_id: &str, data: &[u8]) -> Result<(), Self::Error> {
        match mount_point_id {
            CARD => self.insert_card(data, Model::PcEngine)?,
            SYSTEM_CARD => self.insert_system_card(data)?,
            // One file; a CUE sheet with its files is opened by the frontend
            DISC => self.insert_disc(Disc::from_image(Box::new(data.to_vec()))?),
            SAVE_RAM => {
                let hardware = self.hardware_mut();
                match &mut hardware.card {
                    Some(card) if card.has_ram() => card.load_ram(data),
                    _ => hardware.backup.load(data),
                }
                self.has_save_file = true;
            }
            MEMORY_BASE => {
                let memory = &mut self.hardware_mut().port.memory_base;
                let loaded = memory.load(data);
                loaded.ok_or(PcEngineError::MemoryBase(data.len()))?;
            }
            other => return Err(PcEngineError::InvalidMountPoint(other.to_string())),
        }
        Ok(())
    }

    fn unmount(&mut self, mount_point_id: &str) -> Result<(), Self::Error> {
        match mount_point_id {
            CARD => {
                self.cartridge = None;
                self.card_model = Model::default();
                self.start_game();
            }
            SYSTEM_CARD => {
                self.system_card = None;
                self.connect();
            }
            DISC => {
                let is_cd_game = self.cartridge.is_none() && self.system_card.is_some();
                let hardware = self.hardware_mut();
                hardware.disc = None;
                if is_cd_game && hardware.cd.is_some() {
                    hardware.change_disc();
                } else {
                    self.start_game();
                }
            }
            SAVE_RAM => self.has_save_file = false,
            MEMORY_BASE => self.hardware_mut().port.memory_base = MemoryBase::default(),
            other => return Err(PcEngineError::InvalidMountPoint(other.to_string())),
        }
        Ok(())
    }

    fn is_mounted(&self, mount_point_id: &str) -> bool {
        match mount_point_id {
            CARD => self.cartridge.is_some(),
            SYSTEM_CARD => self.system_card.is_some(),
            DISC => self.hardware().disc.is_some(),
            SAVE_RAM => self.has_save_file,
            MEMORY_BASE => self.memory_base().is_connected(),
            _ => false,
        }
    }

    fn save_ram_mount(&self) -> Option<&'static str> {
        let hardware = self.hardware();
        let card = hardware.card.as_ref()?;
        (card.has_ram() || hardware.uses_backup()).then_some(SAVE_RAM)
    }

    fn modified_media(&self, mount_point_id: &str) -> Option<Cow<'_, [u8]>> {
        if mount_point_id == MEMORY_BASE {
            let memory = self.memory_base();
            return memory.is_modified().then(|| memory.data().into());
        }
        if mount_point_id != SAVE_RAM {
            return None;
        }
        let hardware = self.hardware();
        let card = hardware.card.as_ref()?;
        let data = if card.has_ram() {
            card.is_ram_modified().then(|| card.ram())
        } else {
            let backup = &hardware.backup;
            backup.is_modified().then(|| backup.data())
        };
        data.map(Cow::Borrowed)
    }

    fn mark_media_saved(&mut self, mount_point_id: &str) {
        if mount_point_id == MEMORY_BASE {
            self.hardware_mut().port.memory_base.mark_saved();
        } else if mount_point_id == SAVE_RAM {
            let hardware = self.hardware_mut();
            hardware.backup.mark_saved();
            if let Some(card) = &mut hardware.card {
                card.mark_saved();
            }
        }
    }

    fn debugger(&self) -> Option<&dyn Debugger> {
        Some(self)
    }

    /// Cycles of the processor at its high speed since the console was turned on
    fn get_total_cycles(&self) -> u64 {
        self.hardware().clock / 3
    }
}

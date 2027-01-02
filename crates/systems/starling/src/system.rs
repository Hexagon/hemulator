//! The console as a whole

use crate::bus::{Hardware, CPU_HZ, ROM_SIZE};
use crate::compiler::{self, CompileError};
use emu_core::apu::TimingMode;
use emu_core::cpu_68000::{Cpu68000, Registers};
use emu_core::debug::Debugger;
use emu_core::huc6260::{LINE_CLOCKS, MASTER_HZ};
use emu_core::logging::{log, LogCategory, LogLevel};
use emu_core::types::Frame;
use emu_core::{MountKind, MountPointInfo, System};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::borrow::Cow;
use std::sync::{Arc, OnceLock};
use thiserror::Error;

/// Mount points
pub const CARTRIDGE: &str = "Cartridge";
pub const SAVES: &str = "Saves";

const START: &str = include_str!("start.s16");
const STATE_SYSTEM: &str = "starling";
const STATE_VERSION: u32 = 2;

#[derive(Debug, Error)]
pub enum StarlingError {
    #[error("Invalid mount point: {0}")]
    InvalidMountPoint(String),
    #[error("this is neither a Starling-16 ROM nor the text of a game")]
    NotAGame,
    #[error("a ROM has up to {} bytes, not {0}", ROM_SIZE)]
    TooBig(usize),
    #[error("this ROM requires a different Dream Machine revision or unavailable hardware")]
    UnsupportedHardware,
    #[error("the saves have {0} bytes, which is too many")]
    Saves(usize),
}

/// What a save state consists of
#[derive(Serialize, Deserialize)]
struct SaveState {
    system: String,
    version: u32,
    /// Title of the game
    title: String,
    cpu: Registers,
    hardware: Value,
}

pub struct StarlingSystem {
    pub(crate) cpu: Cpu68000<Hardware>,
    has_cartridge: bool,
    /// The mistake in a game whose text could not be compiled
    error: Option<CompileError>,
    /// The saves as they are in their file
    saved: Vec<u8>,
    has_save_file: bool,

    pub(crate) instruction_tracer: emu_core::instruction_tracer::InstructionTracer,
    pub(crate) breakpoint_manager: emu_core::breakpoints::BreakpointManager,
}

/// The ROM in the console, which asks for a cartridge
pub fn start_rom() -> Arc<[u8]> {
    static ROM: OnceLock<Arc<[u8]>> = OnceLock::new();
    let build = || compiler::compile(START).unwrap_or_else(|error| compiler::error_rom(&error));
    ROM.get_or_init(|| build().into()).clone()
}

impl Default for StarlingSystem {
    fn default() -> Self {
        Self::new()
    }
}

impl StarlingSystem {
    pub fn new() -> Self {
        let mut hardware = Hardware::new(start_rom());
        let saved = hardware.eeprom.data_mut().to_vec();
        let mut system = Self {
            cpu: Cpu68000::new(hardware),
            has_cartridge: false,
            error: None,
            saved,
            has_save_file: false,
            instruction_tracer: emu_core::instruction_tracer::InstructionTracer::new(),
            breakpoint_manager: emu_core::breakpoints::BreakpointManager::new(),
        };
        system.cpu.reset();
        system
    }

    fn hardware(&self) -> &Hardware {
        &self.cpu.bus
    }

    fn hardware_mut(&mut self) -> &mut Hardware {
        &mut self.cpu.bus
    }

    /// Turn the console on with this ROM.
    fn power_on(&mut self, rom: Arc<[u8]>) {
        let old = self.hardware();
        let mut hardware = Hardware::new(rom);
        hardware.held = old.held;
        hardware.eeprom = old.eeprom.clone();
        hardware.eeprom.power_cycle();
        self.cpu.bus = hardware;
        self.cpu.regs = Registers::default();
        self.cpu.reset();
    }

    /// Another game has other saves.
    fn insert(&mut self, rom: Arc<[u8]>) {
        self.power_on(rom);
        self.hardware_mut().eeprom.data_mut().fill(0xFF);
        self.saved = self.hardware().eeprom.data().to_vec();
        self.has_save_file = false;
    }

    /// Set the pressed buttons of the pad 0 through 3, see [`crate::buttons`].
    pub fn set_buttons(&mut self, n: usize, pressed: u16) {
        if let Some(held) = self.hardware_mut().held.get_mut(n) {
            *held = pressed;
        }
    }

    /// Whether a game requested the mouse.
    pub fn uses_mouse(&self) -> bool {
        self.hardware().uses_mouse()
    }

    pub fn mouse(&mut self, dx: i32, dy: i32, left: bool, right: bool) {
        self.hardware_mut()
            .mouse(dx, dy, left as u16 | ((right as u16) << 1));
    }

    /// The mistake in the text of the game. The console shows it too.
    pub fn error(&self) -> Option<&CompileError> {
        self.error.as_ref()
    }

    /// Take the audio for `count` samples at 44.1 kHz, left and right in turns.
    pub fn get_audio_samples(&mut self, count: usize) -> Vec<i16> {
        self.hardware_mut().take_samples(count)
    }

    // --- Debugging ---

    /// Video memory and sprite table of a video chip
    pub fn video_memory(&self, n: usize) -> Option<(&[u16], &[u16])> {
        let vdc = self.hardware().vdcs.get(n)?;
        Some((vdc.vram(), vdc.sprite_table()))
    }

    emu_core::impl_instruction_tracer_methods!();
    emu_core::impl_breakpoint_methods!();

    pub fn get_breakpoint_manager(&self) -> &emu_core::breakpoints::BreakpointManager {
        &self.breakpoint_manager
    }

    pub(crate) fn step(&mut self) {
        if !self.instruction_tracer.is_enabled() {
            emu_core::watched_call!(self.breakpoint_manager, self.cpu.step());
            return;
        }
        let instruction = self.disassemble_instruction(self.cpu.regs.instruction_address());
        emu_core::watched_call!(self.breakpoint_manager, self.cpu.step());
        if let Some(instruction) = instruction {
            let state = self.get_cpu_state();
            self.instruction_tracer.trace(instruction, state);
        }
    }
}

impl System for StarlingSystem {
    type Error = StarlingError;

    fn frame_rate_hz(&self) -> f64 {
        MASTER_HZ / (LINE_CLOCKS * self.hardware().vce.lines() as u32) as f64
    }

    fn pixel_aspect(&self, frame: &Frame) -> f64 {
        let dot_hz = MASTER_HZ / emu_core::huc6260::divider_of(frame.width as usize) as f64;
        emu_core::pixel_aspect::television(dot_hz, TimingMode::Ntsc)
    }

    fn emulation_info(&self) -> emu_core::emulation::EmulationInfo {
        use emu_core::emulation::{Component as C, EmulationInfo, Execution::*};
        EmulationInfo::new(vec![
            C::processor("CPU", "Motorola 68000", Interpreter)
                .with_note("preview: games may need changes in later versions"),
            C::lle("Video", "Two HuC6270 + HuC6202 + HuC6260"),
            C::processor("Graphics coprocessor", "Super FX GSU-1", Interpreter),
            C::lle("Audio", "HuC6280 PSG + SPC700/S-DSP"),
            C::lle("I/O", "Four pads, mouse and EEPROM"),
        ])
    }

    /// Starts from the first page, which the button on the console does.
    fn reset(&mut self) {
        let rom = self.hardware().rom.clone();
        self.power_on(rom);
        log(LogCategory::Bus, LogLevel::Info, || {
            "Starling-16: reset".to_string()
        });
    }

    fn step_frame(&mut self) -> Result<Frame, Self::Error> {
        let field = self.hardware().vce.fields();
        while self.hardware().vce.fields() == field {
            let regs = &self.cpu.regs;
            if !regs.stopped && self.breakpoint_manager.stops_at(regs.instruction_address()) {
                break;
            }
            self.step();
        }
        Ok(self.hardware().picture.frame())
    }

    fn supports_save_states(&self) -> bool {
        true
    }

    fn save_state(&self) -> Value {
        let state = SaveState {
            system: STATE_SYSTEM.to_string(),
            version: STATE_VERSION,
            title: compiler::title(&self.hardware().rom),
            cpu: self.cpu.regs.clone(),
            hardware: serde_json::to_value(self.hardware()).unwrap_or_default(),
        };
        serde_json::to_value(state).unwrap_or_default()
    }

    fn load_state(&mut self, state: &Value) -> Result<(), serde_json::Error> {
        let error = <serde_json::Error as serde::de::Error>::custom;
        let state = SaveState::deserialize(state)?;
        if state.system != STATE_SYSTEM || state.version != STATE_VERSION {
            return Err(error("not a state of this emulator"));
        }
        if state.title != compiler::title(&self.hardware().rom) {
            return Err(error("a state of another game"));
        }
        let hardware = Hardware::deserialize(state.hardware)?;
        if !self.hardware_mut().restore(hardware) {
            return Err(error("the state is damaged"));
        }
        self.cpu.regs = state.cpu;
        Ok(())
    }

    fn mount_points(&self) -> Vec<MountPointInfo> {
        vec![
            MountPointInfo {
                id: CARTRIDGE.to_string(),
                name: "Cartridge".to_string(),
                extensions: vec!["s16".to_string()],
                required: false,
                kind: MountKind::Game,
            },
            MountPointInfo {
                id: SAVES.to_string(),
                name: "Saves".to_string(),
                extensions: vec!["sav".to_string(), "srm".to_string()],
                required: false,
                kind: MountKind::Save,
            },
        ]
    }

    fn mount(&mut self, mount_point_id: &str, data: &[u8]) -> Result<(), Self::Error> {
        match mount_point_id {
            CARTRIDGE => {
                let mut error = None;
                let rom = if compiler::is_rom(data) {
                    if data.len() > ROM_SIZE {
                        return Err(StarlingError::TooBig(data.len()));
                    }
                    if data.get(0x108..0x10B) == Some(b"DRM") {
                        let supported = data.get(0x108..0x110).is_some_and(|head| {
                            head[3] == b'1'
                                && u16::from_be_bytes([head[4], head[5]])
                                    & !crate::bus::CAPABILITIES
                                    == 0
                                && head[6..8] == [0, 0]
                        });
                        if !supported {
                            return Err(StarlingError::UnsupportedHardware);
                        }
                    }
                    data.to_vec()
                } else {
                    let text = std::str::from_utf8(data).map_err(|_| StarlingError::NotAGame)?;
                    match compiler::compile(text) {
                        Ok(rom) => rom,
                        Err(found) => {
                            let rom = compiler::error_rom(&found);
                            error = Some(found);
                            rom
                        }
                    }
                };
                self.has_cartridge = true;
                self.error = error;
                self.insert(rom.into());
            }
            SAVES => {
                let eeprom = self.hardware_mut().eeprom.data_mut();
                let part = eeprom.get_mut(..data.len());
                let part = part.ok_or(StarlingError::Saves(data.len()))?;
                part.copy_from_slice(data);
                self.saved = self.hardware().eeprom.data().to_vec();
                self.has_save_file = true;
            }
            other => return Err(StarlingError::InvalidMountPoint(other.to_string())),
        }
        Ok(())
    }

    fn unmount(&mut self, mount_point_id: &str) -> Result<(), Self::Error> {
        match mount_point_id {
            CARTRIDGE => {
                self.has_cartridge = false;
                self.error = None;
                self.insert(start_rom());
            }
            SAVES => self.has_save_file = false,
            other => return Err(StarlingError::InvalidMountPoint(other.to_string())),
        }
        Ok(())
    }

    fn is_mounted(&self, mount_point_id: &str) -> bool {
        match mount_point_id {
            CARTRIDGE => self.has_cartridge,
            SAVES => self.has_save_file,
            _ => false,
        }
    }

    fn save_ram_mount(&self) -> Option<&'static str> {
        self.has_cartridge.then_some(SAVES)
    }

    fn modified_media(&self, mount_point_id: &str) -> Option<Cow<'_, [u8]>> {
        let data = self.hardware().eeprom.data();
        (mount_point_id == SAVES && *data != *self.saved).then_some(Cow::Borrowed(data))
    }

    fn mark_media_saved(&mut self, mount_point_id: &str) {
        if mount_point_id == SAVES {
            self.saved = self.hardware().eeprom.data().to_vec();
        }
    }

    fn debugger(&self) -> Option<&dyn Debugger> {
        Some(self)
    }

    fn get_total_cycles(&self) -> u64 {
        self.hardware().cpu_cycles
    }
}

/// For the frontend
impl StarlingSystem {
    pub const CPU_MHZ: f64 = CPU_HZ / 1e6;
}

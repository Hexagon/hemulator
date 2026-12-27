//! Mega Drive main system implementation

use crate::bus::{Control, Hardware, MainBus, CPU_DIVIDER};
use crate::cartridge::{Cartridge, CartridgeState, Region};
use crate::pad::PadKind;
use crate::vdp;
use emu_core::apu::TimingMode;
use emu_core::cpu_68000::{Cpu68000, Registers};
use emu_core::debug::Debugger;
use emu_core::logging::{log, LogCategory, LogLevel};
use emu_core::options::{parse, MachineOption, OptionError};
use emu_core::types::Frame;
use emu_core::{MountKind, MountPointInfo, System};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::borrow::Cow;
use thiserror::Error;

/// Mount points
const CARTRIDGE: &str = "cartridge";
pub const SAVE_RAM: &str = "saveram";

/// Longest time between two frames: more than two of them for PAL
const FRAME_LIMIT: u64 = vdp::LINE_CLOCKS * 700;

/// Mega Drive emulator errors
#[derive(Debug, Error)]
pub enum MegaDriveError {
    #[error("Invalid mount point")]
    InvalidMountPoint,
    #[error("The cartridge image is too small")]
    InvalidCartridge,
    #[error("The cartridge has no save RAM")]
    NoSaveRam,
}

/// Data for the tile viewer
pub struct TileViewerData {
    /// 64 KB of VRAM
    pub vram: Vec<u8>,
    /// 64 words of CRAM, upper byte first
    pub cram: Vec<u8>,
    /// The colours of CRAM as 0xAARRGGBB
    pub palette: Vec<u32>,
    /// VDP registers
    pub registers: Vec<u8>,
}

/// What a save state consists of
#[derive(Serialize, Deserialize)]
struct SaveState {
    system: String,
    version: u32,
    cpu: Registers,
    z80: Value,
    control: Control,
    hardware: Value,
    cartridge: Option<CartridgeState>,
}

const STATE_VERSION: u32 = 2;

/// Sega Mega Drive / Genesis
pub struct MegaDriveSystem {
    pub(crate) cpu: Cpu68000<MainBus>,
    /// Region that was asked for. Without one the cartridge decides.
    region: Option<Region>,
    pads: [PadKind; 2],
    /// The cartridge has got its save file
    has_save_file: bool,

    pub(crate) instruction_tracer: emu_core::instruction_tracer::InstructionTracer,
    pub(crate) breakpoint_manager: emu_core::breakpoints::BreakpointManager,
}

impl Default for MegaDriveSystem {
    fn default() -> Self {
        Self::new()
    }
}

impl MegaDriveSystem {
    pub fn new() -> Self {
        Self {
            cpu: Cpu68000::new(MainBus::new(Region::default())),
            region: None,
            pads: [PadKind::default(); 2],
            has_save_file: false,
            instruction_tracer: emu_core::instruction_tracer::InstructionTracer::new(),
            breakpoint_manager: emu_core::breakpoints::BreakpointManager::new(),
        }
    }

    pub(crate) fn hardware(&self) -> &Hardware {
        self.cpu.bus.hardware()
    }

    fn hardware_mut(&mut self) -> &mut Hardware {
        self.cpu.bus.hardware_mut()
    }

    /// Insert a cartridge and turn the console on.
    pub fn load_rom(&mut self, data: &[u8]) {
        self.has_save_file = false;
        self.power_on(Some(Cartridge::new(data)));
    }

    /// Begin with a console that has just been turned on.
    fn power_on(&mut self, cartridge: Option<Cartridge>) {
        let region = self
            .region
            .or(cartridge.as_ref().map(Cartridge::region))
            .unwrap_or_default();
        self.cpu.bus = MainBus::new(region);
        self.cpu.regs = Registers::default();
        let pads = self.pads;
        let hardware = self.hardware_mut();
        hardware.cartridge = cartridge;
        hardware.ports[0].kind = pads[0];
        hardware.ports[1].kind = pads[1];
        hardware.ports[2].kind = PadKind::None;
        if hardware.cartridge.is_some() {
            self.cpu.reset();
        }
    }

    // --- Settings ---

    /// Choose the region, or let the cartridge decide. Turns the console off and
    /// on if that changes something.
    pub fn set_region(&mut self, region: Option<Region>) {
        self.region = region;
        let cartridge = &mut self.hardware_mut().cartridge;
        let wanted = region
            .or(cartridge.as_ref().map(Cartridge::region))
            .unwrap_or_default();
        if wanted != self.region() {
            let mut cartridge = self.hardware_mut().cartridge.take();
            if let Some(cartridge) = &mut cartridge {
                cartridge.reset();
            }
            self.power_on(cartridge);
        }
    }

    /// Region of the emulated console
    pub fn region(&self) -> Region {
        self.hardware().region
    }

    fn master_hz(&self) -> f64 {
        match self.timing() {
            TimingMode::Pal => 53_203_424.0,
            _ => 53_693_175.0,
        }
    }

    pub fn timing(&self) -> TimingMode {
        if self.region().is_pal() {
            TimingMode::Pal
        } else {
            TimingMode::Ntsc
        }
    }

    /// Choose the pad on port 0 or 1.
    pub fn set_pad_kind(&mut self, port: usize, kind: PadKind) {
        if let Some(pad) = self.pads.get_mut(port) {
            *pad = kind;
            self.hardware_mut().ports[port].kind = kind;
        }
    }

    /// Pads that can be connected: two more if the cartridge has sockets (J-Cart)
    pub fn pad_count(&self) -> usize {
        match &self.hardware().cartridge {
            Some(cartridge) if cartridge.has_j_cart() => 4,
            _ => 2,
        }
    }

    /// Set the pressed buttons of the pad on port 0 or 1, or of one in the cartridge
    /// (2 or 3), see [`crate::buttons`].
    pub fn set_buttons(&mut self, port: usize, pressed: u16) {
        if let 2 | 3 = port {
            let cartridge = self.hardware_mut().cartridge.as_mut();
            if let Some(pads) = cartridge.and_then(Cartridge::j_cart_mut) {
                pads.buttons[port - 2] = pressed;
            }
        }
        if let Some(port) = self.hardware_mut().ports[..2].get_mut(port) {
            port.buttons = pressed;
        }
    }

    // --- Output ---

    /// Take the audio for `count` samples, left and right in turns.
    pub fn get_audio_samples(&mut self, count: usize) -> Vec<i16> {
        self.hardware_mut().audio.take_samples(count)
    }

    pub fn get_tile_viewer_data(&self) -> TileViewerData {
        let view = self.hardware().vdp.view();
        TileViewerData {
            vram: view.vram,
            palette: view.cram.iter().map(|&word| vdp::color(word)).collect(),
            cram: view
                .cram
                .iter()
                .flat_map(|word| word.to_be_bytes())
                .collect(),
            registers: view.regs.to_vec(),
        }
    }

    /// The cartridge has RAM that a battery keeps.
    pub fn has_save_ram(&self) -> bool {
        let cartridge = &self.hardware().cartridge;
        cartridge.as_ref().is_some_and(Cartridge::has_save_ram)
    }

    /// The cartridge may write to RAM that a battery keeps, even if it does not
    /// say so. It should get its save file before it runs.
    pub fn can_save(&self) -> bool {
        let cartridge = &self.hardware().cartridge;
        cartridge.as_ref().is_some_and(Cartridge::can_save)
    }

    // --- Debugging ---

    emu_core::impl_instruction_tracer_methods!();

    pub fn is_instruction_tracing_enabled(&self) -> bool {
        self.instruction_tracer.is_enabled()
    }

    emu_core::impl_breakpoint_methods!();

    pub fn set_breakpoints_enabled(&mut self, enabled: bool) {
        self.breakpoint_manager.set_enabled(enabled);
    }

    pub fn get_breakpoint_manager(&self) -> &emu_core::breakpoints::BreakpointManager {
        &self.breakpoint_manager
    }

    fn step(&mut self) {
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

impl System for MegaDriveSystem {
    type Error = MegaDriveError;

    fn frame_rate_hz(&self) -> f64 {
        let lines = match self.timing() {
            TimingMode::Pal => 313.0,
            _ => 262.0,
        };
        self.master_hz() / (vdp::LINE_CLOCKS as f64 * lines)
    }

    fn pixel_aspect(&self, frame: &Frame) -> f64 {
        let clocks_per_pixel = if frame.width > 256 { 8.0 } else { 10.0 };
        // Interlaced pictures have the lines of two fields
        let fields = if frame.height > 240 { 2.0 } else { 1.0 };
        let pixel_hz = self.master_hz() / clocks_per_pixel;
        emu_core::pixel_aspect::television(pixel_hz, self.timing()) * fields
    }

    fn emulation_info(&self) -> emu_core::emulation::EmulationInfo {
        use emu_core::emulation::{Component as C, EmulationInfo, Execution::*};
        EmulationInfo::new(vec![
            C::processor("CPU", "Motorola 68000", Interpreter),
            C::processor("Sound CPU", "Zilog Z80", Interpreter),
            C::lle("Video", "VDP 315-5313"),
            C::lle("Audio", "YM2612 + SN76489"),
            C::lle("I/O", "Pads with three and six buttons"),
        ])
    }

    /// The reset button: memory and the VDP keep their contents.
    fn reset(&mut self) {
        if self.hardware().cartridge.is_none() {
            return;
        }
        let bus = &mut self.cpu.bus;
        bus.reset();
        self.cpu.reset();
        log(LogCategory::Bus, LogLevel::Info, || {
            "Mega Drive: reset".to_string()
        });
    }

    fn step_frame(&mut self) -> Result<Frame, Self::Error> {
        if self.hardware().cartridge.is_some() {
            let end = self.cpu.bus.control.clock + FRAME_LIMIT;
            while self.cpu.bus.control.clock < end {
                let regs = &self.cpu.regs;
                if !regs.stopped && self.breakpoint_manager.stops_at(regs.instruction_address()) {
                    break;
                }
                self.step();
                if self.hardware_mut().vdp.take_frame_ready() {
                    break;
                }
            }
            let now = self.cpu.bus.control.clock;
            self.hardware_mut().run_audio(now);
        }
        let (width, height, pixels) = self.hardware().vdp.picture();
        Ok(Frame {
            width: width as u32,
            height: height as u32,
            pixels,
        })
    }

    fn supports_save_states(&self) -> bool {
        true
    }

    fn save_state(&self) -> Value {
        let state = SaveState {
            system: "megadrive".to_string(),
            version: STATE_VERSION,
            cpu: self.cpu.regs.clone(),
            z80: self.cpu.bus.z80.save_state(),
            control: self.cpu.bus.control.clone(),
            hardware: serde_json::to_value(self.hardware()).unwrap_or_default(),
            cartridge: self.hardware().cartridge.as_ref().map(Cartridge::state),
        };
        serde_json::to_value(state).unwrap_or_default()
    }

    fn load_state(&mut self, state: &Value) -> Result<(), serde_json::Error> {
        let state = SaveState::deserialize(state)?;
        if state.system != "megadrive" || state.version != STATE_VERSION {
            return Err(serde::de::Error::custom("not a state of this emulator"));
        }
        let mut hardware = Hardware::deserialize(state.hardware)?;
        let old = self.hardware_mut();
        hardware.cartridge = old.cartridge.take();
        if let (Some(cartridge), Some(state)) = (&mut hardware.cartridge, state.cartridge) {
            cartridge.set_state(state);
        }
        *old = hardware;
        self.cpu.bus.z80.load_state(&state.z80);
        self.cpu.bus.control = state.control;
        self.cpu.regs = state.cpu;
        Ok(())
    }

    fn machine_options(&self) -> Vec<MachineOption> {
        vec![
            MachineOption::new("region", "Region", self.region)
                .automatic_is(self.region())
                .restarts(),
            MachineOption::new("pad1", "First pad", self.pads[0]),
            MachineOption::new("pad2", "Second pad", self.pads[1]),
        ]
    }

    fn set_machine_option(&mut self, id: &str, value: &str) -> Result<(), OptionError> {
        match id {
            "region" => self.set_region(parse(id, value)?),
            "pad1" => self.set_pad_kind(0, parse(id, value)?),
            "pad2" => self.set_pad_kind(1, parse(id, value)?),
            _ => return Err(OptionError::unknown_option(id)),
        }
        Ok(())
    }

    fn mount_points(&self) -> Vec<MountPointInfo> {
        let extensions = |list: &[&str]| list.iter().map(|e| e.to_string()).collect();
        vec![
            MountPointInfo {
                id: CARTRIDGE.to_string(),
                name: "Cartridge".to_string(),
                extensions: extensions(&["md", "gen", "bin", "smd"]),
                required: true,
                kind: MountKind::Game,
            },
            MountPointInfo {
                id: SAVE_RAM.to_string(),
                name: "Save RAM".to_string(),
                extensions: extensions(&["srm", "sav"]),
                required: false,
                kind: MountKind::Save,
            },
        ]
    }

    fn mount(&mut self, mount_point_id: &str, data: &[u8]) -> Result<(), Self::Error> {
        match mount_point_id {
            CARTRIDGE => {
                if data.len() < 8 {
                    return Err(MegaDriveError::InvalidCartridge);
                }
                self.load_rom(data);
                log(LogCategory::Bus, LogLevel::Info, || {
                    format!(
                        "Mega Drive: cartridge of {} bytes, {:?}",
                        data.len(),
                        self.region()
                    )
                });
                Ok(())
            }
            SAVE_RAM => match &mut self.hardware_mut().cartridge {
                Some(cartridge) => {
                    cartridge.load_save(data);
                    self.has_save_file = true;
                    Ok(())
                }
                None => Err(MegaDriveError::NoSaveRam),
            },
            _ => Err(MegaDriveError::InvalidMountPoint),
        }
    }

    fn unmount(&mut self, mount_point_id: &str) -> Result<(), Self::Error> {
        match mount_point_id {
            CARTRIDGE => {
                self.has_save_file = false;
                self.power_on(None);
            }
            SAVE_RAM => self.has_save_file = false,
            _ => return Err(MegaDriveError::InvalidMountPoint),
        }
        Ok(())
    }

    fn is_mounted(&self, mount_point_id: &str) -> bool {
        match mount_point_id {
            CARTRIDGE => self.hardware().cartridge.is_some(),
            SAVE_RAM => self.has_save_file,
            _ => false,
        }
    }

    fn save_ram_mount(&self) -> Option<&'static str> {
        self.can_save().then_some(SAVE_RAM)
    }

    fn modified_media(&self, mount_point_id: &str) -> Option<Cow<'_, [u8]>> {
        let cartridge = self.hardware().cartridge.as_ref()?;
        (mount_point_id == SAVE_RAM)
            .then(|| cartridge.modified_save())
            .flatten()
            .map(Cow::Borrowed)
    }

    fn mark_media_saved(&mut self, mount_point_id: &str) {
        if let (SAVE_RAM, Some(cartridge)) = (mount_point_id, &mut self.hardware_mut().cartridge) {
            cartridge.mark_saved();
        }
    }

    fn debugger(&self) -> Option<&dyn Debugger> {
        Some(self)
    }

    /// Clocks of the 68000 since the console was turned on
    fn get_total_cycles(&self) -> u64 {
        self.cpu.bus.control.clock / CPU_DIVIDER
    }
}

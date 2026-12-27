//! The console as the frontend sees it

use crate::bus::Bus;
use crate::cartridge::{Cartridge, CartridgeState};
use crate::{boot, ppu, Model};
use emu_core::cpu_lr35902::{CpuLr35902, Mode, Registers};
use emu_core::debug::Debugger;
use emu_core::logging::{log, LogCategory, LogLevel};
use emu_core::options::{parse, MachineOption, OptionError};
use emu_core::types::Frame;
use emu_core::{MountKind, MountPointInfo, System};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::borrow::Cow;

/// The clock that all others are divided from
const CLOCK_HZ: f64 = 4_194_304.0;

/// Mount points
const CARTRIDGE: &str = "Cartridge";
pub const SAVE_RAM: &str = "SaveRam";
const BOOT_ROM_DMG: &str = "BootRomDmg";
const BOOT_ROM_CGB: &str = "BootRomCgb";

#[derive(thiserror::Error, Debug)]
pub enum GbError {
    #[error("No cartridge loaded")]
    NoCartridge,
    #[error("Invalid mount point")]
    InvalidMountPoint,
    #[error("The cartridge image is too small")]
    InvalidCartridge,
    #[error("A boot ROM has 256 bytes, or 2304 for the Game Boy Color")]
    InvalidBootRom,
}

/// Data for the tile viewer
#[derive(Clone)]
pub struct TileViewerData {
    /// Both banks of VRAM with 8 KB each
    pub vram_bank0: Vec<u8>,
    pub vram_bank1: Vec<u8>,
    /// 40 objects with four bytes each
    pub oam: Vec<u8>,
    /// Colours of the background: one palette, or eight with colours
    pub bg_palettes: Vec<u32>,
    /// Colours of the objects: two palettes, or eight with colours
    pub obj_palettes: Vec<u32>,
    pub lcdc: u8,
    pub scx: u8,
    pub scy: u8,
    pub wx: u8,
    pub wy: u8,
    pub is_cgb_mode: bool,
}

/// Registers for the debug view
#[derive(Debug, Clone)]
pub struct DebugInfo {
    pub pc: u16,
    pub sp: u16,
    pub af: u16,
    pub bc: u16,
    pub de: u16,
    pub hl: u16,
    pub ime: bool,
    pub halted: bool,
    pub ly: u8,
    pub lcdc: u8,
}

/// What a save state consists of
#[derive(Serialize, Deserialize)]
struct SaveState {
    system: String,
    version: u32,
    cpu: Registers,
    bus: Value,
    cartridge: Option<CartridgeState>,
    #[serde(default)]
    frame_end: Option<u64>,
}

const STATE_VERSION: u32 = 2;

pub struct GbSystem {
    pub(crate) cpu: CpuLr35902<Bus>,
    /// Model that was asked for. Without one the cartridge decides.
    model: Option<Model>,
    boot_rom_dmg: Vec<u8>,
    boot_rom_cgb: Vec<u8>,
    /// The cartridge has got its save file.
    has_save_file: bool,
    audio_mask: [bool; 4],
    /// Time when the current frame ends
    frame_end: u64,

    pub(crate) instruction_tracer: emu_core::instruction_tracer::InstructionTracer,
    pub(crate) breakpoint_manager: emu_core::breakpoints::BreakpointManager,
}

impl Default for GbSystem {
    fn default() -> Self {
        Self::new()
    }
}

impl GbSystem {
    pub fn new() -> Self {
        Self {
            cpu: CpuLr35902::new(Bus::new(Model::Dmg)),
            model: None,
            boot_rom_dmg: Vec::new(),
            boot_rom_cgb: Vec::new(),
            has_save_file: false,
            audio_mask: [true; 4],
            frame_end: 0,
            instruction_tracer: emu_core::instruction_tracer::InstructionTracer::new(),
            breakpoint_manager: emu_core::breakpoints::BreakpointManager::new(),
        }
    }

    fn cartridge(&self) -> Option<&Cartridge> {
        self.cpu.memory.cartridge.as_ref()
    }

    /// Model for this cartridge
    fn wanted_model(&self, cartridge: Option<&Cartridge>) -> Model {
        let is_color = cartridge.is_some_and(|cart| cart.color_flag() & 0x80 != 0);
        self.model
            .unwrap_or(if is_color { Model::Cgb } else { Model::Dmg })
    }

    /// Begin with a console that has just been turned on.
    fn power_on(&mut self, mut cartridge: Option<Cartridge>) {
        if let Some(cartridge) = &mut cartridge {
            cartridge.power_cycle();
        }
        let model = self.wanted_model(cartridge.as_ref());
        let mut bus = Bus::new(model);
        bus.cartridge = cartridge;
        bus.apu.set_mask(self.audio_mask);
        let boot_rom = match model {
            Model::Dmg => &self.boot_rom_dmg,
            Model::Cgb => &self.boot_rom_cgb,
        };
        bus.boot_rom.clone_from(boot_rom);
        bus.is_boot_rom_mapped = !bus.boot_rom.is_empty();
        self.cpu.regs = if bus.is_boot_rom_mapped {
            Registers::default()
        } else {
            boot::start(&mut bus)
        };
        self.cpu.memory = bus;
        self.frame_end = 0;
    }

    // --- Settings ---

    /// Choose the model, or let the cartridge decide. Turns the console off and
    /// on if that changes something.
    pub fn set_model(&mut self, model: Option<Model>) {
        self.model = model;
        if self.wanted_model(self.cartridge()) != self.model() {
            let cartridge = self.cpu.memory.cartridge.take();
            self.power_on(cartridge);
        }
    }

    /// The model that was chosen with [`Self::set_model`]
    pub fn chosen_model(&self) -> Option<Model> {
        self.model
    }

    /// The emulated model
    pub fn model(&self) -> Model {
        self.cpu.memory.model
    }

    /// Set the pressed buttons, see [`crate::buttons`].
    pub fn set_buttons(&mut self, pressed: u8) {
        self.cpu.memory.set_buttons(pressed);
    }

    /// Tilt the console to the right and towards the player, -1 to 1. Only some
    /// cartridges notice it.
    pub fn set_tilt(&mut self, tilt: [f32; 2]) {
        if let Some(cartridge) = &mut self.cpu.memory.cartridge {
            cartridge.tilt = tilt;
        }
    }

    pub fn set_audio_channel_mask(&mut self, mask: [bool; 4]) {
        self.audio_mask = mask;
        self.cpu.memory.apu.set_mask(mask);
    }

    // --- Output ---

    /// Take the audio for `count` samples, left and right in turns.
    pub fn get_audio_samples(&mut self, count: usize) -> Vec<i16> {
        self.cpu.memory.apu.take_samples(count)
    }

    /// Take the bytes that were sent over the serial port.
    pub fn take_serial_output(&mut self) -> Vec<u8> {
        self.cpu.memory.serial.take_output()
    }

    /// The cartridge shook the console during the last frame.
    pub fn has_rumbled(&self) -> bool {
        self.cartridge().is_some_and(Cartridge::has_rumbled)
    }

    /// The cartridge keeps something in a save file. It should get that before it
    /// runs.
    pub fn can_save(&self) -> bool {
        self.cartridge().is_some_and(Cartridge::has_battery)
    }

    // --- Debugging ---

    pub fn debug_info(&self) -> DebugInfo {
        let regs = &self.cpu.regs;
        DebugInfo {
            pc: regs.pc,
            sp: regs.sp,
            af: regs.af(),
            bc: regs.bc(),
            de: regs.de(),
            hl: regs.hl(),
            ime: regs.ime,
            halted: regs.mode == Mode::Halted,
            ly: self.cpu.memory.ppu.ly(),
            lcdc: self.cpu.memory.ppu.lcdc,
        }
    }

    pub fn get_tile_viewer_data(&self) -> TileViewerData {
        let ppu = &self.cpu.memory.ppu;
        let (bg_palettes, obj_palettes) = ppu.palettes();
        TileViewerData {
            vram_bank0: ppu.vram[..0x2000].to_vec(),
            vram_bank1: ppu.vram[0x2000..].to_vec(),
            oam: ppu.oam.to_vec(),
            bg_palettes,
            obj_palettes,
            lcdc: ppu.lcdc,
            scx: ppu.scx,
            scy: ppu.scy,
            wx: ppu.wx,
            wy: ppu.wy,
            is_cgb_mode: ppu.is_color,
        }
    }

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
        let instruction = self.disassemble_instruction(self.cpu.regs.pc as u32);
        emu_core::watched_call!(self.breakpoint_manager, self.cpu.step());
        if let Some(instruction) = instruction {
            let state = self.get_cpu_state();
            self.instruction_tracer.trace(instruction, state);
        }
    }
}

impl System for GbSystem {
    type Error = GbError;

    fn frame_rate_hz(&self) -> f64 {
        CLOCK_HZ / ppu::FRAME_DOTS as f64
    }

    fn emulation_info(&self) -> emu_core::emulation::EmulationInfo {
        use emu_core::emulation::{Component as C, EmulationInfo, Execution::*};
        let boot_rom = match self.model() {
            Model::Dmg => "DMG boot ROM",
            Model::Cgb => "CGB boot ROM",
        };
        EmulationInfo::new(vec![
            C::processor("CPU", "Sharp LR35902", Interpreter),
            C::lle("Video", "PPU").with_note(self.model().name()),
            C::lle("Audio", "APU"),
            C::lle("Cartridge", "Bank controller"),
            if self.cpu.memory.boot_rom.is_empty() {
                C::hle("Boot ROM", boot_rom)
                    .with_note("built-in: sets the state after it, no animation")
            } else {
                C::lle("Boot ROM", boot_rom)
            },
        ])
    }

    /// Turn the console off and on.
    fn reset(&mut self) {
        let cartridge = self.cpu.memory.cartridge.take();
        self.power_on(cartridge);
        log(LogCategory::Bus, LogLevel::Info, || {
            format!("Game Boy: reset, {:?}", self.model())
        });
    }

    fn step_frame(&mut self) -> Result<Frame, Self::Error> {
        if self.cartridge().is_none() {
            return Err(GbError::NoCartridge);
        }
        if let Some(cartridge) = &mut self.cpu.memory.cartridge {
            cartridge.start_frame();
        }
        if self.cpu.memory.clock >= self.frame_end {
            self.frame_end += ppu::FRAME_DOTS;
        }
        while self.cpu.memory.clock < self.frame_end {
            if !self.cpu.regs.is_waiting()
                && self.breakpoint_manager.stops_at(self.cpu.regs.pc as u32)
            {
                break;
            }
            self.step();
        }
        Ok(Frame {
            width: ppu::WIDTH as u32,
            height: ppu::HEIGHT as u32,
            pixels: self.cpu.memory.ppu.picture().to_vec(),
        })
    }

    fn supports_save_states(&self) -> bool {
        true
    }

    fn save_state(&self) -> Value {
        let state = SaveState {
            system: "gb".to_string(),
            version: STATE_VERSION,
            cpu: self.cpu.regs.clone(),
            bus: serde_json::to_value(&self.cpu.memory).unwrap_or_default(),
            cartridge: self.cpu.memory.cartridge_state(),
            frame_end: Some(self.frame_end),
        };
        serde_json::to_value(state).unwrap_or_default()
    }

    fn load_state(&mut self, state: &Value) -> Result<(), serde_json::Error> {
        let error = |text: &str| <serde_json::Error as serde::de::Error>::custom(text);
        let state = SaveState::deserialize(state)?;
        if state.system != "gb" || state.version != STATE_VERSION {
            return Err(error("not a state of this emulator"));
        }
        let mut bus = Bus::deserialize(state.bus)?;
        let old = &mut self.cpu.memory;
        if let (Some(cartridge), Some(state)) = (&mut old.cartridge, state.cartridge) {
            if !cartridge.set_state(state) {
                return Err(error("the state is from a different cartridge"));
            }
        }
        bus.cartridge = old.cartridge.take();
        bus.boot_rom = match bus.model {
            Model::Dmg => self.boot_rom_dmg.clone(),
            Model::Cgb => self.boot_rom_cgb.clone(),
        };
        bus.apu.set_mask(self.audio_mask);
        self.frame_end = state
            .frame_end
            .filter(|end| end.abs_diff(bus.clock) <= ppu::FRAME_DOTS)
            .unwrap_or(bus.clock);
        self.cpu.memory = bus;
        self.cpu.regs = state.cpu;
        Ok(())
    }

    fn machine_options(&self) -> Vec<MachineOption> {
        vec![MachineOption::new("model", "Model", self.chosen_model())
            .automatic_is(self.model())
            .restarts()]
    }

    fn set_machine_option(&mut self, id: &str, value: &str) -> Result<(), OptionError> {
        match id {
            "model" => self.set_model(parse(id, value)?),
            _ => return Err(OptionError::unknown_option(id)),
        }
        Ok(())
    }

    fn mount_points(&self) -> Vec<MountPointInfo> {
        use MountKind::{Firmware, Game, Save};
        let point = |id: &str, name: &str, extensions: &[&str], required, kind| MountPointInfo {
            id: id.to_string(),
            name: name.to_string(),
            extensions: extensions.iter().map(|e| e.to_string()).collect(),
            required,
            kind,
        };
        vec![
            point(CARTRIDGE, "Cartridge Slot", &["gb", "gbc"], true, Game),
            point(SAVE_RAM, "Save RAM", &["sav", "srm"], false, Save),
            point(
                BOOT_ROM_DMG,
                "Boot ROM (Game Boy)",
                &["bin", "rom"],
                false,
                Firmware,
            ),
            point(
                BOOT_ROM_CGB,
                "Boot ROM (Game Boy Color)",
                &["bin", "rom"],
                false,
                Firmware,
            ),
        ]
    }

    fn mount(&mut self, mount_point_id: &str, data: &[u8]) -> Result<(), Self::Error> {
        match mount_point_id {
            CARTRIDGE => {
                let cartridge = Cartridge::new(data).ok_or(GbError::InvalidCartridge)?;
                self.has_save_file = false;
                self.power_on(Some(cartridge));
                log(LogCategory::Bus, LogLevel::Info, || {
                    format!(
                        "Game Boy: cartridge of {} bytes, {:?}",
                        data.len(),
                        self.model()
                    )
                });
            }
            SAVE_RAM => {
                let cartridge = self.cpu.memory.cartridge.as_mut();
                cartridge.ok_or(GbError::NoCartridge)?.load_save(data);
                self.has_save_file = true;
            }
            BOOT_ROM_DMG if data.len() == 0x100 => self.boot_rom_dmg = data.to_vec(),
            BOOT_ROM_CGB if data.len() == 0x900 => self.boot_rom_cgb = data.to_vec(),
            BOOT_ROM_DMG | BOOT_ROM_CGB => return Err(GbError::InvalidBootRom),
            _ => return Err(GbError::InvalidMountPoint),
        }
        // A boot ROM is used from the start.
        if matches!(mount_point_id, BOOT_ROM_DMG | BOOT_ROM_CGB) && self.cartridge().is_some() {
            self.reset();
        }
        Ok(())
    }

    fn unmount(&mut self, mount_point_id: &str) -> Result<(), Self::Error> {
        match mount_point_id {
            CARTRIDGE => {
                self.has_save_file = false;
                self.power_on(None);
            }
            SAVE_RAM => self.has_save_file = false,
            BOOT_ROM_DMG => self.boot_rom_dmg.clear(),
            BOOT_ROM_CGB => self.boot_rom_cgb.clear(),
            _ => return Err(GbError::InvalidMountPoint),
        }
        Ok(())
    }

    fn is_mounted(&self, mount_point_id: &str) -> bool {
        match mount_point_id {
            CARTRIDGE => self.cartridge().is_some(),
            SAVE_RAM => self.has_save_file,
            BOOT_ROM_DMG => !self.boot_rom_dmg.is_empty(),
            BOOT_ROM_CGB => !self.boot_rom_cgb.is_empty(),
            _ => false,
        }
    }

    fn save_ram_mount(&self) -> Option<&'static str> {
        self.can_save().then_some(SAVE_RAM)
    }

    fn modified_media(&self, mount_point_id: &str) -> Option<Cow<'_, [u8]>> {
        let cartridge = self.cartridge()?;
        (mount_point_id == SAVE_RAM)
            .then(|| cartridge.modified_save())
            .flatten()
            .map(Cow::Borrowed)
    }

    fn mark_media_saved(&mut self, mount_point_id: &str) {
        if let (SAVE_RAM, Some(cartridge)) = (mount_point_id, &mut self.cpu.memory.cartridge) {
            cartridge.mark_saved();
        }
    }

    fn debugger(&self) -> Option<&dyn Debugger> {
        Some(self)
    }

    /// Dots since the console was turned on, which are the clocks of the CPU at
    /// normal speed
    fn get_total_cycles(&self) -> u64 {
        self.cpu.memory.clock
    }
}

#[cfg(test)]
mod tests;

//! Sega Saturn
//!
//! Two SH-2 CPUs, the VDP1 for sprites and polygons, the VDP2 for backgrounds,
//! the SCU with DMA and a DSP, a sound block with a 68000 and the SCSP, the SMPC
//! for controllers and resets, and the CD block.
//!
//! See the README for what is and is not emulated, and for the references.

mod backup;
mod bios;
mod bus;
mod cdblock;
mod debugger;
mod scu;
mod scu_dsp;
pub mod smpc;
mod sound;
mod vdp1;
mod vdp2;

use bus::Hardware;
pub use bus::MemoryCartridge;
use emu_core::apu::TimingMode;
use emu_core::breakpoints::BreakpointManager;
use emu_core::cpu_sh2::Sh2;
use emu_core::data_watch::Watched;
use emu_core::debug::Debugger;
use emu_core::emulation::EmulationInfo;
use emu_core::instruction_tracer::InstructionTracer;
use emu_core::logging::{log, LogCategory, LogLevel};
use emu_core::optical::Disc;
use emu_core::options::{parse, MachineOption, OptionError};
use emu_core::types::Frame;
use emu_core::{MountKind, MountPointInfo, System};
use serde::Deserialize;
use serde_json::Value;
use smpc::{Action, Pad, PadKind};
use std::borrow::Cow;
use std::path::Path;
use thiserror::Error;

pub const BIOS: &str = "bios";
pub const DISC: &str = "disc";
pub const SAVE_RAM: &str = "saveram";
pub const CARTRIDGE: &str = "cartridge";

pub(crate) const ROM_SIZE: usize = 0x8_0000;
const SAVE_STATE_VERSION: u64 = 1;

#[derive(Debug, Error)]
pub enum SaturnError {
    #[error("a Saturn BIOS has 512 KB, not {0} bytes")]
    InvalidBios(usize),
    #[error("cannot read the disc: {0}")]
    InvalidDisc(String),
    #[error("no Saturn disc in the drive")]
    NoProgram,
    #[error("backup memory has 32 KB, not {0} bytes")]
    InvalidBackup(usize),
    #[error("unknown mount point")]
    InvalidMountPoint,
    #[error("a ROM cartridge cannot have {0} bytes")]
    InvalidCartridge(usize),
}

pub struct SaturnSystem {
    master: Sh2,
    slave: Sh2,
    hw: Hardware,
    /// There is something to run: a BIOS, or a program from a disc.
    started: bool,
    has_save_file: bool,
    frame: Frame,
    instruction_tracer: InstructionTracer,
    breakpoint_manager: BreakpointManager,
}

impl Default for SaturnSystem {
    fn default() -> Self {
        Self::new()
    }
}

impl SaturnSystem {
    pub fn new() -> Self {
        let now = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0, |time| time.as_secs() as i64);
        Self {
            master: Sh2::new(false),
            slave: Sh2::new(true),
            hw: Hardware::new(now),
            started: false,
            has_save_file: false,
            frame: Frame::new(320, 224),
            instruction_tracer: InstructionTracer::new(),
            breakpoint_manager: BreakpointManager::new(),
        }
    }

    emu_core::impl_instruction_tracer_methods!();
    emu_core::impl_breakpoint_methods!();

    pub fn get_breakpoint_manager(&self) -> &BreakpointManager {
        &self.breakpoint_manager
    }

    /// Program counter of the master CPU
    pub fn debug_pc(&self) -> u32 {
        self.master.pc
    }

    /// Set the clock of the console, in seconds since 1970 in local time.
    pub fn set_clock(&mut self, seconds: i64) {
        self.hw.smpc.set_seconds(seconds);
    }

    fn timing(&self) -> TimingMode {
        if self.hw.vdp2.pal {
            TimingMode::Pal
        } else {
            TimingMode::Ntsc
        }
    }

    /// Take stereo samples at 44100 Hz: two values for each of them.
    pub fn get_audio_samples(&mut self, count: usize) -> Vec<i16> {
        self.hw.sound.take_samples(count)
    }

    /// Number of stereo samples that are ready
    pub fn audio_buffered_frames(&self) -> usize {
        self.hw.sound.available()
    }

    /// Connect a controller to port 0 or 1, or none.
    pub fn set_pad_kind(&mut self, port: usize, kind: Option<PadKind>) {
        if let Some(pad) = self.hw.smpc.pads.get_mut(port) {
            if pad.map(|pad| pad.kind) != kind {
                *pad = kind.map(Pad::new);
            }
        }
    }

    /// The controller in port 0 or 1
    pub fn pad_mut(&mut self, port: usize) -> Option<&mut Pad> {
        self.hw.smpc.pads.get_mut(port)?.as_mut()
    }

    /// Open a disc image (.cue with its files, .chd, .bin, .img or .iso) and
    /// put it in the drive.
    pub fn insert_disc_path(&mut self, path: &Path) -> Result<(), SaturnError> {
        let disc = Disc::open(path).map_err(|error| SaturnError::InvalidDisc(error.to_string()))?;
        self.insert_disc(disc);
        Ok(())
    }

    /// Put a disc in the drive. The console starts if nothing is running.
    pub fn insert_disc(&mut self, disc: Disc) {
        let areas = disc
            .read_data(0)
            .ok()
            .filter(|data| data.starts_with(b"SEGA SEGASATURN"))
            .map(|data| data[0x40..0x50].to_vec());
        self.hw.cd.set_disc(Some(disc));
        if !self.started || !self.hw.has_bios {
            if let Some(areas) = areas {
                self.set_region(&areas);
            }
        }
        if !self.started {
            self.reset();
        }
    }

    /// Become a console for one of the areas of the disc.
    fn set_region(&mut self, areas: &[u8]) {
        let regions = [(b'U', 4), (b'J', 1), (b'T', 2), (b'E', 12), (b'B', 4)];
        let region = regions.iter().find(|(area, _)| areas.contains(area));
        let region = region.map_or(4, |(_, number)| *number);
        self.hw.smpc.region = region;
        self.hw.vdp2.pal = region == 12;
    }

    // --- Running ---

    /// Run up to the end of a slice of a line, or to a breakpoint. Returns false
    /// at a breakpoint.
    fn run_slice(&mut self) -> bool {
        let end = self.hw.slice_end();
        if self.breakpoint_manager.is_armed() || self.instruction_tracer.is_enabled() {
            while self.master.cycles < end {
                if !self.master.sleeping && self.breakpoint_manager.stops_at(self.master.pc) {
                    return false;
                }
                self.step_master(end);
            }
        } else {
            self.master.run(&mut self.hw, end);
        }
        self.finish_slice(end);
        true
    }

    /// Run one instruction of the master CPU.
    fn step_master(&mut self, end: u64) {
        if self.instruction_tracer.is_enabled() && !self.master.sleeping {
            if let Some(instruction) = self.disassemble_instruction(self.master.pc) {
                let state = self.get_cpu_state();
                self.instruction_tracer.trace(instruction, state);
            }
        }
        // One cycle is enough for one instruction. A sleeping CPU goes on to the
        // end if nothing happens.
        let target = if self.master.sleeping {
            end
        } else {
            self.master.cycles + 1
        };
        if self.breakpoint_manager.watches_data() {
            let mut bus = Watched::new(&mut self.hw, &self.breakpoint_manager);
            self.master.run(&mut bus, target);
            if let Some(hit) = bus.into_hit() {
                self.breakpoint_manager.hit_data(hit);
            }
        } else {
            self.master.run(&mut self.hw, target);
        }
    }

    /// The master CPU has reached the end of a slice: the others follow.
    fn finish_slice(&mut self, end: u64) {
        if self.hw.smpc.slave_on() {
            self.slave.run(&mut self.hw, end);
        }
        self.hw.finish_slice();

        let [master, slave] = std::mem::take(&mut self.hw.captures);
        if master {
            self.master.trigger_input_capture();
        }
        if slave {
            self.slave.trigger_input_capture();
        }
        let [master, slave] = self.hw.interrupts();
        if master {
            self.master.check_interrupts();
        }
        if slave {
            self.slave.check_interrupts();
        }
        if let Some(action) = self.hw.action.take() {
            self.act(action);
        }
    }

    /// A command of the SMPC
    fn act(&mut self, action: Action) {
        log(LogCategory::Bus, LogLevel::Debug, || {
            format!("Saturn: SMPC command {action:?}")
        });
        match action {
            Action::SlaveOn => {
                self.slave.cycles = self.master.cycles;
                self.slave.reset(&mut self.hw);
                if !self.hw.has_bios {
                    bios::start_slave(&mut self.hw, &mut self.slave);
                }
            }
            Action::SoundOn => self.hw.sound.set_running(true),
            Action::SoundOff => self.hw.sound.set_running(false),
            Action::ResetSystem => self.reset(),
            Action::ChangeClock(fast) => {
                self.hw.change_clock(fast);
                self.master.trigger_nmi();
            }
            Action::Nmi => self.master.trigger_nmi(),
            Action::SlaveOff | Action::Interrupt => {}
        }
    }

    /// Run one instruction, without looking at breakpoints. Returns true when a
    /// picture was completed.
    pub fn step_instruction(&mut self) -> bool {
        if !self.started {
            return false;
        }
        let end = self.hw.slice_end();
        if self.master.cycles < end {
            self.step_master(end);
        }
        if self.master.cycles >= end {
            self.finish_slice(end);
        }
        std::mem::take(&mut self.hw.picture_done)
    }

    fn update_frame(&mut self) {
        let (width, height) = self.hw.vdp2.size();
        if (self.frame.width, self.frame.height) != (width as u32, height as u32) {
            self.frame = Frame::new(width as u32, height as u32);
        }
        let lines = self.hw.vdp2.picture().chunks(vdp2::MAX_WIDTH);
        for (to, from) in self.frame.pixels.chunks_mut(width).zip(lines) {
            to.copy_from_slice(&from[..width]);
        }
    }

    /// Text about the state of the chips, for debugging
    pub fn debug_summary(&self) -> String {
        format!(
            "slave SH-2: {} pc={:08X}\nSCU: {}\nVDP1: {}\nVDP2: {}\nCD: {}\n68000: {} pc={:06X}\n",
            if self.hw.smpc.slave_on() { "on" } else { "off" },
            self.slave.pc,
            self.hw.scu.describe(),
            self.hw.vdp1.describe(),
            self.hw.vdp2.describe(),
            self.hw.cd.describe(),
            if self.hw.sound.running() { "on" } else { "off" },
            self.hw.sound.cpu.regs.instruction_address(),
        )
    }
}

impl System for SaturnSystem {
    type Error = SaturnError;

    fn reset(&mut self) {
        let time = self.master.cycles;
        self.hw.power_on(time);
        self.master.reset(&mut self.hw);
        self.slave.cycles = time;
        self.started = self.hw.has_bios || bios::boot(&mut self.hw, &mut self.master);
    }

    fn step_frame(&mut self) -> Result<Frame, SaturnError> {
        if !self.started {
            return Err(SaturnError::NoProgram);
        }
        // A reset during the picture can make it longer
        for _ in 0..16 * 700 {
            if !self.run_slice() || std::mem::take(&mut self.hw.picture_done) {
                break;
            }
        }
        self.update_frame();
        Ok(self.frame.clone())
    }

    fn frame_rate_hz(&self) -> f64 {
        self.hw.field_rate()
    }

    fn pixel_aspect(&self, frame: &Frame) -> f64 {
        // Four clock cycles for each of 320 or 352 dots
        let wide = frame.width.is_multiple_of(352);
        let line = if wide { 1820.0 } else { 1708.0 };
        let line_hz = if self.hw.vdp2.pal {
            15_625.0
        } else {
            15_734.26
        };
        let dots = if frame.width >= 640 { 2.0 } else { 1.0 };
        let fields = if frame.height > 288 { 2.0 } else { 1.0 };
        let pixel_hz = line * line_hz / 4.0 * dots;
        emu_core::pixel_aspect::television(pixel_hz, self.timing()) * fields
    }

    fn emulation_info(&self) -> EmulationInfo {
        use emu_core::emulation::{Component as C, Execution::Interpreter};
        EmulationInfo::new(vec![
            C::processor("CPUs", "2x SH-2", Interpreter),
            C::processor("Sound CPU", "68EC000", Interpreter),
            C::processor("DSP", "SCU DSP", Interpreter),
            C::lle("Video", "VDP1 and VDP2").with_note("software renderer"),
            C::lle("Audio", "SCSP"),
            C::hle("CD-ROM", "CD block").with_note("commands, without the SH-1 program"),
            C::hle("Controllers", "SMPC").with_note("commands, without its program"),
            if self.hw.has_bios {
                C::lle("BIOS", "Saturn BIOS").with_note("real ROM")
            } else {
                C::hle("BIOS", "Saturn BIOS").with_note("replacement, starts the disc directly")
            },
        ])
    }

    fn save_state(&self) -> Value {
        let state = || -> Result<Value, serde_json::Error> {
            Ok(serde_json::json!({
                "system": "saturn",
                "version": SAVE_STATE_VERSION,
                "master": serde_json::to_value(&self.master)?,
                "slave": serde_json::to_value(&self.slave)?,
                "hardware": serde_json::to_value(&self.hw)?,
                "real_bios": self.hw.has_bios,
            }))
        };
        state().unwrap_or(Value::Null)
    }

    fn load_state(&mut self, state: &Value) -> Result<(), serde_json::Error> {
        use serde::de::Error;
        let error = |text: &str| Err(serde_json::Error::custom(text));
        if state["system"].as_str() != Some("saturn") {
            return error("not a Saturn save state");
        }
        if state["version"].as_u64() != Some(SAVE_STATE_VERSION) {
            return error("unsupported version of Saturn save state");
        }
        if state["real_bios"].as_bool() != Some(self.hw.has_bios) {
            return error("the save state was made with another kind of BIOS");
        }
        // Decode everything first, so that a bad state changes nothing
        let master = Sh2::deserialize(&state["master"])?;
        let slave = Sh2::deserialize(&state["slave"])?;
        let mut hw = Hardware::deserialize(&state["hardware"])?;
        hw.keep_media(&mut self.hw);
        self.master = master;
        self.slave = slave;
        self.hw = hw;
        self.started = true;
        Ok(())
    }

    fn supports_save_states(&self) -> bool {
        true
    }

    fn machine_options(&self) -> Vec<MachineOption> {
        let cartridge = self.hw.memory_cartridge();
        vec![MachineOption::new("cartridge", "Cartridge", cartridge)
            .restarts()
            .per_game()]
    }

    fn set_machine_option(&mut self, id: &str, value: &str) -> Result<(), OptionError> {
        if id != "cartridge" {
            return Err(OptionError::unknown_option(id));
        }
        let cartridge = parse(id, value)?;
        if cartridge != self.hw.memory_cartridge() {
            self.hw.insert_memory_cartridge(cartridge);
            System::reset(self);
        }
        Ok(())
    }

    fn mount_points(&self) -> Vec<MountPointInfo> {
        use MountKind::{Disc, Firmware, Game, Save};
        let mount = |id: &str, name: &str, extensions: &[&str], required, kind| MountPointInfo {
            id: id.to_string(),
            name: name.to_string(),
            extensions: extensions.iter().map(|e| e.to_string()).collect(),
            required,
            kind,
        };
        vec![
            mount(BIOS, "BIOS (optional)", &["bin", "rom"], false, Firmware),
            mount(
                DISC,
                "Disc Image",
                &["cue", "chd", "bin", "img", "iso"],
                true,
                Disc,
            ),
            mount(
                CARTRIDGE,
                "ROM Cartridge",
                &["bin", "rom", "ic1"],
                false,
                Game,
            ),
            mount(
                SAVE_RAM,
                "Backup Memory",
                &["sav", "srm", "bkr"],
                false,
                Save,
            ),
        ]
    }

    fn mount(&mut self, mount_point_id: &str, data: &[u8]) -> Result<(), SaturnError> {
        match mount_point_id {
            BIOS => {
                if data.len() != ROM_SIZE {
                    return Err(SaturnError::InvalidBios(data.len()));
                }
                self.hw.rom = data.to_vec();
                self.hw.has_bios = true;
                self.reset();
                Ok(())
            }
            DISC => {
                let disc = Disc::from_image(Box::new(data.to_vec()))
                    .map_err(|error| SaturnError::InvalidDisc(error.to_string()))?;
                self.insert_disc(disc);
                Ok(())
            }
            CARTRIDGE => {
                if data.is_empty() || !self.hw.insert_cartridge_rom(data) {
                    return Err(SaturnError::InvalidCartridge(data.len()));
                }
                if self.started {
                    self.reset();
                }
                Ok(())
            }
            SAVE_RAM => {
                // Without data there is no save file yet, and the memory stays
                if !data.is_empty() && !self.hw.backup.load(data) {
                    return Err(SaturnError::InvalidBackup(data.len()));
                }
                self.has_save_file = true;
                Ok(())
            }
            _ => Err(SaturnError::InvalidMountPoint),
        }
    }

    fn unmount(&mut self, mount_point_id: &str) -> Result<(), SaturnError> {
        match mount_point_id {
            BIOS => {
                self.hw.rom = bios::rom();
                self.hw.has_bios = false;
                self.reset();
            }
            DISC => self.hw.cd.set_disc(None),
            CARTRIDGE => {
                self.hw.insert_cartridge_rom(&[]);
            }
            SAVE_RAM => self.has_save_file = false,
            _ => return Err(SaturnError::InvalidMountPoint),
        }
        Ok(())
    }

    fn is_mounted(&self, mount_point_id: &str) -> bool {
        match mount_point_id {
            BIOS => self.hw.has_bios,
            DISC => self.hw.cd.disc().is_some(),
            CARTRIDGE => self.hw.has_cartridge_rom(),
            SAVE_RAM => self.has_save_file,
            _ => false,
        }
    }

    fn save_ram_mount(&self) -> Option<&'static str> {
        Some(SAVE_RAM)
    }

    fn modified_media(&self, mount_point_id: &str) -> Option<Cow<'_, [u8]>> {
        let backup = &self.hw.backup;
        (mount_point_id == SAVE_RAM && backup.modified).then(|| Cow::Borrowed(backup.data()))
    }

    fn mark_media_saved(&mut self, mount_point_id: &str) {
        if mount_point_id == SAVE_RAM {
            self.hw.backup.modified = false;
        }
    }

    /// Clock cycles of the master CPU
    fn get_total_cycles(&self) -> u64 {
        self.master.cycles
    }

    fn debugger(&self) -> Option<&dyn Debugger> {
        Some(self)
    }
}

impl emu_core::renderer::Renderer for SaturnSystem {
    fn get_frame(&self) -> &Frame {
        &self.frame
    }

    fn clear(&mut self, color: u32) {
        self.frame.pixels.fill(color);
    }

    fn reset(&mut self) {
        System::reset(self);
    }

    fn name(&self) -> &str {
        "Saturn"
    }

    fn resize(&mut self, _width: u32, _height: u32) {}
}

#[cfg(test)]
mod tests {
    use super::*;
    use emu_core::debug::Debugger;

    const TEST_DISC: &[u8] = include_bytes!("../../../../test_roms/saturn/test.iso");

    fn with_test_disc() -> SaturnSystem {
        let mut sys = SaturnSystem::new();
        sys.mount(DISC, TEST_DISC).unwrap();
        sys
    }

    fn run(sys: &mut SaturnSystem, frames: usize) -> Frame {
        for _ in 1..frames {
            sys.step_frame().unwrap();
        }
        sys.step_frame().unwrap()
    }

    fn long(sys: &SaturnSystem, addr: u32) -> u32 {
        let data = sys.read_memory(addr, 4).unwrap();
        u32::from_be_bytes(data.try_into().unwrap())
    }

    /// The test disc checks the CPUs, the DMA and DSP of the SCU, the SMPC, the
    /// CD block, the backup RAM and the sound CPU, and draws with both VDPs.
    #[test]
    fn smoke_graphics() {
        let mut sys = with_test_disc();
        let frame = run(&mut sys, 100);
        assert_eq!(long(&sys, 0x0603_0014), 0x600D_CAFE, "not finished");
        assert_eq!(long(&sys, 0x0603_0010), 0x3FF, "a bit for each test");

        assert_eq!((frame.width, frame.height), (320, 224));
        let at = |x: usize, y: usize| frame.pixels[y * 320 + x] & 0xFF_FFFF;
        // First letter on NBG2, sprite, polyline, and a flat polygon of the VDP1
        assert_eq!(at(17, 18), 0xFF_FFFF);
        assert_eq!(at(201, 131), 0xFF_FFFF);
        assert_eq!(at(203, 134), 0xFF_0000);
        assert_eq!(at(110, 175), 0xFF_FF00);
        // Every second dot of the mesh shows NBG1
        assert_ne!(at(270, 180), at(271, 180));
        assert_eq!(at(270, 180), at(271, 181));
        // The window of RBG0 begins at 200, 20
        assert_ne!(at(200, 40), at(199, 40));
    }

    /// The pad moves the last sprite of the test disc.
    #[test]
    fn smoke_controls() {
        let mut sys = with_test_disc();
        let before = run(&mut sys, 100);
        assert!(run(&mut sys, 4).pixels == before.pixels, "nothing moves");
        sys.pad_mut(0).unwrap().buttons = smpc::button::RIGHT;
        run(&mut sys, 8);
        sys.pad_mut(0).unwrap().buttons = 0;
        assert!(run(&mut sys, 4).pixels != before.pixels, "it moved");
    }

    /// The test disc plays 441 Hz on the SCSP.
    #[test]
    fn smoke_sound() {
        let mut sys = with_test_disc();
        run(&mut sys, 100);
        let mut left = Vec::new();
        for _ in 0..30 {
            let count = sys.audio_buffered_frames();
            left.extend(sys.get_audio_samples(count).chunks(2).map(|both| both[0]));
            sys.step_frame().unwrap();
        }
        emu_core::sound_check::assert_tone(&left, 1, 44_100, 441.0);
    }

    #[test]
    fn save_state_continues_exactly() {
        let mut sys = with_test_disc();
        run(&mut sys, 20);
        let state = sys.save_state();
        let expected = run(&mut sys, 30);

        // Into a new console with the same disc
        let text = serde_json::to_string(&state).unwrap();
        let mut other = with_test_disc();
        other
            .load_state(&serde_json::from_str(&text).unwrap())
            .unwrap();
        let frame = run(&mut other, 30);
        assert!(frame.pixels == expected.pixels);
        assert_eq!(other.get_total_cycles(), sys.get_total_cycles());
        assert_eq!(long(&other, 0x0603_0000), long(&sys, 0x0603_0000));
        assert_eq!(long(&other, 0x0603_0010), 0x3FF);
    }

    #[test]
    fn a_state_brings_its_cartridge() {
        let mut sys = with_test_disc();
        sys.set_machine_option("cartridge", "Ram1M").unwrap();
        run(&mut sys, 5);
        let state = sys.save_state();
        let mut other = with_test_disc();
        assert_eq!(other.machine_options()[0].value, "Ram4M");
        other.load_state(&state).unwrap();
        assert_eq!(other.machine_options()[0].value, "Ram1M");
        System::reset(&mut other);
        assert_eq!(other.machine_options()[0].value, "Ram1M");
        assert!(other.set_machine_option("cartridge", "Ram8M").is_err());
    }

    #[test]
    fn sound_goes_on_after_loading_a_state() {
        let listen = |sys: &mut SaturnSystem, _| sys.get_audio_samples(735);
        let mut sys = with_test_disc();
        run(&mut sys, 100);
        // Some samples are left for the next frame
        let count = sys.audio_buffered_frames();
        sys.get_audio_samples(count - 100);
        let mut other = with_test_disc();
        emu_core::state_check::check_save_state(&mut sys, &mut other, 10, listen).unwrap();
    }

    #[test]
    fn backup_ram_is_the_save_file() {
        let mut sys = with_test_disc();
        // The frontend has no file for a new game
        sys.mount(SAVE_RAM, &[]).unwrap();
        assert!(sys.is_mounted(SAVE_RAM));
        run(&mut sys, 100);
        // The test disc writes a save through the BIOS
        let image = sys.modified_media(SAVE_RAM).unwrap().into_owned();
        sys.mark_media_saved(SAVE_RAM);
        assert!(sys.modified_media(SAVE_RAM).is_none());

        let mut other = SaturnSystem::new();
        other.mount(SAVE_RAM, &image).unwrap();
        assert!(other.is_mounted(SAVE_RAM));
        assert!(other.mount(SAVE_RAM, &image[1..]).is_err());
    }

    #[test]
    fn speed_depends_on_the_television() {
        let mut sys = SaturnSystem::new();
        assert!((sys.frame_rate_hz() - 59.83).abs() < 0.01);
        sys.hw.vdp2.pal = true;
        assert!((sys.frame_rate_hz() - 49.92).abs() < 0.01);
    }

    #[test]
    fn nothing_runs_without_a_disc() {
        let mut sys = SaturnSystem::new();
        assert!(matches!(sys.step_frame(), Err(SaturnError::NoProgram)));
        assert!(sys.mount(BIOS, &[0; 100]).is_err());
        assert!(sys.mount(CARTRIDGE, &[]).is_err());
        assert!(sys.mount("floppy", &[]).is_err());
    }

    #[test]
    fn stops_at_breakpoints() {
        use emu_core::breakpoint_check::check_data_breakpoint;
        use emu_core::breakpoints::Breakpoint;

        let new = || {
            let mut sys = with_test_disc();
            sys.set_clock(0); // not the time of the test
            run(&mut sys, 100);
            sys
        };
        let stop = SaturnSystem::breakpoint_manager_mut;
        // In the loop that waits for the vertical blanking
        emu_core::breakpoint_check::check_breakpoint(new, stop, 0x0600_45DA, 3).unwrap();
        // The counter it waits for, also by its address without the cache
        check_data_breakpoint(new, stop, Breakpoint::new_read(0x0603_0000), 3).unwrap();
        check_data_breakpoint(new, stop, Breakpoint::new_write(0x2603_0003), 3).unwrap();
    }
}

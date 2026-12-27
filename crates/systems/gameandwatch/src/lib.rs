//! Emulator for Nintendo Game & Watch and compatible LCD handhelds.
//!
//! The handhelds are built around a Sharp SM5xx microcontroller that runs a
//! mask ROM, scans the keys, drives the LCD segments and beeps through a
//! piezo buzzer. The crate is split the same way:
//!
//! - [`cpu`]: the chip family, without knowledge of any handheld
//! - [`input`]: the key matrix around the chip
//! - [`lcd`] and [`artwork`]: persistence of the glass and its picture
//! - [`games`]: chip, wiring and files of every known game
//! - [`mame`] and [`gw`]: loaders for MAME ROM sets and `.gw` files

pub mod artwork;
pub mod cpu;
mod debugger;
pub mod games;
pub mod gw;
pub mod handheld;
pub mod input;
pub mod lcd;
pub mod mame;

use emu_core::apu::TimingMode;
use emu_core::breakpoints::{BreakpointManager, BreakpointType};
use emu_core::logging::{log, LogCategory, LogLevel};
use emu_core::types::Frame;
use emu_core::{MountKind, MountPointInfo, System};
use serde_json::Value;
use thiserror::Error;

use cpu::{BuzzerSource, Model, Sm5xx};
use emu_core::apu::speaker::Speaker;
use handheld::{Handheld, LoadError};
use input::{buttons, HeldButtons};
use lcd::{Lcd, CLOCKS_PER_UPDATE};

/// Mount point of the game file.
const PROGRAM: &str = "Program";

/// Frame size while no game is loaded.
const EMPTY_SIZE: (u32, u32) = (320, 240);

/// The frontend paces every console without a video standard at this rate.
const FRAME_RATE: TimingMode = TimingMode::Ntsc;

const STATE_VERSION: u64 = 2;

#[derive(Error, Debug)]
pub enum GameAndWatchError {
    #[error(transparent)]
    Load(#[from] LoadError),

    #[error("Unknown mount point: {0}")]
    UnknownMountPoint(String),
}

/// An LCD handheld.
pub struct GameAndWatchSystem {
    cpu: Sm5xx,
    handheld: Option<Handheld>,
    lcd: Lcd,
    speaker: Speaker,
    /// Buttons that are held, see [`buttons`].
    held: u32,
    /// Crystal clocks that are due, with the fraction left from last frame.
    clocks_due: f64,
    /// Clocks since the LCD was updated.
    lcd_clocks: u32,
    breakpoint_manager: BreakpointManager,
}

fn clocks_per_frame() -> f64 {
    f64::from(cpu::CLOCK_HZ) / FRAME_RATE.frame_rate_hz()
}

/// Look at the breakpoints for the data that an instruction has used. Their
/// addresses are those of the memory tab.
fn look_at_breakpoints(cpu: &mut Sm5xx, manager: &mut BreakpointManager) {
    let accesses = [
        (BreakpointType::Read, cpu.cell_read.take()),
        (BreakpointType::Write, cpu.cell_written.take()),
    ];
    for (kind, cell) in accesses {
        let address = cell.map(|cell| debugger::RAM_BASE + cell as u32);
        if let Some(hit) = address.and_then(|a| manager.find_data(kind, a, 1, u32::MAX)) {
            manager.hit_data(hit);
        }
    }
}

impl Default for GameAndWatchSystem {
    fn default() -> Self {
        Self::new()
    }
}

impl GameAndWatchSystem {
    pub fn new() -> Self {
        Self {
            cpu: Sm5xx::new(Model::Sm510, BuzzerSource::Direct, Vec::new(), Vec::new()),
            handheld: None,
            lcd: Lcd::default(),
            speaker: Speaker::default(),
            held: 0,
            clocks_due: 0.0,
            lcd_clocks: 0,
            breakpoint_manager: BreakpointManager::new(),
        }
    }

    emu_core::impl_breakpoint_methods!();

    /// Get the breakpoint manager
    pub fn get_breakpoint_manager(&self) -> &BreakpointManager {
        &self.breakpoint_manager
    }

    /// The chip, for inspection.
    pub fn cpu(&self) -> &Sm5xx {
        &self.cpu
    }

    /// The loaded handheld.
    pub fn handheld(&self) -> Option<&Handheld> {
        self.handheld.as_ref()
    }

    /// Size of the frames from [`System::step_frame`].
    pub fn resolution(&self) -> (u32, u32) {
        self.handheld.as_ref().map_or(EMPTY_SIZE, |handheld| {
            (handheld.artwork.width, handheld.artwork.height)
        })
    }

    /// Set which buttons are held, a combination of [`buttons`].
    pub fn set_buttons(&mut self, held: u32) {
        // The chip restarts when the reset button is pressed
        if held & !self.held & buttons::ACL != 0 {
            self.cpu.acl();
        }
        self.held = held;
    }

    /// Buttons that are held.
    pub fn buttons(&self) -> u32 {
        self.held
    }

    /// Mono samples at 44.1 kHz for the frame that was just emulated.
    pub fn generate_audio_samples(&mut self, count: usize) -> Vec<i16> {
        self.speaker.samples(count)
    }

    /// Internal state as text, for the debug view.
    pub fn debug_info(&self) -> Vec<(String, String)> {
        let mut info = Vec::new();
        if let Some(handheld) = &self.handheld {
            info.push(("Game".to_string(), handheld.title.clone()));
            info.push(("Chip".to_string(), handheld.model.name().to_string()));
        }
        for register in self.cpu.registers() {
            let digits = usize::from(register.bits.div_ceil(4));
            info.push((
                register.name.to_string(),
                format!("${:0digits$X}", register.value),
            ));
        }
        for (name, set) in self.cpu.flags() {
            info.push((name.to_string(), u8::from(set).to_string()));
        }
        info.push(("Clocks".to_string(), self.cpu.cycles().to_string()));
        info
    }

    fn run_frame(&mut self) {
        let Some(handheld) = &self.handheld else {
            return;
        };
        // Some are left when a breakpoint has stopped the frame
        if self.clocks_due < 1.0 {
            self.speaker.start_frame();
            self.clocks_due += clocks_per_frame();
        }
        let pins = HeldButtons {
            matrix: &handheld.matrix,
            held: self.held,
        };
        while self.clocks_due >= 1.0 {
            // The chip stands still while the reset button is down
            let clocks = if self.held & buttons::ACL != 0 {
                1
            } else {
                let is_stopped = !self.cpu.is_halted()
                    && self.breakpoint_manager.stops_at(u32::from(self.cpu.pc()));
                if is_stopped {
                    break;
                }
                let clocks = self.cpu.step(&pins);
                if self.breakpoint_manager.watches_data() {
                    look_at_breakpoints(&mut self.cpu, &mut self.breakpoint_manager);
                }
                clocks
            };
            for _ in 0..clocks {
                self.cpu.tick();
                let on = self.cpu.r_pins() & handheld.piezo.r_mask != 0
                    || self.cpu.s_pins() & handheld.piezo.s_mask != 0;
                self.speaker.push(on, 1);
                self.lcd_clocks += 1;
                if self.lcd_clocks == CLOCKS_PER_UPDATE {
                    self.lcd_clocks = 0;
                    self.lcd.update(&self.cpu.segments(), handheld.response);
                }
            }
            self.clocks_due -= f64::from(clocks);
        }
        if let Some((address, opcode)) = self.cpu.take_undefined() {
            log(LogCategory::CPU, LogLevel::Debug, || {
                format!("Undefined opcode {opcode:02X} at {address:03X}")
            });
        }
    }

    fn render(&self) -> Frame {
        let (width, height) = self.resolution();
        let mut frame = Frame::new(width, height);
        if let Some(handheld) = &self.handheld {
            let visible = self.lcd.visible(handheld.response);
            handheld.artwork.render(&visible, &mut frame.pixels);
        }
        frame
    }

    /// Forget everything but the inserted game.
    fn power_cycle(&mut self) {
        self.cpu.power_cycle();
        self.lcd = Lcd::default();
        self.speaker = Speaker::default();
        self.clocks_due = 0.0;
        self.lcd_clocks = 0;
    }
}

fn check_mount_point(id: &str) -> Result<(), GameAndWatchError> {
    if id == PROGRAM {
        Ok(())
    } else {
        Err(GameAndWatchError::UnknownMountPoint(id.to_string()))
    }
}

impl System for GameAndWatchSystem {
    type Error = GameAndWatchError;

    fn frame_rate_hz(&self) -> f64 {
        FRAME_RATE.frame_rate_hz()
    }

    fn emulation_info(&self) -> emu_core::emulation::EmulationInfo {
        use emu_core::emulation::{Component, EmulationInfo, Execution};
        let (chip, sound) = match &self.handheld {
            Some(handheld) => (
                handheld.model.name(),
                if handheld.model.has_melody_rom() {
                    "Melody generator"
                } else {
                    "Piezo buzzer"
                },
            ),
            None => ("Sharp SM5xx", "Piezo buzzer"),
        };
        EmulationInfo::new(vec![
            Component::processor("CPU", chip, Execution::Interpreter),
            Component::lle("Display", "LCD segments"),
            Component::lle("Audio", sound),
        ])
    }

    fn reset(&mut self) {
        self.power_cycle();
    }

    fn step_frame(&mut self) -> Result<Frame, Self::Error> {
        self.run_frame();
        Ok(self.render())
    }

    fn save_state(&self) -> Value {
        serde_json::json!({
            "version": STATE_VERSION,
            "system": "gameandwatch",
            "cpu": self.cpu,
            "lcd": self.lcd,
            "clocks_due": self.clocks_due,
            "lcd_clocks": self.lcd_clocks,
        })
    }

    fn load_state(&mut self, v: &Value) -> Result<(), serde_json::Error> {
        use serde::de::{Deserialize, Error};

        if v["version"].as_u64() != Some(STATE_VERSION) {
            return Err(Error::custom("the save state is from another version"));
        }
        let cpu = Sm5xx::deserialize(&v["cpu"])?;
        let lcd = Lcd::deserialize(&v["lcd"])?;
        if cpu.model() != self.cpu.model() || !cpu.is_consistent() || !lcd.is_valid() {
            return Err(Error::custom("the save state does not fit this game"));
        }
        self.cpu.restore(cpu);
        self.lcd = lcd;
        self.clocks_due = v["clocks_due"]
            .as_f64()
            .unwrap_or(0.0)
            .clamp(-64.0, clocks_per_frame());
        self.lcd_clocks = v["lcd_clocks"].as_u64().unwrap_or(0) as u32 % CLOCKS_PER_UPDATE;
        self.speaker = Speaker::default();
        Ok(())
    }

    fn supports_save_states(&self) -> bool {
        true
    }

    fn mount_points(&self) -> Vec<MountPointInfo> {
        vec![MountPointInfo {
            id: PROGRAM.to_string(),
            name: "Game".to_string(),
            extensions: ["zip", "gw", "mgw"].map(String::from).to_vec(),
            required: true,
            kind: MountKind::Game,
        }]
    }

    fn mount(&mut self, mount_point_id: &str, data: &[u8]) -> Result<(), Self::Error> {
        check_mount_point(mount_point_id)?;
        let handheld = Handheld::from_bytes(data)?;
        self.cpu = Sm5xx::new(
            handheld.model,
            handheld.buzzer,
            handheld.program.clone(),
            handheld.melody.clone(),
        );
        self.handheld = Some(handheld);
        self.power_cycle();
        Ok(())
    }

    fn unmount(&mut self, mount_point_id: &str) -> Result<(), Self::Error> {
        check_mount_point(mount_point_id)?;
        let held = self.held;
        *self = Self::new();
        self.held = held;
        Ok(())
    }

    fn is_mounted(&self, mount_point_id: &str) -> bool {
        mount_point_id == PROGRAM && self.handheld.is_some()
    }

    fn debugger(&self) -> Option<&dyn emu_core::debug::Debugger> {
        Some(self)
    }

    fn get_total_cycles(&self) -> u64 {
        self.cpu.cycles()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Turns segment 0 on for good and beeps, then reads the keys of S1 into
    /// the RAM at 0x10. The reset address is 0xDC0 and the steps follow the
    /// shift register of the program counter.
    fn program() -> Vec<u8> {
        let mut rom = vec![0; 0x1000];
        let mut offset = 0xDC0;
        let code = [
            0x5F, 0x20, // LBL 20
            0x21, // LAX 1
            0x02, // SBM
            0x10, // EXC 0: display RAM 0x60
            0x5F, 0x10, // LBL 10
            0x00, // NOP, so that the next LAX counts
            0x21, // LAX 1
            0x61, // ATR
            0x63, // WS: select S1
            0x6A, // KTA
            0x10, // EXC 0
        ];
        for byte in code {
            rom[offset] = byte;
            let feedback = if (offset >> 1 ^ offset) & 1 == 0 {
                0x20
            } else {
                0
            };
            offset = (offset & !0x3F) | feedback | (offset >> 1 & 0x1F);
        }
        rom[offset] = 0x80 | 0x3F; // step 3F is outside the sequence
        rom[0xDFF] = 0x80 | 0x3F; // T 3F: loop
        rom
    }

    fn system() -> GameAndWatchSystem {
        let mut system = GameAndWatchSystem::new();
        system
            .mount(PROGRAM, &mame::tests::test_set(&program()))
            .unwrap();
        system
    }

    #[test]
    fn smoke_sound() {
        let mut system = system();
        system.step_frame().unwrap();
        let sound = system.generate_audio_samples(734);
        assert!(sound.iter().any(|s| *s > 1000) && sound.iter().any(|s| *s < -1000));
    }

    #[test]
    fn smoke_controls() {
        // The program reads the buttons once, at its start.
        let row = |pressed| {
            let mut system = system();
            system.set_buttons(pressed);
            for _ in 0..4 {
                system.step_frame().unwrap();
            }
            system.cpu().ram()[0x10]
        };
        assert_eq!(row(0), 0);
        assert_eq!(row(buttons::A), 0b1000, "jump is on S1, K4");
    }

    #[test]
    fn smoke_graphics() {
        let mut system = system();
        let mut frame = system.step_frame().unwrap();
        assert_eq!((frame.width, frame.height), system.resolution());
        for _ in 0..3 {
            frame = system.step_frame().unwrap();
        }
        assert_eq!(frame.pixels[0], 0xFF00_0000, "segment on");
        assert_eq!(frame.pixels[frame.width as usize - 1], 0xFFFF_FFFF);
        assert_eq!(*frame.pixels.last().unwrap(), 0xFFFF_FFFF);
    }

    #[test]
    fn runs_in_real_time() {
        let mut system = system();
        for _ in 0..601 {
            system.step_frame().unwrap();
        }
        let seconds = system.get_total_cycles() as f64 / f64::from(cpu::CLOCK_HZ);
        assert!((seconds - 10.0).abs() < 0.01, "{seconds}");
    }

    #[test]
    fn save_state_round_trip() {
        let mut system = system();
        for _ in 0..5 {
            system.step_frame().unwrap();
        }
        let state = system.save_state();
        let expected = system.step_frame().unwrap().pixels;
        let cycles = system.get_total_cycles();
        system.reset();
        assert_eq!(system.get_total_cycles(), 0);
        system.load_state(&state).unwrap();
        assert!(system.step_frame().unwrap().pixels == expected);
        assert_eq!(system.get_total_cycles(), cycles);
    }

    #[test]
    fn rejects_foreign_states() {
        let mut system = system();
        let good = system.save_state();
        assert!(system.load_state(&serde_json::json!({})).is_err());
        let mut other_chip = good.clone();
        other_chip["cpu"]["model"] = "Sm511".into();
        assert!(system.load_state(&other_chip).is_err());
        let mut short = good.clone();
        short["cpu"]["ram"] = serde_json::json!([1, 2]);
        assert!(system.load_state(&short).is_err());
        assert!(system.load_state(&good).is_ok());
    }

    #[test]
    fn mount_and_unmount() {
        let mut system = system();
        assert!(system.is_mounted(PROGRAM));
        assert!(system.mount(PROGRAM, b"BZh91AY").is_err());
        assert!(system.is_mounted(PROGRAM), "a failed mount changes nothing");
        assert!(system.mount("Disk", &[]).is_err());
        system.unmount(PROGRAM).unwrap();
        assert!(!system.is_mounted(PROGRAM));
        assert_eq!(system.resolution(), EMPTY_SIZE);
        assert!(system.step_frame().is_ok());
    }

    #[test]
    fn script_files_get_a_clear_message() {
        let error = GameAndWatchSystem::new()
            .mount(PROGRAM, b"BZh91AY")
            .unwrap_err()
            .to_string();
        assert!(error.contains("simulation"), "{error}");
    }

    #[test]
    fn reset_button_restarts_the_chip() {
        let mut system = system();
        system.step_frame().unwrap();
        system.set_buttons(buttons::ACL);
        assert_eq!(system.cpu().pc(), 0xDC0);
        system.step_frame().unwrap();
        assert_eq!(system.cpu().pc(), 0xDC0, "held in reset");
        system.set_buttons(0);
        system.step_frame().unwrap();
        assert_ne!(system.cpu().pc(), 0xDC0);
    }

    #[test]
    fn stops_at_breakpoints() {
        use emu_core::breakpoint_check::check_data_breakpoint;
        use emu_core::breakpoints::Breakpoint;

        // The last loop
        let stop = GameAndWatchSystem::breakpoint_manager_mut;
        emu_core::breakpoint_check::check_breakpoint(system, stop, 0xDFF, 5).unwrap();
        // EXC to the display RAM
        check_data_breakpoint(system, stop, Breakpoint::new_read(0x1060), 1).unwrap();
        check_data_breakpoint(system, stop, Breakpoint::new_write(0x1060), 1).unwrap();
    }
}

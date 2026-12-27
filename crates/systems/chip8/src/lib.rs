//! CHIP-8, its successors, and the machines they ran on
//!
//! CHIP-8 is an interpreted language of the 1970s for writing games on
//! microcomputers with a hexadecimal keypad. The interpreters that followed
//! added instructions, but also changed what the old ones do, so a program needs
//! the one it was written for: see [`Chip8Mode`] and [`Quirks`]. Programs carry
//! no information about that. [`detect`] looks them up in a database, or finds
//! out from the instructions they use.
//!
//! - 16 registers V0-VF of 8 bits, where VF also holds flags, and I, an address
//! - 4 KB of memory (64 KB on XO-CHIP); programs start at $200, below is the font
//! - Sprites that flip pixels, and tell whether they hit something
//! - A keypad with 16 keys, a delay timer and a sound timer that run at 60 Hz

mod cpu;
mod debugger;
mod detect;
mod display;
mod sound;
mod variant;

pub use detect::GamepadKeys;
pub use variant::{Chip8Mode, IndexStep, Quirks};

use cpu::KeyWait;
use detect::Profile;
use display::Display;
use emu_core::debug::Debugger;
use emu_core::logging::{log, LogCategory, LogLevel};
use emu_core::{types::Frame, MountKind, MountPointInfo, System};
use serde_json::Value;
use sound::Sound;
use thiserror::Error;

#[derive(Debug, Error)]
pub enum Chip8Error {
    #[error("No program loaded")]
    NoProgram,
    #[error("Invalid mount point: {0}")]
    InvalidMountPoint(String),
    #[error("Program too large (max {max} bytes, got {size} bytes)")]
    ProgramTooLarge { size: usize, max: usize },
    #[error("Programs for the Mega-CHIP are not supported")]
    MegaChip,
}

pub(crate) const PROGRAM_START: usize = 0x200;
const STACK_SIZE: usize = 16;
const LOW_RES: (usize, usize) = (64, 32);
const HIGH_RES: (usize, usize) = (128, 64);
const DIGIT_HEIGHT: usize = 5;
const BIG_DIGIT_HEIGHT: usize = 10;
const BIG_FONT_START: usize = FONT_DATA.len();

/// Hexadecimal digits, 4x5 pixels
const FONT_DATA: [u8; 16 * DIGIT_HEIGHT] = [
    0xF0, 0x90, 0x90, 0x90, 0xF0, // 0
    0x20, 0x60, 0x20, 0x20, 0x70, // 1
    0xF0, 0x10, 0xF0, 0x80, 0xF0, // 2
    0xF0, 0x10, 0xF0, 0x10, 0xF0, // 3
    0x90, 0x90, 0xF0, 0x10, 0x10, // 4
    0xF0, 0x80, 0xF0, 0x10, 0xF0, // 5
    0xF0, 0x80, 0xF0, 0x90, 0xF0, // 6
    0xF0, 0x10, 0x20, 0x40, 0x40, // 7
    0xF0, 0x90, 0xF0, 0x90, 0xF0, // 8
    0xF0, 0x90, 0xF0, 0x10, 0xF0, // 9
    0xF0, 0x90, 0xF0, 0x90, 0x90, // A
    0xE0, 0x90, 0xE0, 0x90, 0xE0, // B
    0xF0, 0x80, 0x80, 0x80, 0xF0, // C
    0xE0, 0x90, 0x90, 0x90, 0xE0, // D
    0xF0, 0x80, 0xF0, 0x80, 0xF0, // E
    0xF0, 0x80, 0xF0, 0x80, 0x80, // F
];

/// Digits for the high resolution, 8x10 pixels. SUPER-CHIP had only 0-9.
const BIG_FONT: [[u8; BIG_DIGIT_HEIGHT]; 16] = [
    [0x3C, 0x7E, 0xE7, 0xC3, 0xC3, 0xC3, 0xC3, 0xE7, 0x7E, 0x3C], // 0
    [0x18, 0x38, 0x58, 0x18, 0x18, 0x18, 0x18, 0x18, 0x18, 0x3C], // 1
    [0x3E, 0x7F, 0xC3, 0x06, 0x0C, 0x18, 0x30, 0x60, 0xFF, 0xFF], // 2
    [0x3C, 0x7E, 0xC3, 0x03, 0x0E, 0x0E, 0x03, 0xC3, 0x7E, 0x3C], // 3
    [0x06, 0x0E, 0x1E, 0x36, 0x66, 0xC6, 0xFF, 0xFF, 0x06, 0x06], // 4
    [0xFF, 0xFF, 0xC0, 0xC0, 0xFC, 0xFE, 0x03, 0xC3, 0x7E, 0x3C], // 5
    [0x3E, 0x7C, 0xC0, 0xC0, 0xFC, 0xFE, 0xC3, 0xC3, 0x7E, 0x3C], // 6
    [0xFF, 0xFF, 0x03, 0x06, 0x0C, 0x18, 0x30, 0x60, 0x60, 0x60], // 7
    [0x3C, 0x7E, 0xC3, 0xC3, 0x7E, 0x7E, 0xC3, 0xC3, 0x7E, 0x3C], // 8
    [0x3C, 0x7E, 0xC3, 0xC3, 0x7F, 0x3F, 0x03, 0x03, 0x3E, 0x7C], // 9
    [0x3C, 0x7E, 0xC3, 0xC3, 0xC3, 0xFF, 0xFF, 0xC3, 0xC3, 0xC3], // A
    [0xFC, 0xFE, 0xC3, 0xC3, 0xFE, 0xFE, 0xC3, 0xC3, 0xFE, 0xFC], // B
    [0x3C, 0x7E, 0xC3, 0xC0, 0xC0, 0xC0, 0xC0, 0xC3, 0x7E, 0x3C], // C
    [0xFC, 0xFE, 0xC7, 0xC3, 0xC3, 0xC3, 0xC3, 0xC7, 0xFE, 0xFC], // D
    [0xFF, 0xFF, 0xC0, 0xC0, 0xFC, 0xFC, 0xC0, 0xC0, 0xFF, 0xFF], // E
    [0xFF, 0xFF, 0xC0, 0xC0, 0xFC, 0xFC, 0xC0, 0xC0, 0xC0, 0xC0], // F
];

/// Colors of the pixels, by the planes they are lit in
const COLORS: [u32; 4] = [0xFF000000, 0xFF00FF00, 0xFFFF0000, 0xFFFFFF00];
const WHITE: u32 = 0xFFFFFFFF;

#[derive(serde::Serialize, serde::Deserialize)]
pub struct Chip8System {
    // The program and how it is run
    #[serde(with = "emu_core::serde_state::blob")]
    program: Vec<u8>,
    mode: Chip8Mode,
    quirks: Quirks,
    /// Instructions per frame
    speed: u32,
    gamepad_keys: GamepadKeys,

    // Registers
    v: [u8; 16],
    i: u16,
    pc: u16,
    sp: u8,
    stack: [u16; STACK_SIZE],
    delay_timer: u8,
    sound_timer: u8,
    /// Registers that FX75 saves. The calculators kept them when a program ended.
    flags: [u8; 16],

    #[serde(with = "emu_core::serde_state::blob")]
    memory: Vec<u8>,
    display: Display,
    /// The planes that instructions change, one bit each
    planes: u8,
    sound: Sound,
    keys: [bool; 16],
    key_wait: Option<KeyWait>,
    /// The program has ended
    halted: bool,
    /// Instructions done in a frame that a breakpoint has stopped
    #[serde(default)]
    done_in_frame: Option<u32>,
    random: u32,

    // What the user chose, not a part of the machine
    #[serde(skip)]
    chosen_mode: Option<Chip8Mode>,
    #[serde(skip)]
    chosen_speed: Option<u32>,

    #[serde(skip)]
    instruction_tracer: emu_core::instruction_tracer::InstructionTracer,
    #[serde(skip)]
    breakpoint_manager: emu_core::breakpoints::BreakpointManager,
}

/// Version 1 (without a number) lacked most of the machine. Version 2 lacked
/// what tells the interpreters apart.
const SAVE_STATE_VERSION: u32 = 3;

impl Default for Chip8System {
    fn default() -> Self {
        Self::new()
    }
}

impl Chip8System {
    /// A machine that finds out by itself which interpreter a program needs
    pub fn new() -> Self {
        Self::with_choice(None, None)
    }

    /// A machine with a certain interpreter
    pub fn new_with_mode(mode: Chip8Mode) -> Self {
        Self::with_choice(Some(mode), None)
    }

    fn with_choice(chosen_mode: Option<Chip8Mode>, chosen_speed: Option<u32>) -> Self {
        let profile = Profile::of_mode(chosen_mode.unwrap_or(Chip8Mode::Chip8));
        let mut system = Self {
            program: Vec::new(),
            mode: profile.mode,
            quirks: profile.quirks,
            speed: chosen_speed.unwrap_or(profile.speed),
            gamepad_keys: profile.keys,
            v: [0; 16],
            i: 0,
            pc: PROGRAM_START as u16,
            sp: 0,
            stack: [0; STACK_SIZE],
            delay_timer: 0,
            sound_timer: 0,
            flags: [0; 16],
            memory: vec![0; profile.mode.memory_size()],
            display: Display::new(profile.mode.display_size()),
            planes: 1,
            sound: Sound::new(),
            keys: [false; 16],
            key_wait: None,
            done_in_frame: None,
            halted: false,
            random: 0x2545_F491,
            chosen_mode,
            chosen_speed,
            instruction_tracer: Default::default(),
            breakpoint_manager: Default::default(),
        };
        system.memory[..FONT_DATA.len()].copy_from_slice(&FONT_DATA);
        let big_font = BIG_FONT.as_flattened();
        system.memory[BIG_FONT_START..][..big_font.len()].copy_from_slice(big_font);
        system.fit_display();
        system
    }

    /// How to run a program, with what the user chose
    fn profile(&self, program: &[u8]) -> Result<Profile, Chip8Error> {
        let detected = Profile::of_program(program);
        let mut profile = match self.chosen_mode {
            // The keys, and the quirks if the choice agrees with the database
            Some(mode) => match detected {
                Some(profile) if profile.mode == mode => profile,
                detected => Profile {
                    keys: detected.map(|profile| profile.keys).unwrap_or_default(),
                    ..Profile::of_mode(mode)
                },
            },
            None => detected.ok_or(Chip8Error::MegaChip)?,
        };
        if let Some(speed) = self.chosen_speed {
            profile.speed = speed;
        }
        Ok(profile)
    }

    /// Start a program from the beginning on a machine that was just turned on
    fn start(&mut self, program: Vec<u8>) -> Result<(), Chip8Error> {
        let profile = self.profile(&program)?;
        let max = profile.mode.memory_size() - PROGRAM_START;
        if program.len() > max {
            let size = program.len();
            return Err(Chip8Error::ProgramTooLarge { size, max });
        }
        log(LogCategory::CPU, LogLevel::Info, || {
            format!("CHIP-8: {} bytes, {profile:?}", program.len())
        });
        let mut machine = Self::with_choice(self.chosen_mode, self.chosen_speed);
        machine.mode = profile.mode;
        machine.quirks = profile.quirks;
        machine.speed = profile.speed;
        machine.gamepad_keys = profile.keys;
        machine.memory.resize(profile.mode.memory_size(), 0);
        machine.memory[PROGRAM_START..][..program.len()].copy_from_slice(&program);
        machine.display = Display::new(profile.mode.display_size());
        machine.fit_display();
        machine.program = program;
        self.replace_machine(machine);
        Ok(())
    }

    /// Take over another machine, but not what belongs to the user
    fn replace_machine(&mut self, mut machine: Self) {
        std::mem::swap(
            &mut machine.instruction_tracer,
            &mut self.instruction_tracer,
        );
        std::mem::swap(
            &mut machine.breakpoint_manager,
            &mut self.breakpoint_manager,
        );
        machine.chosen_mode = self.chosen_mode;
        machine.chosen_speed = self.chosen_speed;
        *self = machine;
    }

    /// Go on with an interpreter that has more instructions
    fn upgrade(&mut self, mode: Chip8Mode) {
        log(LogCategory::CPU, LogLevel::Info, || {
            format!("CHIP-8: the program needs {}", mode.name())
        });
        let profile = Profile::of_mode(mode);
        self.mode = mode;
        self.quirks = profile.quirks;
        self.speed = self.chosen_speed.unwrap_or(profile.speed);
        self.memory.resize(mode.memory_size(), 0);
        if self.display.size() == Chip8Mode::Chip8Hires.display_size() {
            self.display = Display::new(mode.display_size());
        }
        self.fit_display();
    }

    /// SUPER-CHIP 1.1 has one picture for both resolutions.
    fn fit_display(&mut self) {
        if self.mode == Chip8Mode::SuperChip11 && self.display.size() == LOW_RES {
            self.display.double();
        }
    }

    fn is_loaded(&self) -> bool {
        !self.program.is_empty()
    }

    fn is_high_res(&self) -> bool {
        self.display.size() == HIGH_RES && self.display.pixel_size() == 1
    }

    fn set_high_res(&mut self, on: bool) {
        if self.mode == Chip8Mode::SuperChip11 {
            self.display.set_pixel_size(if on { 1 } else { 2 });
        } else {
            self.display = Display::new(if on { HIGH_RES } else { LOW_RES });
        }
    }

    /// The interpreter that runs the program
    pub fn mode(&self) -> Chip8Mode {
        self.mode
    }

    /// Choose the interpreter, or `None` to find out which one a program needs.
    /// The program starts again. If it does not fit, nothing changes.
    pub fn set_mode(&mut self, mode: Option<Chip8Mode>) -> Result<(), Chip8Error> {
        let before = std::mem::replace(&mut self.chosen_mode, mode);
        if self.is_loaded() {
            let result = self.start(self.program.clone());
            if result.is_err() {
                self.chosen_mode = before;
            }
            return result;
        }
        self.replace_machine(Self::with_choice(mode, self.chosen_speed));
        Ok(())
    }

    /// Instructions per frame
    pub fn speed(&self) -> u32 {
        self.speed
    }

    /// Choose the number of instructions per frame, or `None` for what suits the
    /// program
    pub fn set_speed(&mut self, speed: Option<u32>) {
        self.chosen_speed = speed.map(|speed| speed.max(1));
        self.speed = self.chosen_speed.unwrap_or_else(|| {
            let detected = Profile::of_program(&self.program);
            match detected {
                Some(profile) if self.is_loaded() && profile.mode == self.mode => profile.speed,
                _ => self.mode.default_speed(),
            }
        });
    }

    /// The keys that the program uses like a gamepad
    pub fn gamepad_keys(&self) -> GamepadKeys {
        self.gamepad_keys
    }

    /// Set key state (0-15)
    pub fn set_key(&mut self, key: u8, pressed: bool) {
        if let Some(state) = self.keys.get_mut(key as usize) {
            *state = pressed;
        }
    }

    /// Set all keys: bit N is key N
    pub fn set_controller(&mut self, state: u16) {
        self.keys = std::array::from_fn(|key| state & (1 << key) != 0);
    }

    /// Whether a sound was heard during the last frame
    pub fn is_sound_playing(&self) -> bool {
        self.sound.is_on()
    }

    /// The sound of the last frame, at 44.1 kHz
    pub fn get_audio_samples(&mut self, count: usize) -> Vec<i16> {
        self.sound.samples(count)
    }

    fn picture(&self) -> Frame {
        let (width, height) = self.display.size();
        let mut frame = Frame::new(width as u32, height as u32);
        let planes = self.display.plane(0).iter().zip(self.display.plane(1));
        let colors = match self.mode {
            Chip8Mode::XoChip => COLORS,
            _ => [COLORS[0], WHITE, COLORS[0], WHITE],
        };
        for (pixel, (&first, &second)) in frame.pixels.iter_mut().zip(planes) {
            *pixel = colors[first as usize | (second as usize) << 1];
        }
        frame
    }

    /// Get debug information
    pub fn debug_info(&self) -> DebugInfo {
        let (width, height) = self.display.size();
        DebugInfo {
            pc: self.pc,
            i: self.i,
            sp: self.sp,
            v0: self.v[0],
            vf: self.v[0xF],
            delay_timer: self.delay_timer,
            sound_timer: self.sound_timer,
            mode: self.mode.name().to_string(),
            resolution: format!("{width}x{height}"),
        }
    }

    /// Get complete inspector data for GUI debugging tools
    pub fn get_inspector_data(&self) -> InspectorData {
        let (display_width, display_height) = self.display.size();
        InspectorData {
            v_registers: self.v,
            i: self.i,
            pc: self.pc,
            sp: self.sp,
            stack: self.stack,
            delay_timer: self.delay_timer,
            sound_timer: self.sound_timer,
            display_plane0: self.display.plane(0).to_vec(),
            display_plane1: self.display.plane(1).to_vec(),
            display_width,
            display_height,
            mode: self.mode.name().to_string(),
            selected_plane: self.planes,
            high_res: self.is_high_res(),
            waiting_for_key: self.key_wait.is_some(),
            keys: self.keys,
        }
    }

    emu_core::impl_instruction_tracer_methods!();

    /// Check if instruction tracing is enabled
    pub fn is_instruction_tracing_enabled(&self) -> bool {
        self.instruction_tracer.is_enabled()
    }

    emu_core::impl_breakpoint_methods!();

    /// Enable or disable breakpoints
    pub fn set_breakpoints_enabled(&mut self, enabled: bool) {
        self.breakpoint_manager.set_enabled(enabled);
    }

    /// Get the breakpoint manager
    pub fn get_breakpoint_manager(&self) -> &emu_core::breakpoints::BreakpointManager {
        &self.breakpoint_manager
    }
}

#[derive(Debug, Clone)]
pub struct DebugInfo {
    pub pc: u16,
    pub i: u16,
    pub sp: u8,
    pub v0: u8,
    pub vf: u8,
    pub delay_timer: u8,
    pub sound_timer: u8,
    pub mode: String,
    pub resolution: String,
}

#[derive(Debug, Clone)]
pub struct InspectorData {
    pub v_registers: [u8; 16],
    pub i: u16,
    pub pc: u16,
    pub sp: u8,
    pub stack: [u16; 16],
    pub delay_timer: u8,
    pub sound_timer: u8,
    pub display_plane0: Vec<bool>,
    pub display_plane1: Vec<bool>,
    pub display_width: usize,
    pub display_height: usize,
    pub mode: String,
    pub selected_plane: u8,
    pub high_res: bool,
    pub waiting_for_key: bool,
    pub keys: [bool; 16],
}

impl System for Chip8System {
    type Error = Chip8Error;

    fn frame_rate_hz(&self) -> f64 {
        // The timers count at this speed
        60.0
    }

    fn emulation_info(&self) -> emu_core::emulation::EmulationInfo {
        use emu_core::emulation::{Component as C, EmulationInfo, Execution::*};
        EmulationInfo::new(vec![C::processor(
            "CPU",
            "CHIP-8 virtual machine",
            Interpreter,
        )
        .with_note("CHIP-8 is a bytecode VM, there is no hardware to model")])
    }

    fn reset(&mut self) {
        if self.is_loaded() {
            // It was started before, so it can be started again
            if let Err(e) = self.start(self.program.clone()) {
                log(LogCategory::CPU, LogLevel::Error, || format!("CHIP-8: {e}"));
            }
        }
    }

    fn step_frame(&mut self) -> Result<Frame, Self::Error> {
        if !self.is_loaded() {
            return Err(Chip8Error::NoProgram);
        }
        let first = self.done_in_frame.take().unwrap_or_else(|| {
            // Like on a real machine, it matters when something happens
            self.next_random();
            0
        });

        for n in first..self.speed {
            let address = self.pc as u32;
            let is_waiting = self.key_wait.is_some() || self.halted;
            if !is_waiting && self.breakpoint_manager.stops_at(address) {
                self.done_in_frame = Some(n);
                return Ok(self.picture());
            }
            let goes_on = self.execute_instruction();
            if self.instruction_tracer.is_enabled() {
                if let Some(instruction) = self.disassemble_instruction(address) {
                    let cpu_state = self.get_cpu_state();
                    self.instruction_tracer.trace(instruction, cpu_state);
                }
            }
            if !goes_on {
                break;
            }
        }

        self.sound.set_on(self.sound_timer > 0);
        self.delay_timer = self.delay_timer.saturating_sub(1);
        self.sound_timer = self.sound_timer.saturating_sub(1);
        Ok(self.picture())
    }

    fn save_state(&self) -> Value {
        let state = || -> Result<Value, serde_json::Error> {
            Ok(serde_json::json!({
                "system": "chip8",
                "version": SAVE_STATE_VERSION,
                "machine": serde_json::to_value(self)?,
            }))
        };
        state().unwrap_or_default()
    }

    fn load_state(&mut self, v: &Value) -> Result<(), serde_json::Error> {
        use serde::de::{Deserialize, Error};
        if v["system"] != "chip8" || v["version"] != SAVE_STATE_VERSION {
            return Err(serde_json::Error::custom(format!(
                "not a CHIP-8 save state of version {SAVE_STATE_VERSION}"
            )));
        }
        let mut machine = Self::deserialize(&v["machine"])?;
        if machine.memory.len() != machine.mode.memory_size()
            || machine.program.len() > machine.memory.len() - PROGRAM_START
            || machine.sp as usize > STACK_SIZE
            || !machine.display.is_valid()
            || !machine.sound.is_valid()
            || machine.random == 0
        {
            return Err(serde_json::Error::custom("the save state is damaged"));
        }
        // Older versions had a small picture for SUPER-CHIP 1.1
        machine.fit_display();
        self.replace_machine(machine);
        Ok(())
    }

    fn supports_save_states(&self) -> bool {
        true
    }

    fn mount_points(&self) -> Vec<MountPointInfo> {
        vec![MountPointInfo {
            id: "Program".to_string(),
            name: "CHIP-8 Program".to_string(),
            extensions: vec!["ch8".to_string(), "c8".to_string()],
            required: true,
            kind: MountKind::Game,
        }]
    }

    fn mount(&mut self, mount_point_id: &str, data: &[u8]) -> Result<(), Self::Error> {
        if mount_point_id != "Program" {
            return Err(Chip8Error::InvalidMountPoint(mount_point_id.to_string()));
        }
        self.start(data.to_vec())
    }

    fn unmount(&mut self, mount_point_id: &str) -> Result<(), Self::Error> {
        if mount_point_id != "Program" {
            return Err(Chip8Error::InvalidMountPoint(mount_point_id.to_string()));
        }
        self.replace_machine(Self::with_choice(self.chosen_mode, self.chosen_speed));
        Ok(())
    }

    fn is_mounted(&self, mount_point_id: &str) -> bool {
        mount_point_id == "Program" && self.is_loaded()
    }

    fn debugger(&self) -> Option<&dyn emu_core::debug::Debugger> {
        Some(self)
    }
}

#[cfg(test)]
mod tests;

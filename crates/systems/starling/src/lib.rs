//! Starling-16: a made-up 16-bit console. It never existed, so there is no
//! chip to copy: its games are programs in a small language in the style of
//! Lua, kept in text files (`.s16`, see [`cart`]). The console runs the
//! program's main code once, its `init()` if it has one, then `update()` and
//! `draw()` every frame, 60 times a second.
//!
//! - Picture: 256x224 pixels, 256 colors, 255 sprites of 16x16, a map of
//!   128x64 cells and a font (see [`video`])
//! - Sound: four voices with six waves, sound effects and tunes (see
//!   [`audio`])
//! - Buttons: a pad with up, down, left, right, A, B, X, Y, L, R, Start and
//!   Select
//!
//! Without a cartridge the console starts a menu of the games built into it.
//! Holding Start and Select in a built-in game goes back to the menu.

pub mod api;
pub mod audio;
pub mod cart;
pub mod machine;
pub mod script;
pub mod video;

use emu_core::breakpoints::BreakpointManager;
use emu_core::emulation::{Component, EmulationInfo, Execution};
use emu_core::types::Frame;
use emu_core::{MountKind, MountPointInfo, System};
use machine::{button_bit, Machine, Request};
use script::vm::Vm;
use serde_json::Value as Json;

pub const CARTRIDGE: &str = "Cartridge";
pub const WIDTH: u32 = video::WIDTH as u32;
pub const HEIGHT: u32 = video::HEIGHT as u32;
/// Statements a game may run in one frame before it counts as stuck
const STEP_LIMIT: u64 = 3_000_000;

/// The games built into the console: title and program
pub const GAMES: [(&str, &str); 3] = [
    ("Star Blaster", include_str!("games/blaster.s16")),
    ("Brick Bounce", include_str!("games/bricks.s16")),
    ("Pip's Big Jump", include_str!("games/jump.s16")),
];
const MENU: &str = include_str!("games/menu.s16");

#[derive(Debug, thiserror::Error)]
pub enum StarlingError {
    #[error("unknown mount point: {0}")]
    InvalidMountPoint(String),
    #[error("a Starling-16 cartridge is a text file, and this is not one")]
    NotText,
}

#[derive(Debug, Clone, Copy, PartialEq)]
enum Program {
    Menu,
    BuiltIn(usize),
    Cartridge,
}

pub struct StarlingSystem {
    cartridge: Option<String>,
    program: Program,
    vm: Option<Vm>,
    /// What stopped the game, shown until Start is pressed
    error: Option<String>,
    buttons: u16,
    previous: u16,
    frames: u64,
    /// Always empty. The frontend wants one of every system, but there is no
    /// machine code here.
    pub breakpoints: BreakpointManager,
}

impl Default for StarlingSystem {
    fn default() -> Self {
        Self::new()
    }
}

impl StarlingSystem {
    pub fn new() -> Self {
        let mut sys = Self {
            cartridge: None,
            program: Program::Menu,
            vm: None,
            error: None,
            buttons: 0,
            previous: 0,
            frames: 0,
            breakpoints: BreakpointManager::new(),
        };
        sys.start(Program::Menu);
        sys
    }

    /// Buttons held, a bit each in the order of [`machine::BUTTONS`]: up,
    /// down, left, right, A, B, X, Y, L, R, Start, Select
    pub fn set_buttons(&mut self, buttons: u16) {
        self.buttons = buttons;
    }

    /// The error that stopped the game, if one did
    pub fn error(&self) -> Option<&str> {
        self.error.as_deref()
    }

    pub fn generate_audio_samples(&mut self, count: usize) -> Vec<i16> {
        match &mut self.vm {
            Some(vm) if self.error.is_none() => vm.machine.audio.samples(count),
            _ => vec![0; count],
        }
    }

    fn source(&self, program: Program) -> &str {
        match program {
            Program::Menu => MENU,
            Program::BuiltIn(i) => GAMES[i].1,
            Program::Cartridge => self.cartridge.as_deref().unwrap_or(MENU),
        }
    }

    /// Start a program from the beginning
    fn start(&mut self, program: Program) {
        self.program = program;
        self.error = None;
        let seed = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_nanos() as u64)
            .unwrap_or(1)
            ^ self.frames.wrapping_mul(0x9E37_79B9_7F4A_7C15);
        let mut machine = Machine::new(seed);
        machine.games = GAMES.iter().map(|(t, _)| t.to_string()).collect();
        let result = cart::parse(self.source(program)).map_err(|e| e.to_string());
        let cartridge = match result {
            Ok(c) => c,
            Err(e) => {
                self.vm = Some(Vm::new(machine));
                self.error = Some(e);
                return;
            }
        };
        for (n, pixels) in &cartridge.sprites {
            machine.video.sprites[*n] = *pixels;
        }
        for &(n, rgb) in &cartridge.palette {
            machine.video.palette[n] = rgb;
        }
        let mut vm = Vm::new(machine);
        api::register(&mut vm);
        vm.step_limit = STEP_LIMIT;
        let result = script::compile(&cartridge.code)
            .and_then(|main| vm.run_main(main))
            .and_then(|()| {
                vm.steps = 0;
                vm.call_global("init", Vec::new())
            });
        if let Err(e) = result {
            self.error = Some(e.to_string());
        }
        self.vm = Some(vm);
    }

    fn run_frame(&mut self) {
        let pressed = self.buttons & !self.previous;
        self.previous = self.buttons;
        self.frames += 1;
        if self.error.is_some() {
            if pressed & button_bit("start").unwrap() != 0 {
                self.start(self.program);
            }
            return;
        }
        let Some(vm) = &mut self.vm else {
            return;
        };
        vm.machine.previous = vm.machine.buttons;
        vm.machine.buttons = self.buttons;
        let both = button_bit("start").unwrap() | button_bit("select").unwrap();
        if matches!(self.program, Program::BuiltIn(_))
            && self.buttons & both == both
            && pressed & both != 0
        {
            vm.machine.request = Some(Request::Menu);
        }
        vm.steps = 0;
        let result = vm
            .call_global("update", Vec::new())
            .and_then(|_| vm.call_global("draw", Vec::new()));
        vm.machine.frame += 1;
        vm.machine.audio.frame();
        if let Err(e) = result {
            vm.machine.audio.stop(None);
            self.error = Some(e.to_string());
            return;
        }
        match vm.machine.request.take() {
            Some(Request::Play(i)) => self.start(Program::BuiltIn(i)),
            Some(Request::Menu) => self.start(Program::Menu),
            None => {}
        }
    }

    fn picture(&self) -> Vec<u32> {
        if let Some(error) = &self.error {
            return error_screen(error).picture();
        }
        match &self.vm {
            Some(vm) => vm.machine.video.picture(),
            None => vec![0xFF00_0000; video::WIDTH * video::HEIGHT],
        }
    }
}

/// The screen shown when a game stops with an error
fn error_screen(error: &str) -> video::Video {
    let mut v = video::Video::new();
    v.cls(1);
    v.rectfill(0, 0, video::WIDTH as i32, 20, 8);
    v.print("OOPS! THE GAME STOPPED", 8, 6, 7, 1);
    let mut y = 32;
    for paragraph in error.split('\n') {
        let mut line = String::new();
        for word in paragraph.split(' ') {
            if !line.is_empty() && line.chars().count() + word.chars().count() + 1 > 40 {
                v.print(&line, 8, y, 10, 1);
                y += video::LINE_HEIGHT;
                line.clear();
            }
            if !line.is_empty() {
                line.push(' ');
            }
            line.push_str(word);
        }
        v.print(&line, 8, y, 10, 1);
        y += video::LINE_HEIGHT;
    }
    v.print(
        "Press START to try again",
        8,
        video::HEIGHT as i32 - 18,
        6,
        1,
    );
    v
}

impl System for StarlingSystem {
    type Error = StarlingError;

    fn reset(&mut self) {
        let program = if self.cartridge.is_some() {
            Program::Cartridge
        } else {
            Program::Menu
        };
        self.start(program);
    }

    fn step_frame(&mut self) -> Result<Frame, Self::Error> {
        self.run_frame();
        Ok(Frame {
            width: WIDTH,
            height: HEIGHT,
            pixels: self.picture(),
        })
    }

    fn frame_rate_hz(&self) -> f64 {
        60.0
    }

    fn save_state(&self) -> Json {
        Json::Null
    }

    fn load_state(&mut self, _v: &Json) -> Result<(), serde_json::Error> {
        Ok(())
    }

    fn supports_save_states(&self) -> bool {
        false
    }

    fn mount_points(&self) -> Vec<MountPointInfo> {
        vec![MountPointInfo {
            id: CARTRIDGE.to_string(),
            name: "Cartridge".to_string(),
            extensions: vec!["s16".to_string()],
            required: false,
            kind: MountKind::Game,
        }]
    }

    fn mount(&mut self, mount_point_id: &str, data: &[u8]) -> Result<(), Self::Error> {
        if mount_point_id != CARTRIDGE {
            return Err(StarlingError::InvalidMountPoint(mount_point_id.to_string()));
        }
        let text = std::str::from_utf8(data).map_err(|_| StarlingError::NotText)?;
        self.cartridge = Some(text.trim_start_matches('\u{feff}').to_string());
        self.start(Program::Cartridge);
        Ok(())
    }

    fn unmount(&mut self, mount_point_id: &str) -> Result<(), Self::Error> {
        if mount_point_id != CARTRIDGE {
            return Err(StarlingError::InvalidMountPoint(mount_point_id.to_string()));
        }
        self.cartridge = None;
        self.start(Program::Menu);
        Ok(())
    }

    fn is_mounted(&self, mount_point_id: &str) -> bool {
        mount_point_id == CARTRIDGE && self.cartridge.is_some()
    }

    fn get_total_cycles(&self) -> u64 {
        self.frames
    }

    fn emulation_info(&self) -> EmulationInfo {
        EmulationInfo::new(vec![
            Component::processor("CPU", "Starling script interpreter", Execution::Interpreter)
                .with_note("games are programs in a Lua-like language"),
            Component::lle("Video", "256x224, 256 colors, 16x16 sprites, map"),
            Component::lle(
                "Audio",
                "4 voices: square, pulse, triangle, saw, sine, noise",
            ),
        ])
    }
}

#[cfg(test)]
mod tests;

//! ColecoVision memory bus implementation
//!
//! Memory map:
//! - 0x0000-0x1FFF: BIOS ROM (8KB)
//! - 0x2000-0x5FFF: Expansion port (open bus)
//! - 0x6000-0x7FFF: RAM (1KB, mirrored 8 times)
//! - 0x0000-0x7FFF: RAM of the Super Game Module, when a program turns it on
//! - 0x8000-0xFFFF: Cartridge ROM (32KB; larger ROMs use the MegaCart mapper)
//!
//! I/O ports are decoded on A7-A5 only (A0/A1 select within a range):
//! - 0x50-0x53, 0x7F: Super Game Module
//! - 0x80-0x9F (write): select keypad mode for both controllers
//! - 0xA0-0xBF: TMS9918A VDP (even = data, odd = control/status)
//! - 0xC0-0xDF (write): select joystick mode for both controllers
//! - 0xE0-0xFF (write): SN76489 PSG
//! - 0xE0-0xFF (read): controller 1 (A1=0, e.g. 0xFC) / controller 2 (A1=1, e.g. 0xFF)

use crate::psg::ColecoVisionPsg;
use crate::spinner::{ControllerKind, Spinner};
use crate::super_game_module::SuperGameModule;
use emu_core::cpu_z80::MemoryZ80;
use emu_core::logging::{log, LogCategory, LogLevel};
use emu_core::tms9918a::Tms9918a;
use serde::Deserialize;

/// Keypad key codes as seen on the controller data lines (active low, bits 0-3),
/// indexed by key: 0-9, then `*` (10) and `#` (11).
const KEYPAD_CODES: [u8; 12] = [
    0x0A, // 0
    0x0D, // 1
    0x07, // 2
    0x0C, // 3
    0x02, // 4
    0x03, // 5
    0x0E, // 6
    0x05, // 7
    0x01, // 8
    0x0B, // 9
    0x09, // *
    0x06, // #
];

/// Bit positions of the GUI controller byte passed to [`ColecoVisionMemory::set_controller`]
pub mod buttons {
    /// Left fire button
    pub const FIRE_LEFT: u8 = 0x01;
    /// Right fire button
    pub const FIRE_RIGHT: u8 = 0x02;
    /// Joystick up
    pub const UP: u8 = 0x10;
    /// Joystick down
    pub const DOWN: u8 = 0x20;
    /// Joystick left
    pub const LEFT: u8 = 0x40;
    /// Joystick right
    pub const RIGHT: u8 = 0x80;
}

/// One hand controller: joystick, two fire buttons and a 12-key keypad
#[derive(Clone, Copy, Default)]
struct Controller {
    /// Pressed buttons (see [`buttons`]), active high
    buttons: u8,
    /// Pressed keypad keys, bit n = key n (0-9, 10 = `*`, 11 = `#`), active high
    keypad: u16,
}

impl Controller {
    /// Value read from the controller port in the selected mode (active low)
    fn read(&self, keypad_mode: bool) -> u8 {
        let mut value = 0xFF;
        if keypad_mode {
            // Each key pulls its own combination of lines low; several keys wire-AND
            let mut code = 0x0F;
            for (key, &key_code) in KEYPAD_CODES.iter().enumerate() {
                if self.keypad & (1 << key) != 0 {
                    code &= key_code;
                }
            }
            value = (value & 0xF0) | code;
            if self.buttons & buttons::FIRE_RIGHT != 0 {
                value &= !0x40;
            }
        } else {
            if self.buttons & buttons::UP != 0 {
                value &= !0x01;
            }
            if self.buttons & buttons::RIGHT != 0 {
                value &= !0x02;
            }
            if self.buttons & buttons::DOWN != 0 {
                value &= !0x04;
            }
            if self.buttons & buttons::LEFT != 0 {
                value &= !0x08;
            }
            if self.buttons & buttons::FIRE_LEFT != 0 {
                value &= !0x40;
            }
        }
        value
    }
}

/// ColecoVision memory bus
pub struct ColecoVisionMemory {
    // BIOS ROM (8KB)
    pub(crate) bios: Vec<u8>,

    // RAM (1KB)
    ram: [u8; 0x400],

    // Cartridge ROM
    pub(crate) rom: Vec<u8>,

    /// MegaCart: selected 16KB bank at 0xC000-0xFFFF (only for ROMs > 32KB).
    /// Any access of the CPU to 0xFFC0-0xFFFF chooses it.
    mega_bank: usize,

    /// In the expansion port
    pub(crate) module: SuperGameModule,

    // Shared components
    pub(crate) vdp: Tms9918a,
    pub(crate) psg: ColecoVisionPsg,

    // Controllers
    controllers: [Controller; 2],
    pub(crate) controller_kind: ControllerKind,
    spinners: [Spinner; 2],
    /// Controller mode: true = keypad/right fire, false = joystick/left fire
    keypad_mode: bool,
    /// Cycles that the sound chip has held the CPU
    wait_states: u32,
}

impl ColecoVisionMemory {
    /// Create a new ColecoVision memory bus
    pub fn new(bios: Vec<u8>, rom: Vec<u8>, vdp: Tms9918a, psg: ColecoVisionPsg) -> Self {
        Self {
            bios,
            ram: [0; 0x400],
            rom,
            mega_bank: 0,
            module: SuperGameModule::default(),
            vdp,
            psg,
            controllers: [Controller::default(); 2],
            controller_kind: ControllerKind::default(),
            spinners: [Spinner::default(); 2],
            keypad_mode: false,
            wait_states: 0,
        }
    }

    /// Set joystick/fire button state for a controller (0 or 1), see [`buttons`]
    pub fn set_controller(&mut self, index: usize, state: u8) {
        if let Some(c) = self.controllers.get_mut(index) {
            c.buttons = state;
        }
    }

    /// Turn the wheel of the first port, or the ball, and press the fire buttons of
    /// the first controller as well.
    pub fn turn(&mut self, [x, y]: [f32; 2], [left, right]: [bool; 2]) {
        match self.controller_kind {
            ControllerKind::HandController => return,
            ControllerKind::SteeringWheel => self.spinners[0].turn(x),
            ControllerKind::RollerController => {
                self.spinners[0].turn(x);
                self.spinners[1].turn(y);
            }
        }
        let fire =
            if left { buttons::FIRE_LEFT } else { 0 } | if right { buttons::FIRE_RIGHT } else { 0 };
        self.controllers[0].buttons |= fire;
    }

    /// Run the wheels along with the CPU. Returns whether they interrupt it.
    pub fn run_spinners(&mut self, cycles: u32) -> bool {
        if self.controller_kind == ControllerKind::HandController {
            return false;
        }
        self.spinners.iter_mut().fold(false, |interrupts, spinner| {
            spinner.run(cycles);
            interrupts | spinner.interrupts()
        })
    }

    /// Set pressed keypad keys for a controller (0 or 1): bit n = key n (0-9, 10 = `*`, 11 = `#`)
    pub fn set_keypad(&mut self, index: usize, keys: u16) {
        if let Some(c) = self.controllers.get_mut(index) {
            c.keypad = keys;
        }
    }

    /// True if the cartridge uses the MegaCart bank-switching scheme
    fn is_megacart(&self) -> bool {
        self.rom.len() > 0x8000
    }

    /// Number of 16KB banks in the cartridge
    fn bank_count(&self) -> usize {
        self.rom.len().div_ceil(0x4000).max(1)
    }

    /// The CPU has accessed `addr`.
    fn select_bank(&mut self, addr: u16) {
        if addr >= 0xFFC0 && self.is_megacart() {
            let banks = self.bank_count();
            // Power-of-two sized ROMs
            let mask = banks.next_power_of_two() - 1;
            self.mega_bank = (addr as usize & 0x3F & mask) % banks;
        }
    }

    fn read_cartridge(&self, addr: u16) -> u8 {
        let offset = if self.is_megacart() {
            let banks = self.bank_count();
            if addr < 0xC000 {
                // Fixed: last 16KB bank
                (banks - 1) * 0x4000 + (addr as usize - 0x8000)
            } else {
                self.mega_bank * 0x4000 + (addr as usize - 0xC000)
            }
        } else {
            addr as usize - 0x8000
        };
        self.rom.get(offset).copied().unwrap_or(0xFF)
    }

    /// Get memory state for save state
    pub fn get_state(&self) -> serde_json::Value {
        serde_json::json!({
            "ram": self.ram.to_vec(),
            "keypad_mode": self.keypad_mode,
            "mega_bank": self.mega_bank,
            "module": self.module,
        })
    }

    /// Set memory state from save state
    pub fn set_state(&mut self, state: &serde_json::Value) -> Result<(), serde_json::Error> {
        if let Some(ram) = state.get("ram").and_then(|v| v.as_array()) {
            for (i, val) in ram.iter().enumerate() {
                if i >= self.ram.len() {
                    break;
                }
                if let Some(byte) = val.as_u64() {
                    self.ram[i] = byte as u8;
                }
            }
        }
        if let Some(mode) = state.get("keypad_mode").and_then(|v| v.as_bool()) {
            self.keypad_mode = mode;
        }
        if let Some(bank) = state.get("mega_bank").and_then(|v| v.as_u64()) {
            self.mega_bank = bank as usize;
        }
        // Not in states of version 0.0.47 and older
        let module = Option::<SuperGameModule>::deserialize(&state["module"])?;
        self.module = module.filter(SuperGameModule::is_valid).unwrap_or_default();

        Ok(())
    }
}

impl ColecoVisionMemory {
    /// What the CPU would read at an address
    pub fn peek(&self, addr: u16) -> u8 {
        if let Some(value) = self.module.read(addr) {
            return value;
        }
        match addr {
            0x0000..=0x1FFF => self.bios.get(addr as usize).copied().unwrap_or(0xFF),
            0x6000..=0x7FFF => self.ram[(addr & 0x3FF) as usize],
            0x8000..=0xFFFF => self.read_cartridge(addr),
            // Expansion port: open bus
            _ => 0xFF,
        }
    }

    fn write_psg(&mut self, value: u8) {
        let psg = &mut self.psg;
        psg.write(value);
        self.wait_states += psg.clocks_to_ready();
    }
}

impl MemoryZ80 for ColecoVisionMemory {
    fn read(&mut self, addr: u16) -> u8 {
        self.select_bank(addr);
        self.peek(addr)
    }

    fn write(&mut self, addr: u16, value: u8) {
        if self.module.write(addr, value) {
            return;
        }
        match addr {
            0x6000..=0x7FFF => self.ram[(addr & 0x3FF) as usize] = value,
            _ => self.select_bank(addr),
        }
    }

    fn io_read(&mut self, port: u16) -> u8 {
        // Only the lower address lines are connected
        let port = port as u8;
        match port & 0xE0 {
            0xA0 => {
                if port & 1 == 0 {
                    self.vdp.read_data()
                } else {
                    self.vdp.read_status()
                }
            }
            0xE0 => {
                let index = ((port >> 1) & 1) as usize;
                let lines = self.controllers[index].read(self.keypad_mode);
                if self.keypad_mode || self.controller_kind == ControllerKind::HandController {
                    lines
                } else {
                    self.spinners[index].apply(lines)
                }
            }
            _ if port == 0x52 => self.module.io_read(port).unwrap_or(0xFF),
            _ => {
                log(LogCategory::Bus, LogLevel::Debug, || {
                    format!("ColecoVision: Read from unmapped port ${:02X}", port)
                });
                0xFF
            }
        }
    }

    fn take_wait_states(&mut self) -> u32 {
        std::mem::take(&mut self.wait_states)
    }

    fn io_write(&mut self, port: u16, value: u8) {
        // Only the lower address lines are connected
        let port = port as u8;
        match port & 0xE0 {
            0x80 => self.keypad_mode = true,
            0xA0 => {
                if port & 1 == 0 {
                    self.vdp.write_data(value)
                } else {
                    self.vdp.write_control(value)
                }
            }
            0xC0 => self.keypad_mode = false,
            0xE0 => self.write_psg(value),
            _ if self.module.io_write(port, value) => {}
            _ => {
                log(LogCategory::Bus, LogLevel::Debug, || {
                    format!(
                        "ColecoVision: Write ${:02X} to unmapped port ${:02X}",
                        value, port
                    )
                });
            }
        }
    }
}

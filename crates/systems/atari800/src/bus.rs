//! Memory map of the 400/800 and of the XL and XE. The timing is in
//! [`emu_core::atari8::machine`].
//!
//! ```text
//! $0000-$BFFF  RAM; $4000-$7FFF can show extended memory of the XE
//!              ($5000-$57FF can show the self test of the XL and XE)
//! $8000-$BFFF  Cartridge, and BASIC at $A000 in the XL and XE
//! $C000-$CFFF  OS of the XL and XE, or RAM
//! $D000-$D0FF  GTIA
//! $D200-$D2FF  POKEY
//! $D300-$D3FF  PIA
//! $D400-$D4FF  ANTIC
//! $D500-$D5FF  Bank switching of the cartridge
//! $D800-$FFFF  OS; RAM can take its place in the XL and XE
//! ```
//!
//! Port B of the PIA chooses in the XL and XE:
//!
//! | Bit | Low level |
//! |-----|-----------|
//! | 0   | RAM instead of the OS (high: OS) |
//! | 1   | BASIC |
//! | 2-3 | Bank of the extended memory |
//! | 4   | The CPU sees extended memory |
//! | 5   | ANTIC sees extended memory |
//! | 7   | Self test |

use emu_core::apu::Pokey;
use emu_core::atari8::machine::{self, Board, Chips};
use emu_core::mos_6520::Mos6520;
use emu_core::options::OptionValue;
use serde::{Deserialize, Serialize};

use crate::cartridge::Cartridge;
use crate::keyboard::Keyboard;
use crate::serial::SerialBus;

const KB: usize = 1024;
const BANK_SIZE: usize = 16 * KB;
pub const OS_800_SIZE: usize = 10 * KB;
pub const OS_XL_SIZE: usize = 16 * KB;
pub const BASIC_SIZE: usize = 8 * KB;

/// Built-in ROMs from Altirra (see `assets/README.md`)
const BUILT_IN_OS_800: &[u8; OS_800_SIZE] = include_bytes!("../assets/altirraos_800.rom");
const BUILT_IN_OS_XL: &[u8; OS_XL_SIZE] = include_bytes!("../assets/altirraos_xl.rom");
const BUILT_IN_BASIC: &[u8; BASIC_SIZE] = include_bytes!("../assets/altirra_basic.rom");

pub const NTSC_CLOCK: f64 = 3_579_545.0 / 2.0;
pub const PAL_CLOCK: f64 = 3_546_894.0 / 2.0;
const SAMPLE_RATE: f64 = 44_100.0;

/// Pot count without a paddle
const NO_PADDLE: u8 = 228;

/// Joystick lines of the PIA, active high here
pub mod stick {
    pub const UP: u8 = 1;
    pub const DOWN: u8 = 2;
    pub const LEFT: u8 = 4;
    pub const RIGHT: u8 = 8;
}

/// Computer to emulate
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub enum Model {
    Atari800,
    #[default]
    Atari800Xl,
    Atari130Xe,
    /// 130XE with a memory expansion in the way of the Rambo XL
    Xe320,
}

impl OptionValue for Model {
    fn choices() -> Vec<Self> {
        vec![
            Self::Atari800,
            Self::Atari800Xl,
            Self::Atari130Xe,
            Self::Xe320,
        ]
    }

    fn label(self) -> String {
        match self {
            Self::Atari800 => "Atari 400/800 (48 KB)",
            Self::Atari800Xl => "Atari 800XL (64 KB)",
            Self::Atari130Xe => "Atari 130XE (128 KB)",
            Self::Xe320 => "Atari XE with 320 KB",
        }
        .into()
    }
}

impl Model {
    /// It has the operating system and the memory control of the XL.
    pub fn is_xl(self) -> bool {
        self != Self::Atari800
    }

    /// Memory, with banks of the extended memory after the first 64 KB
    fn memory_size(self) -> usize {
        match self {
            Self::Atari800 | Self::Atari800Xl => 64 * KB,
            Self::Atari130Xe => 128 * KB,
            Self::Xe320 => 320 * KB,
        }
    }
}

/// What port B of an XL or XE shows
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
struct View {
    os: bool,
    basic: bool,
    self_test: bool,
    /// Start of the memory at $4000-$7FFF for the CPU and for ANTIC
    cpu_window: usize,
    antic_window: usize,
}

pub type Hardware = machine::Hardware<Computer>;
pub type Bus = machine::Bus<Computer>;

/// Memory, PIA and what is connected
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Computer {
    model: Model,
    pal: bool,
    #[serde(with = "emu_core::serde_state::blob")]
    ram: Vec<u8>,
    pub pia: Mos6520,
    pub cartridge: Option<Cartridge>,
    pub serial: SerialBus,
    view: View,
    /// Level of the speaker in the keyboard, and how often it has changed
    speaker: bool,
    speaker_changes: u8,

    #[serde(skip)]
    pub roms: Roms,
    #[serde(skip)]
    pub inputs: Inputs,
}

/// ROMs in the machine
#[derive(Debug, Clone, Default)]
pub struct Roms {
    os_800: Option<Vec<u8>>,
    os_xl: Option<Vec<u8>>,
    basic: Option<Vec<u8>>,
    /// The ROMs in use
    os: Vec<u8>,
    basic_in_use: Vec<u8>,
}

impl Roms {
    /// Use a file as the OS of the computers that it is for; false if the size
    /// is wrong.
    pub fn set_os(&mut self, file: &[u8]) -> bool {
        match file.len() {
            OS_800_SIZE => self.os_800 = Some(file.to_vec()),
            OS_XL_SIZE => self.os_xl = Some(file.to_vec()),
            _ => return false,
        }
        true
    }

    pub fn remove_os(&mut self) {
        self.os_800 = None;
        self.os_xl = None;
    }

    pub fn set_basic(&mut self, file: Option<&[u8]>) {
        self.basic = file.map(<[u8]>::to_vec);
    }

    pub fn has_os(&self) -> bool {
        self.os_800.is_some() || self.os_xl.is_some()
    }

    /// The OS of a model is from a file.
    pub fn has_os_for(&self, model: Model) -> bool {
        match model.is_xl() {
            true => self.os_xl.is_some(),
            false => self.os_800.is_some(),
        }
    }

    pub fn has_basic(&self) -> bool {
        self.basic.is_some()
    }

    /// BASIC, from a file or built in
    pub fn basic(&self) -> &[u8] {
        self.basic.as_deref().unwrap_or(BUILT_IN_BASIC)
    }

    fn select(&mut self, model: Model) {
        let (file, built_in) = match model.is_xl() {
            true => (&self.os_xl, BUILT_IN_OS_XL.as_slice()),
            false => (&self.os_800, BUILT_IN_OS_800.as_slice()),
        };
        self.os = file.as_deref().unwrap_or(built_in).to_vec();
        self.basic_in_use = self.basic().to_vec();
    }
}

/// What the user holds
#[derive(Debug, Clone, Default)]
pub struct Inputs {
    pub keyboard: Keyboard,
    /// Joystick directions as in [`stick`]
    pub sticks: [u8; 4],
    pub triggers: [bool; 4],
    /// Console keys on a gamepad, or held to start a game
    pub console_keys: u8,
    /// Positions of the paddles as pot counts, if they are connected
    pub paddles: Option<[u8; 4]>,
}

pub fn hardware(model: Model, pal: bool) -> Hardware {
    let clock = if pal { PAL_CLOCK } else { NTSC_CLOCK };
    let mut chips = Chips::new(Pokey::new(clock, SAMPLE_RATE));
    chips.antic.set_pal(pal);
    chips.gtia.set_pal(pal);
    let mut computer = Computer {
        model,
        pal,
        ram: vec![0; model.memory_size()],
        pia: Mos6520::new(),
        cartridge: None,
        serial: SerialBus::default(),
        view: View {
            os: true,
            basic: false,
            self_test: false,
            cpu_window: 0x4000,
            antic_window: 0x4000,
        },
        speaker: false,
        speaker_changes: 0,
        roms: Roms::default(),
        inputs: Inputs::default(),
    };
    computer.roms.select(model);
    Hardware::new(chips, computer)
}

/// Turn the computer off and on.
pub fn power_on(hardware: &mut Hardware) {
    hardware.power_on();
    let computer = &mut hardware.board;
    computer.ram.fill(0);
    computer.pia.reset();
    if let Some(cartridge) = &mut computer.cartridge {
        cartridge.power_on();
    }
    computer.serial.power_on();
    computer.speaker = false;
    computer.speaker_changes = 0;
    computer.roms.select(computer.model);
    computer.update_inputs(&mut hardware.chips);
}

/// The Reset key. It is an interrupt for the OS of the 400 and 800. The other
/// models reset their chips, and the CPU has to follow; true for them.
pub fn reset_key(hardware: &mut Hardware) -> bool {
    if !hardware.board.model.is_xl() {
        hardware.chips.antic.reset_nmi();
        return false;
    }
    hardware.reset_line();
    hardware.board.pia.reset();
    hardware.board.update_inputs(&mut hardware.chips);
    true
}

/// Continue from a saved state, keeping media, ROMs and inputs.
pub fn restore(hardware: &mut Hardware, state: Hardware) {
    let old = std::mem::replace(hardware, state).board;
    let computer = &mut hardware.board;
    computer.serial.restore_media(old.serial);
    computer.roms = old.roms;
    computer.roms.select(computer.model);
    computer.inputs = old.inputs;
    if let (Some(new), Some(old)) = (&mut computer.cartridge, old.cartridge) {
        new.restore_rom(old);
    }
    computer.update_inputs(&mut hardware.chips);
}

impl Computer {
    pub fn model(&self) -> Model {
        self.model
    }

    pub fn is_pal(&self) -> bool {
        self.pal
    }

    fn clock(&self) -> f64 {
        if self.pal {
            PAL_CLOCK
        } else {
            NTSC_CLOCK
        }
    }

    /// The OS is at its place, so its routines can be recognized by address.
    pub fn is_os_visible(&self) -> bool {
        self.view.os
    }

    /// The speaker has beeped since the computer was turned on. Programs also
    /// move it once or twice when they clear all registers.
    pub fn has_beeped(&self) -> bool {
        self.speaker_changes > 20
    }

    /// Size of the RAM, for the debugger
    pub fn ram_size(&self) -> usize {
        match self.model {
            Model::Atari800 => 48 * KB,
            _ => self.ram.len(),
        }
    }

    /// Bring what the user holds to the chips.
    pub fn update_inputs(&mut self, chips: &mut Chips) {
        let inputs = &self.inputs;
        let mut lines = [0u8; 4];
        let mut triggers = inputs.triggers;
        if inputs.paddles.is_some() {
            // The buttons are where a joystick has left and right. Both paddles
            // are on the first port.
            if triggers[0] {
                lines[0] |= stick::LEFT;
            }
            if triggers[1] {
                lines[0] |= stick::RIGHT;
            }
            triggers = [false; 4];
        } else {
            for (lines, stick) in lines.iter_mut().zip(inputs.sticks) {
                *lines = stick;
                // A stick cannot point in two opposite directions
                for pair in [stick::UP | stick::DOWN, stick::LEFT | stick::RIGHT] {
                    if stick & pair == pair {
                        *lines &= !pair;
                    }
                }
            }
        }
        self.pia.set_port_a(!(lines[0] | lines[1] << 4));
        let is_xl = self.model.is_xl();
        if is_xl {
            // Pull-up resistors
            self.pia.set_port_b(0xFF);
            // The third trigger is not connected, and the fourth is a signal of
            // the cartridge
            triggers[2] = false;
            triggers[3] = !self.cartridge.as_ref().is_some_and(Cartridge::has_upper);
        } else {
            self.pia.set_port_b(!(lines[2] | lines[3] << 4));
        }
        for (i, pressed) in triggers.into_iter().enumerate() {
            chips.gtia.set_trigger(i, pressed);
        }
        let console_keys = inputs.keyboard.console_keys() | inputs.console_keys;
        chips.gtia.set_console_keys(console_keys);
        chips.pokey.set_keys(inputs.keyboard.keys());
        let paddles = inputs.paddles.unwrap_or([NO_PADDLE; 4]);
        for (i, position) in paddles.into_iter().enumerate() {
            chips.pokey.set_pot(i, position);
        }
        self.update_view();
    }

    /// Follow port B.
    fn update_view(&mut self) {
        let window = 0x4000;
        if !self.model.is_xl() {
            self.view = View {
                os: true,
                basic: false,
                self_test: false,
                cpu_window: window,
                antic_window: window,
            };
            return;
        }
        let port = self.pia.port_b();
        let low = |bit: u8| port >> bit & 1 == 0;
        let bank = (port >> 2 & 3) as usize;
        let extended = |bank: usize| 64 * KB + bank * BANK_SIZE;
        let (cpu_window, antic_window) = match self.model {
            Model::Atari130Xe => (
                if low(4) { extended(bank) } else { window },
                if low(5) { extended(bank) } else { window },
            ),
            Model::Xe320 if low(4) => {
                let window = extended(bank | (port >> 3 & 0x0C) as usize);
                (window, window)
            }
            _ => (window, window),
        };
        let os = !low(0);
        self.view = View {
            os,
            basic: low(1),
            self_test: os && low(7),
            cpu_window,
            antic_window,
        };
    }

    #[inline]
    fn read_memory(&self, addr: u16, window: usize) -> u8 {
        let a = addr as usize;
        match a >> 12 {
            0x0..=0x3 => self.ram[a],
            0x5 if self.view.self_test && a < 0x5800 => self.roms.os[a - 0x5000 + 0x1000],
            0x4..=0x7 => self.ram[window + (a & 0x3FFF)],
            0x8..=0xB => {
                if let Some(val) = self.cartridge.as_ref().and_then(|c| c.read(addr)) {
                    val
                } else if self.view.basic && a >= 0xA000 {
                    self.roms.basic_in_use[a - 0xA000]
                } else {
                    self.ram[a]
                }
            }
            _ if !self.model.is_xl() => {
                // The 400 and 800 have nothing at $C000
                let at = a.checked_sub(0xD800);
                at.map_or(0xFF, |at| self.roms.os[at])
            }
            _ if self.view.os => self.roms.os[a - 0xC000],
            _ => self.ram[a],
        }
    }

    fn write_memory(&mut self, addr: u16, val: u8) {
        let a = addr as usize;
        match a >> 12 {
            0x0..=0x3 => self.ram[a] = val,
            0x5 if self.view.self_test && a < 0x5800 => {}
            0x4..=0x7 => self.ram[self.view.cpu_window + (a & 0x3FFF)] = val,
            0x8..=0xB => {
                let cartridge = self.cartridge.as_ref().and_then(|c| c.read(addr));
                if cartridge.is_none() && !(self.view.basic && a >= 0xA000) {
                    self.ram[a] = val;
                }
            }
            _ if self.model.is_xl() && !self.view.os => self.ram[a] = val,
            _ => {}
        }
    }

    fn control_cartridge(&mut self, chips: &mut Chips, addr: u16, write: Option<u8>) {
        if let Some(cartridge) = &mut self.cartridge {
            let had_upper = cartridge.has_upper();
            cartridge.control(addr, write);
            if cartridge.has_upper() != had_upper {
                self.update_inputs(chips);
            }
        }
    }

    fn peek_window(&self, chips: &Chips, addr: u16, window: usize) -> u8 {
        if !(0xD000..=0xD7FF).contains(&addr) {
            return self.read_memory(addr, window);
        }
        match addr >> 8 & 7 {
            0 => chips.gtia.read(addr),
            2 => chips.pokey.read(addr as u8),
            3 => self.pia.peek(pia_address(addr)),
            4 => chips.antic.read(addr),
            5 => {
                let cartridge = self.cartridge.as_ref();
                cartridge.map_or(0xFF, |c| c.read_control(addr))
            }
            _ => 0xFF,
        }
    }
}

/// The two low address lines are swapped: both ports come first.
fn pia_address(addr: u16) -> u8 {
    (addr << 1 & 2 | addr >> 1 & 1) as u8
}

impl Board for Computer {
    fn peek(&self, chips: &Chips, addr: u16) -> u8 {
        self.peek_window(chips, addr, self.view.cpu_window)
    }

    fn read(&mut self, chips: &mut Chips, addr: u16) -> u8 {
        let val = self.peek_window(chips, addr, self.view.cpu_window);
        match addr >> 8 {
            0x80..=0xBF => {
                if let Some(cartridge) = &mut self.cartridge {
                    cartridge.access(addr);
                }
            }
            0xD3 => {
                self.pia.read(pia_address(addr));
            }
            0xD5 => self.control_cartridge(chips, addr, None),
            _ => {}
        }
        val
    }

    fn write(&mut self, chips: &mut Chips, addr: u16, val: u8) {
        match addr >> 8 {
            0xD0 => {
                chips.gtia.write(addr, val);
                if addr & 0x1F == 0x1F {
                    // Bit 3 of CONSOL
                    let level = val & 8 != 0;
                    chips.pokey.set_speaker(level);
                    if level != self.speaker {
                        self.speaker = level;
                        self.speaker_changes = self.speaker_changes.saturating_add(1);
                    }
                }
            }
            0xD2 => chips.pokey.write(addr as u8, val),
            0xD3 => {
                self.pia.write(pia_address(addr), val);
                self.update_view();
            }
            0xD4 => chips.write_antic(addr, val),
            0xD5 => self.control_cartridge(chips, addr, Some(val)),
            0xD1 | 0xD6 | 0xD7 => {}
            page => {
                if (0x80..=0xBF).contains(&page) {
                    if let Some(cartridge) = &mut self.cartridge {
                        cartridge.access(addr);
                    }
                }
                self.write_memory(addr, val);
            }
        }
    }

    fn read_dma(&self, chips: &Chips, addr: u16) -> u8 {
        self.peek_window(chips, addr, self.view.antic_window)
    }

    fn irq_line(&self) -> bool {
        self.pia.irq_a() || self.pia.irq_b()
    }

    #[inline]
    fn tick(&mut self, chips: &mut Chips) {
        self.pia.tick();
        let sent = chips.pokey.take_serial_output();
        let clock = self.clock();
        let (command, motor) = (!self.pia.cb2(), !self.pia.ca2());
        let level = self.serial.tick(command, motor, sent, clock);
        chips.pokey.set_serial_input(level);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Write to port B as an output.
    fn set_port_b(h: &mut Hardware, val: u8) {
        for (addr, val) in [(0xD303, 0), (0xD301, 0xFF), (0xD303, 4), (0xD301, val)] {
            h.board.write(&mut h.chips, addr, val);
        }
    }

    fn poke(h: &mut Hardware, addr: u16, val: u8) {
        h.board.write(&mut h.chips, addr, val);
    }

    #[test]
    fn memory_of_the_800() {
        let mut h = hardware(Model::Atari800, false);
        power_on(&mut h);
        poke(&mut h, 0xBFFF, 1);
        poke(&mut h, 0xC000, 1);
        assert_eq!((h.peek(0xBFFF), h.peek(0xC000)), (1, 0xFF));
        assert_eq!(h.peek(0xE000), BUILT_IN_OS_800[0x800]);
        set_port_b(&mut h, 0);
        assert_eq!(h.peek(0xE000), BUILT_IN_OS_800[0x800]);
    }

    #[test]
    fn port_b_of_the_xl() {
        let mut h = hardware(Model::Atari800Xl, false);
        power_on(&mut h);
        assert_eq!(h.peek(0xC000), BUILT_IN_OS_XL[0]);
        assert_eq!(h.peek(0xA000), 0);
        set_port_b(&mut h, 0x7D);
        assert_eq!(h.peek(0xA000), BUILT_IN_BASIC[0]);
        assert_eq!(h.peek(0x5001), BUILT_IN_OS_XL[0x1001]);
        // Writes do not go to the RAM below a ROM
        poke(&mut h, 0xE000, 0x77);
        set_port_b(&mut h, 0xFE);
        assert_eq!(h.peek(0xE000), 0);
        poke(&mut h, 0xE000, 0x77);
        assert_eq!(h.peek(0xE000), 0x77);
        assert!(reset_key(&mut h));
        assert_eq!(h.peek(0xE000), BUILT_IN_OS_XL[0x2000]);
    }

    #[test]
    fn extended_memory() {
        let mut h = hardware(Model::Atari130Xe, false);
        power_on(&mut h);
        poke(&mut h, 0x4000, 0x11);
        for bank in 0..4 {
            set_port_b(&mut h, 0xE3 | bank << 2);
            poke(&mut h, 0x4000, 0x20 + bank);
            assert_eq!(h.board.read_dma(&h.chips, 0x4000), 0x11);
        }
        // ANTIC and the CPU choose for themselves
        set_port_b(&mut h, 0xDB);
        assert_eq!(h.peek(0x4000), 0x11);
        assert_eq!(h.board.read_dma(&h.chips, 0x4000), 0x22);
        let mut h = hardware(Model::Xe320, false);
        power_on(&mut h);
        for bank in [0x00, 0x04, 0x20, 0x4C, 0x6C] {
            set_port_b(&mut h, 0x83 | bank);
            assert_eq!(h.peek(0x4000), 0);
            poke(&mut h, 0x4000, 1 + bank);
        }
        set_port_b(&mut h, 0xA3);
        assert_eq!(h.board.read_dma(&h.chips, 0x4000), 0x21);
    }

    #[test]
    fn joysticks_and_paddles() {
        let mut h = hardware(Model::Atari800, false);
        power_on(&mut h);
        poke(&mut h, 0xD302, 4);
        poke(&mut h, 0xD303, 4);
        let inputs = &mut h.board.inputs;
        inputs.sticks = [stick::UP | stick::LEFT, 0, 0, stick::RIGHT];
        inputs.triggers = [false, true, false, true];
        h.board.update_inputs(&mut h.chips);
        assert_eq!((h.peek(0xD300), h.peek(0xD301)), (0xFA, 0x7F));
        assert_eq!([0, 1, 2, 3].map(|i| h.peek(0xD010 + i)), [1, 0, 1, 0]);
        h.board.inputs.paddles = Some([1, 2, 3, 4]);
        h.board.update_inputs(&mut h.chips);
        assert_eq!((h.peek(0xD300), h.peek(0xD011)), (0xF7, 1));
    }

    #[test]
    fn cartridge_covers_basic_and_is_seen_in_trig3() {
        let mut h = hardware(Model::Atari800Xl, false);
        h.board.cartridge = Some(Cartridge::new(&[0x42; 0x2000], None).unwrap());
        power_on(&mut h);
        set_port_b(&mut h, 0xFD);
        assert_eq!((h.peek(0xA000), h.peek(0xD013)), (0x42, 1));
        h.board.cartridge = None;
        h.board.update_inputs(&mut h.chips);
        assert_eq!((h.peek(0xA000), h.peek(0xD013)), (BUILT_IN_BASIC[0], 0));
    }
}

//! Atari 2600 bus: address decoding, cycle timing and the controller ports.
//!
//! Every access of the CPU core is one CPU cycle, and the bus runs the TIA
//! (three color clocks), the RIOT and the cartridge for it.
//!
//! The 6507 has 13 address lines, and the console decodes three of them:
//!
//! ```text
//! A12 A9 A7
//!  1        Cartridge
//!  0      0 TIA: A0-A5 for writes, A0-A3 for reads
//!  0  0   1 RIOT RAM (128 bytes)
//!  0  1   1 RIOT ports and timer
//! ```

use emu_core::cpu_6502::Memory6502;
use emu_core::mos_6532::Mos6532;
use emu_core::rolling_ball::RollingBall;
use emu_core::save_key::SaveKey;
use serde::{Deserialize, Serialize};
use std::cell::RefCell;

use crate::cartridge::Cartridge;
use crate::controller::{sees_beam, Controller, ControllerDetector, ControllerKind, PortLines};
use crate::television::{Standard, Television};
use crate::tia::{reg, Tia, BLACK, HBLANK, LINE_WIDTH};

/// Address space of the 6507
const ADDRESS_MASK: u16 = 0x1FFF;

/// Color clocks per CPU cycle
pub const CLOCKS_PER_CYCLE: u32 = 3;

enum Chip {
    Cartridge,
    Tia,
    Ram,
    Riot,
}

fn decode(addr: u16) -> Chip {
    if addr & 0x1000 != 0 {
        Chip::Cartridge
    } else if addr & 0x0080 == 0 {
        Chip::Tia
    } else if addr & 0x0200 == 0 {
        Chip::Ram
    } else {
        Chip::Riot
    }
}

/// Switches on the console. Difficulty A is the harder setting.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct Switches {
    pub reset: bool,
    pub select: bool,
    pub black_and_white: bool,
    /// Left and right difficulty in position A
    pub difficulty_a: [bool; 2],
}

impl Switches {
    /// Levels on the RIOT's port B
    fn levels(self) -> u8 {
        !self.reset as u8
            | (!self.select as u8) << 1
            | 0x34
            | (!self.black_and_white as u8) << 3
            | (self.difficulty_a[0] as u8) << 6
            | (self.difficulty_a[1] as u8) << 7
    }
}

/// Everything but the CPU
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Hardware {
    pub tia: Tia,
    pub riot: Mos6532,
    pub cartridge: Option<Cartridge>,
    pub television: Television,

    #[serde(skip)]
    controllers: [Controller; 2],
    /// The second joysticks of a QuadTari
    #[serde(skip)]
    second_controllers: [Controller; 2],
    #[serde(skip)]
    balls: [RollingBall; 2],
    /// Kinds of controllers in use, and those chosen by the user
    kinds: [ControllerKind; 2],
    #[serde(skip)]
    chosen_kinds: [Option<ControllerKind>; 2],
    detectors: [ControllerDetector; 2],
    /// In the right port, together with a joystick. Not in states of version 0.0.46
    /// and older.
    #[serde(default)]
    pub save_key: SaveKey,
    /// TIA input (INPT0-INPT5) read in the last cycle
    input_read: Option<usize>,
    #[serde(skip)]
    switches: Switches,

    /// Total CPU cycles
    pub cycles: u64,
    /// Last value on the data bus
    data_bus: u8,
    /// WSYNC: the CPU is stopped until the end of the line
    wsync: bool,
}

impl Hardware {
    fn new() -> Self {
        let mut hardware = Self {
            tia: Tia::new(Standard::default()),
            riot: Mos6532::new(),
            cartridge: None,
            television: Television::new(None),
            controllers: Default::default(),
            second_controllers: Default::default(),
            balls: Default::default(),
            kinds: Default::default(),
            chosen_kinds: [None; 2],
            detectors: Default::default(),
            save_key: SaveKey::default(),
            input_read: None,
            switches: Default::default(),
            cycles: 0,
            data_bus: 0,
            wsync: false,
        };
        hardware.riot.set_port_b(hardware.switches.levels());
        hardware.update_ports();
        hardware
    }

    /// Turn the power off and on.
    fn power_cycle(&mut self, standard: Option<Standard>) {
        self.television = Television::new(standard);
        self.tia = Tia::new(self.television.standard());
        self.riot = Mos6532::new();
        if let Some(cartridge) = &mut self.cartridge {
            cartridge.power_cycle();
        }
        self.kinds = [0, 1].map(|port| self.initial_kind(port));
        self.detectors = Default::default();
        self.save_key.power_cycle();
        self.input_read = None;
        self.cycles = 0;
        self.data_bus = 0;
        self.wsync = false;
        self.riot.set_port_b(self.switches.levels());
        self.update_ports();
    }

    /// Insert a cartridge, or remove it, while the console is off.
    pub fn insert(&mut self, cartridge: Option<Cartridge>) {
        self.cartridge = cartridge;
        // Each game has a file for it, although a real one is for all games
        self.save_key = SaveKey::default();
        self.kinds = [0, 1].map(|port| self.initial_kind(port));
        self.update_ports();
    }

    /// Controller in a port when the console is turned on
    fn initial_kind(&self, port: usize) -> ControllerKind {
        let wanted = self.cartridge.as_ref().and_then(|c| c.controller(port));
        self.chosen_kinds[port].or(wanted).unwrap_or_default()
    }

    pub fn set_controller(&mut self, port: usize, controller: Controller) {
        if let Some(slot) = self.controllers.get_mut(port) {
            if *slot != controller {
                *slot = controller;
                let lines = self.television.standard().scanlines();
                self.balls[port].roll_to(controller.ball, lines);
                self.update_ports();
            }
        }
    }

    /// The second joystick of a QuadTari in a port
    pub fn set_second_controller(&mut self, port: usize, controller: Controller) {
        if let Some(slot) = self.second_controllers.get_mut(port) {
            *slot = controller;
            self.update_ports();
        }
    }

    pub fn controller(&self, port: usize) -> Controller {
        self.controllers[port]
    }

    /// Plug in a kind of controller; `None` finds out what the game wants.
    pub fn choose_controller(&mut self, port: usize, kind: Option<ControllerKind>) {
        if port < 2 && self.chosen_kinds[port] != kind {
            self.chosen_kinds[port] = kind;
            self.kinds[port] = self.initial_kind(port);
            self.detectors[port] = Default::default();
            self.update_ports();
        }
    }

    pub fn chosen_controller(&self, port: usize) -> Option<ControllerKind> {
        self.chosen_kinds[port]
    }

    pub fn controller_kind(&self, port: usize) -> ControllerKind {
        self.kinds[port]
    }

    pub fn set_switches(&mut self, switches: Switches) {
        self.switches = switches;
        self.riot.set_port_b(switches.levels());
    }

    pub fn switches(&self) -> Switches {
        self.switches
    }

    /// Connect the controllers to the chips. The left port is on the upper
    /// half of the RIOT's port A.
    fn update_ports(&mut self) {
        let driven = self.riot.port_a_output();
        let mut data = 0;
        for port in 0..2 {
            let shift = 4 * (1 - port);
            // The bit that discharges the paddles switches a QuadTari.
            let is_second =
                self.kinds[port] == ControllerKind::QuadTari && self.tia.dumps_paddles();
            let controllers = if is_second {
                &self.second_controllers
            } else {
                &self.controllers
            };
            let lines: PortLines = controllers[port].lines(
                self.kinds[port],
                driven >> shift & 0x0F,
                &self.balls[port],
            );
            let lines_with_key = if port == 1 && self.has_save_key() {
                self.save_key.lines(lines.data)
            } else {
                lines.data
            };
            data |= lines_with_key << shift;
            self.tia.input.set_digital(port, lines.button);
            for (i, pin) in lines.analog.into_iter().enumerate() {
                self.tia.input.set_analog(2 * port + i, pin);
            }
        }
        self.riot.set_port_a(data);
    }

    /// Whether the controller in the right port leaves room for the SaveKey
    fn has_save_key(&self) -> bool {
        matches!(
            self.kinds[1],
            ControllerKind::Joystick | ControllerKind::BoosterGrip | ControllerKind::Genesis
        )
    }

    /// Turn the wheels of a Trak-Ball or mouse; once per scanline.
    fn roll_balls(&mut self) {
        for port in 0..2 {
            if self.balls[port].roll() && self.kinds[port].has_ball() {
                self.update_ports();
            }
        }
    }

    /// Let a light gun look at the beam.
    #[inline]
    fn point_light_guns(&mut self) {
        for port in 0..2 {
            if self.kinds[port] == ControllerKind::LightGun {
                let clock = self.tia.clock() as f32 - HBLANK as f32;
                let (line, clock) = self.television.beam(clock);
                let size = [
                    LINE_WIDTH as f32,
                    self.television.standard().height() as f32,
                ];
                let aim = self.controllers[port].aim;
                // Nothing comes from the picture tube where it is black
                let is_lit = |[x, _]: [f32; 2]| {
                    let pixel = (x.clamp(0.0, 1.0) * size[0]) as usize;
                    self.tia.line()[pixel.min(LINE_WIDTH - 1)] & 0xFE != BLACK
                };
                let seen = sees_beam(aim, line, clock, size) && aim.is_some_and(is_lit);
                self.tia.input.set_digital(port, !seen);
            }
        }
    }

    fn end_frame(&mut self) {
        for port in 0..2 {
            if let ControllerKind::LightGun | ControllerKind::QuadTari = self.kinds[port] {
                continue;
            }
            let wanted = self.detectors[port].end_frame(self.kinds[port]);
            if let (Some(kind), None) = (wanted, self.chosen_kinds[port]) {
                self.kinds[port] = kind;
                self.update_ports();
            }
        }
        let clock = self.television.standard().color_clock();
        self.tia.audio.set_color_clock_rate(clock);
    }

    /// Read without side effects or time passing.
    pub fn peek(&self, addr: u16) -> u8 {
        let addr = addr & ADDRESS_MASK;
        match decode(addr) {
            Chip::Cartridge => self
                .cartridge
                .as_ref()
                .and_then(|c| c.peek(addr))
                .unwrap_or(self.data_bus),
            Chip::Tia => self.tia.read(addr as u8, self.data_bus),
            Chip::Ram => self.riot.read_ram(addr as u8),
            Chip::Riot => self.riot.peek(addr as u8),
        }
    }

    fn access_read(&mut self, addr: u16) -> u8 {
        match decode(addr) {
            Chip::Cartridge => {
                let bus = self.data_bus;
                self.cartridge
                    .as_mut()
                    .and_then(|c| c.access(addr, bus, false))
                    .unwrap_or(bus)
            }
            Chip::Tia => {
                if let input @ 8..=13 = addr & 0x0F {
                    self.input_read = Some(input as usize - 8);
                }
                self.tia.read(addr as u8, self.data_bus)
            }
            Chip::Ram => self.riot.read_ram(addr as u8),
            Chip::Riot => self.riot.read(addr as u8),
        }
    }

    fn access_write(&mut self, addr: u16, val: u8, line_ended: bool) {
        match decode(addr) {
            Chip::Cartridge => {
                if let Some(cartridge) = &mut self.cartridge {
                    cartridge.access(addr, val, true);
                }
            }
            Chip::Tia => {
                let register = addr as u8 & 0x3F;
                match register {
                    // A write in the line's last cycle has nothing to wait for
                    reg::WSYNC => self.wsync = !line_ended,
                    reg::VBLANK if val & 0x80 != 0 => {
                        self.detectors.iter_mut().for_each(ControllerDetector::dump)
                    }
                    _ => {}
                }
                self.tia.write(register, val);
                if register == reg::VBLANK && self.kinds.contains(&ControllerKind::QuadTari) {
                    self.update_ports();
                }
            }
            Chip::Ram => self.riot.write_ram(addr as u8, val),
            Chip::Riot => {
                self.riot.write(addr as u8, val);
                if addr & 0x06 == 0 {
                    // Port A: a keypad's rows may have changed
                    if self.has_save_key() {
                        self.save_key.drive(self.riot.port_a_output());
                    }
                    self.update_ports();
                }
            }
        }
    }

    /// Run the chips for one CPU cycle. Returns `true` if a scanline ended.
    fn run_cycle(&mut self) -> bool {
        let mut line_ended = false;
        for _ in 0..CLOCKS_PER_CYCLE {
            if self.tia.tick() {
                line_ended = true;
                let frames = self.television.frames();
                self.television.scanline(self.tia.line(), self.tia.vsync());
                if self.television.frames() != frames {
                    self.end_frame();
                }
            }
        }
        if line_ended {
            self.roll_balls();
        }
        self.point_light_guns();
        self.tia.audio.advance(CLOCKS_PER_CYCLE);
        self.tia.input.advance(CLOCKS_PER_CYCLE as f32);
        self.riot.tick();
        if let Some(cartridge) = &mut self.cartridge {
            let cpu_clock = self.television.standard().cpu_clock();
            if let Some(volume) = cartridge.tick(cpu_clock) {
                self.tia.write(reg::AUDV0, volume);
            }
        }
        self.cycles += 1;
        line_ended
    }

    /// Tell the detectors about a read of a TIA input in the last cycle.
    /// The instruction is over if the next one is fetched. Otherwise it was
    /// a dummy read of an indexed instruction such as STA COLUPF,X.
    fn note_input_read(&mut self, input: usize, addr: u16) {
        if !matches!(decode(addr), Chip::Cartridge) {
            return;
        }
        if input >= 4 {
            self.detectors[input - 4].button_read();
        } else {
            let port = input / 2;
            let outputs = self.riot.peek(1) >> (4 * (1 - port)) & 0x0F;
            self.detectors[port].analog_read(outputs);
        }
    }

    /// One bus access of the CPU, at the end of its cycle. Only reads can be
    /// stopped by WSYNC.
    fn cpu_cycle(&mut self, addr: u16, write: Option<u8>) -> u8 {
        let addr = addr & ADDRESS_MASK;
        if let Some(input) = self.input_read.take() {
            self.note_input_read(input, addr);
        }
        if write.is_none() {
            while self.wsync {
                if self.run_cycle() {
                    self.wsync = false;
                }
            }
        }
        while self.cartridge.as_ref().is_some_and(Cartridge::is_busy) {
            self.run_cycle();
        }
        let line_ended = self.run_cycle();
        match write {
            Some(val) => {
                self.data_bus = val;
                self.access_write(addr, val, line_ended);
            }
            None => self.data_bus = self.access_read(addr),
        }
        if let Some(cartridge) = &mut self.cartridge {
            cartridge.snoop(addr, self.data_bus, write.is_some());
        }
        self.data_bus
    }

    /// Take over what is not part of save states.
    fn restore_external(&mut self, old: &mut Hardware) {
        self.controllers = old.controllers;
        self.second_controllers = old.second_controllers;
        self.balls = old.balls;
        self.chosen_kinds = old.chosen_kinds;
        self.switches = old.switches;
        self.save_key.take_contents(&mut old.save_key);
        if let (Some(new), Some(old)) = (&mut self.cartridge, &mut old.cartridge) {
            new.restore_rom(old);
        }
        for port in 0..2 {
            if let Some(kind) = self.chosen_kinds[port] {
                self.kinds[port] = kind;
            }
        }
        self.riot.set_port_b(self.switches.levels());
        self.update_ports();
    }
}

/// The CPU's view of the console
#[derive(Debug)]
pub struct Atari2600Bus {
    hardware: RefCell<Hardware>,
}

impl Atari2600Bus {
    pub fn new() -> Self {
        Self {
            hardware: RefCell::new(Hardware::new()),
        }
    }

    pub fn hardware(&self) -> std::cell::Ref<'_, Hardware> {
        self.hardware.borrow()
    }

    pub fn hardware_mut(&mut self) -> &mut Hardware {
        self.hardware.get_mut()
    }

    pub fn power_cycle(&mut self, standard: Option<Standard>) {
        self.hardware_mut().power_cycle(standard);
    }

    /// Continue from a saved state, keeping the mounted media.
    pub fn restore(&mut self, mut state: Hardware) {
        let current = self.hardware.get_mut();
        state.restore_external(current);
        *current = state;
    }
}

impl Memory6502 for Atari2600Bus {
    const DUMMY_READS: bool = true;
    const DUMMY_WRITES: bool = true;
    const CYCLE_EXACT: bool = true;
    const DECIMAL_MODE: bool = true;

    fn read(&self, addr: u16) -> u8 {
        self.hardware.borrow_mut().cpu_cycle(addr, None)
    }

    fn write(&mut self, addr: u16, val: u8) {
        self.hardware.get_mut().cpu_cycle(addr, Some(val));
    }

    fn peek(&self, addr: u16) -> u8 {
        self.hardware.borrow().peek(addr)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const CYCLES_PER_LINE: u64 = 76;

    #[test]
    fn address_decoding() {
        let mut b = Atari2600Bus::new();
        b.write(0x0080, 0x12);
        // The stack is a mirror of the same RAM
        assert_eq!(b.read(0x0180), 0x12);
        assert_eq!(b.read(0x2D80), 0x12);
        // Ports, with A7 and A9 set
        assert_eq!(b.read(0x0282), 0x3F);
        assert_eq!(b.read(0x0E82), 0x3F);
        // Bits the TIA does not drive keep the last value on the bus
        b.write(0x0080, 0x2A);
        b.read(0x0080);
        assert_eq!(b.read(0x0000), 0x2A);
        b.read(0x0080);
        assert_eq!(b.read(0x003E), 0x2A);
    }

    #[test]
    fn tia_writes_do_not_reach_ram() {
        let mut b = Atari2600Bus::new();
        b.write(0x00C0, 0x55);
        b.write(0x0040, 0xAA);
        assert_eq!(b.read(0x00C0), 0x55);
    }

    #[test]
    fn wsync_stops_the_cpu_until_the_next_line() {
        let mut b = Atari2600Bus::new();
        b.read(0x80);
        b.write(reg::WSYNC as u16, 0);
        // Writes are not stopped
        b.write(0x80, 0);
        assert_eq!(b.hardware().cycles, 3);
        b.read(0x80);
        assert_eq!(b.hardware().cycles, CYCLES_PER_LINE + 1);
        assert_eq!(b.hardware().tia.clock(), 3);
    }

    #[test]
    fn cpu_waits_for_the_cartridge() {
        use crate::cartridge::Scheme;
        let cartridge = Cartridge::with_scheme(&[0; 0x8000], Scheme::DpcPlus);
        let mut b = Atari2600Bus::new();
        b.hardware_mut().insert(Some(cartridge));
        // Let the driver fill 200 bytes
        for parameter in [0, 0, 0, 200] {
            b.write(0x1059, parameter);
        }
        b.write(0x105A, 2);
        assert_eq!(b.hardware().cycles, 5);
        b.read(0x80);
        // 200 * 6 ARM clocks are 20 cycles
        let waited = b.hardware().cycles - 6;
        assert!((20..30).contains(&waited), "{waited}");
        assert_eq!(b.hardware().tia.clock() as u64, 3 * (waited + 6));
        b.read(0x80);
        assert_eq!(b.hardware().cycles, waited + 7);
    }

    #[test]
    fn switches_and_joysticks() {
        let mut b = Atari2600Bus::new();
        b.hardware_mut().set_switches(Switches {
            reset: true,
            black_and_white: true,
            difficulty_a: [true, false],
            ..Default::default()
        });
        assert_eq!(b.read(0x0282), 0b0111_0110);
        let stick = Controller {
            left: true,
            fire: true,
            ..Default::default()
        };
        b.hardware_mut().set_controller(1, stick);
        assert_eq!(b.read(0x0280), 0b1111_1011);
        assert_eq!((b.read(0x0C) >> 7, b.read(0x0D) >> 7), (1, 0));
    }

    #[test]
    fn quadtari_has_two_joysticks() {
        let mut b = Atari2600Bus::new();
        b.hardware_mut()
            .choose_controller(0, Some(ControllerKind::QuadTari));
        let first = Controller {
            up: true,
            ..Default::default()
        };
        let second = Controller {
            down: true,
            fire: true,
            ..Default::default()
        };
        b.hardware_mut().set_controller(0, first);
        b.hardware_mut().set_second_controller(0, second);
        let mut read = |vblank: u8| {
            b.write(reg::VBLANK.into(), vblank);
            b.read(0x80);
            [b.read(0x0280), b.read(0x0C) & 0x80]
        };
        assert_eq!(read(0x00), [0xEF, 0x80]);
        assert_eq!(read(0x80), [0xDF, 0x00]);
        assert_eq!(read(0x02), [0xEF, 0x80]);
        // How games find it
        assert_eq!([b.read(0x08) >> 7, b.read(0x09) >> 7], [1, 0]);
    }

    #[test]
    fn keypad_is_scanned_through_port_a() {
        let mut b = Atari2600Bus::new();
        b.hardware_mut()
            .choose_controller(0, Some(ControllerKind::Keypad));
        let keys = Controller {
            keys: 1 << 4, // 5
            ..Default::default()
        };
        b.hardware_mut().set_controller(0, keys);
        b.write(0x0281, 0xF0);
        for (row, middle_column) in [(0xE0, 1), (0xD0, 0), (0xB0, 1), (0x70, 1)] {
            b.write(0x0280, row);
            b.read(0x80);
            assert_eq!(b.read(0x09) >> 7, middle_column);
            assert_eq!(b.read(0x08) >> 7, 1);
        }
    }
}

//! Atari 7800 bus: memory map, DMA, interrupts and timing.
//!
//! Every access of the CPU core is one CPU cycle, and the bus runs the chips
//! for it. If MARIA has the bus, or the CPU waits for WSYNC, that time passes
//! first. A cycle takes four of MARIA's clocks (1.79 MHz), or six (1.19 MHz)
//! when it goes to the TIA or the RIOT.
//!
//! ```text
//! $0000-$001F  TIA (sound, buttons) and INPTCTRL, also at $0100-$031F
//! $0020-$003F  MARIA, also at $0120-$033F
//! $0040-$00FF  RAM, the same as $2040-$20FF
//! $0140-$01FF  RAM, the same as $2140-$21FF
//! $0280-$02FF  RIOT ports and timer, also at $0380
//! $0480-$04FF  RIOT RAM, also at $0580
//! $1000-$17FF  RAM of the High Score Cart
//! $1800-$27FF  4 KB RAM
//! $3000-$FFFF  Cartridge (mostly $4000 and up), BIOS at the end; the ROM of the
//!              High Score Cart is at $3000-$3FFF
//! ```

use emu_core::apu::tia::{Audio, LINE_CLOCKS as TIA_LINE_CLOCKS};
use emu_core::apu::Pokey;
use emu_core::atari_input::{keypad_columns, paddle_lines, paddle_pins, AnalogPin, InputPorts};
use emu_core::cpu_6502::Memory6502;
use emu_core::mos_6532::Mos6532;
use emu_core::save_key::SaveKey;
use emu_core::serde_state::blob;
use serde::{Deserialize, Serialize};
use std::cell::RefCell;

use crate::cartridge::Cartridge;
use crate::controller::{Controller, ControllerKind, LightGun, Roller, Switches};
use crate::high_score::HighScoreCart;
use crate::maria::LINE_WIDTH;
use crate::maria::{Maria, Standard};

const RAM_START: u16 = 0x1800;
const RAM_SIZE: usize = 0x1000;
const SAMPLE_RATE: f64 = 44_100.0;

/// MARIA clocks per CPU cycle
const FAST_CYCLE: u32 = 4;
const SLOW_CYCLE: u32 = 6;

/// INPTCTRL bits
mod inptctrl {
    /// No more changes until the power is cut
    pub const LOCK: u8 = 0x01;
    pub const MARIA_ENABLE: u8 = 0x02;
    /// The cartridge instead of the BIOS
    pub const CARTRIDGE: u8 = 0x04;
}

/// What the addresses belong to
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Device {
    Tia,
    Maria,
    Ram(usize),
    RiotRegisters,
    RiotRam,
    Cartridge,
}

fn decode(addr: u16) -> Device {
    match addr {
        0x0000..=0x03FF if addr & 0xE0 == 0x00 => Device::Tia,
        0x0000..=0x03FF if addr & 0xE0 == 0x20 => Device::Maria,
        0x0040..=0x01FF => Device::Ram((addr + 0x2000 - RAM_START) as usize),
        0x0280..=0x02FF | 0x0380..=0x03FF => Device::RiotRegisters,
        0x0480..=0x04FF | 0x0580..=0x05FF => Device::RiotRam,
        0x1800..=0x27FF => Device::Ram((addr - RAM_START) as usize),
        _ => Device::Cartridge,
    }
}

/// Size of the NTSC BIOS; the PAL one is 16 KB
const NTSC_BIOS_SIZE: usize = 0x1000;

/// Memory that MARIA can read as well
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Memory {
    #[serde(with = "blob")]
    ram: Vec<u8>,
    #[serde(skip)]
    pub bios: Option<Vec<u8>>,
    bios_mapped: bool,
    /// Its scores are not in save states, so that an old state does not take them away
    #[serde(skip)]
    pub high_score: Option<HighScoreCart>,
    pub cartridge: Option<Cartridge>,
}

impl Memory {
    fn read(&self, device: Device, addr: u16) -> Option<u8> {
        match device {
            Device::Ram(offset) => Some(self.ram[offset]),
            Device::Cartridge => {
                if let (true, Some(bios)) = (self.bios_mapped, &self.bios) {
                    let start = 0x10000 - bios.len();
                    if let Some(offset) = (addr as usize).checked_sub(start) {
                        return Some(bios[offset]);
                    }
                }
                let game = self.cartridge.as_ref().and_then(|c| c.read(addr));
                game.or_else(|| self.high_score.as_ref()?.read(addr))
            }
            _ => None,
        }
    }
}

/// Everything but the CPU
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Hardware {
    pub maria: Maria,
    pub riot: Mos6532,
    pub audio: Audio,
    pub pokey: Option<Pokey>,
    pub memory: Memory,
    #[serde(skip)]
    controllers: [Controller; 2],
    #[serde(skip)]
    switches: Switches,
    #[serde(skip)]
    light_gun: [LightGun; 2],
    #[serde(skip)]
    roller: [Roller; 2],
    #[serde(skip)]
    chosen_kind: [Option<ControllerKind>; 2],
    #[serde(default = "InputPorts::new")]
    inputs: InputPorts,
    #[serde(skip)]
    analog_active: bool,
    /// In the right port, together with a joystick. Not in states of version 0.0.46
    /// and older.
    #[serde(default)]
    pub save_key: SaveKey,

    inptctrl: u8,
    /// Position in the TIA's line, which is one color clock longer than
    /// MARIA's
    tia_clock: u8,
    /// The last CPU cycle was a slow one
    #[serde(default)]
    slow_cycle: bool,
    /// Half of a cycle of the 1.79 MHz clock has passed
    half_cycle: bool,
    /// Time since power on in cycles of 1.79 MHz
    pub cycles: u64,
    /// Last value on the data bus
    data_bus: u8,

    /// An interrupt waits for the CPU
    nmi_pending: bool,
    /// The same at the end of the last CPU cycles, newest in bit 0
    nmi_history: u8,
}

impl Hardware {
    fn new() -> Self {
        Self::power_on(
            Memory {
                ram: vec![0; RAM_SIZE],
                bios: None,
                bios_mapped: false,
                high_score: None,
                cartridge: None,
            },
            Default::default(),
            Default::default(),
        )
    }

    fn power_on(mut memory: Memory, controllers: [Controller; 2], switches: Switches) -> Self {
        memory.ram.fill(0);
        let mut standard = Standard::Ntsc;
        let mut pokey = None;
        if let Some(cartridge) = &mut memory.cartridge {
            cartridge.reset();
            standard = cartridge.standard();
            let clock = standard.clock() / FAST_CYCLE as f64;
            pokey = cartridge.pokey().map(|_| Pokey::new(clock, SAMPLE_RATE));
        }
        // The 4 KB BIOS is the NTSC one, and stops at its logo with a PAL
        // game: PAL games start as if there were no BIOS
        memory.bios_mapped = memory
            .bios
            .as_ref()
            .is_some_and(|bios| standard == Standard::Ntsc || bios.len() != NTSC_BIOS_SIZE);
        let mut hardware = Self {
            maria: Maria::new(standard),
            riot: Mos6532::new(),
            audio: Audio::new(standard.clock() / 2.0),
            pokey,
            // Without a BIOS, start as it leaves the console
            inptctrl: if memory.bios_mapped {
                0
            } else {
                inptctrl::LOCK | inptctrl::MARIA_ENABLE | inptctrl::CARTRIDGE
            },
            memory,
            controllers,
            switches,
            light_gun: Default::default(),
            roller: Default::default(),
            chosen_kind: [None; 2],
            inputs: InputPorts::new(),
            analog_active: false,
            save_key: SaveKey::default(),
            tia_clock: 0,
            slow_cycle: false,
            half_cycle: false,
            cycles: 0,
            data_bus: 0,
            nmi_pending: false,
            nmi_history: 0,
        };
        hardware.update_inputs();
        hardware
    }

    /// Power cycle. There is no reset button.
    pub fn reset(&mut self) {
        let empty = Memory {
            ram: Vec::new(),
            bios: None,
            bios_mapped: false,
            high_score: None,
            cartridge: None,
        };
        let mut memory = std::mem::replace(&mut self.memory, empty);
        memory.ram.resize(RAM_SIZE, 0);
        let mut save_key = std::mem::take(&mut self.save_key);
        save_key.power_cycle();
        let (light_gun, chosen_kind) = (self.light_gun, self.chosen_kind);
        let roller = self.roller;
        *self = Self::power_on(memory, self.controllers, self.switches);
        self.save_key = save_key;
        self.light_gun = light_gun;
        self.roller = roller;
        self.chosen_kind = chosen_kind;
        self.update_inputs();
    }

    fn update_inputs(&mut self) {
        let driven = self.riot.port_a_output();
        self.analog_active = false;
        let mut lines = [0x0F; 2];
        for port in 0..2 {
            let c = self.controllers[port];
            let kind = self.controller_kind(port);
            let mut analog = [AnalogPin::Open; 2];
            self.analog_active |= matches!(kind, ControllerKind::Paddles | ControllerKind::Keypad);
            lines[port] = match kind {
                ControllerKind::LightGun => self.light_gun[port].lines(),
                ControllerKind::Paddles => {
                    analog = paddle_pins(c.paddles);
                    paddle_lines(c.paddle_buttons)
                }
                ControllerKind::Keypad => {
                    let [a, b, digital] = keypad_columns(c.keys, driven >> ((1 - port) * 4));
                    analog = [a, b].map(|high| {
                        if high {
                            AnalogPin::High
                        } else {
                            AnalogPin::Low
                        }
                    });
                    self.inputs.set_digital(port, digital);
                    0x0F
                }
                kind if kind.rolls() => self.roller[port].lines(kind),
                _ => c.directions(),
            };
            for (pin, state) in analog.into_iter().enumerate() {
                self.inputs.set_analog(port * 2 + pin, state);
            }
        }
        if self.controller_kind(1) == ControllerKind::Joystick {
            lines[1] = self.save_key.lines(lines[1]);
        }
        self.riot.set_port_a(lines[0] << 4 | lines[1]);
        self.riot.set_port_b(self.switches.lines());
    }

    pub fn detected_controller(&self, port: usize) -> ControllerKind {
        self.memory
            .cartridge
            .as_ref()
            .map_or(ControllerKind::Joystick, |c| c.controller(port))
    }

    pub fn chosen_controller(&self, port: usize) -> Option<ControllerKind> {
        self.chosen_kind[port]
    }

    pub fn controller_kind(&self, port: usize) -> ControllerKind {
        self.chosen_kind[port].unwrap_or_else(|| self.detected_controller(port))
    }

    pub fn choose_controller(&mut self, port: usize, kind: Option<ControllerKind>) {
        self.chosen_kind[port] = kind;
        self.update_inputs();
    }

    pub fn controller(&self, port: usize) -> Controller {
        self.controllers[port]
    }

    pub fn set_light_gun(&mut self, port: usize, light_gun: LightGun) {
        self.light_gun[port] = light_gun;
        self.update_inputs();
    }

    pub fn roll(&mut self, port: usize, steps: [f32; 2], button: bool) {
        self.roller[port].button = button;
        self.roller[port].roll(steps, self.maria.standard().lines().into());
        self.update_inputs();
    }

    fn sees_light(&self, port: usize) -> bool {
        let (line, clock) = self.maria.beam();
        let size = [
            LINE_WIDTH as f32 / 2.0,
            self.maria.standard().height() as f32,
        ];
        self.light_gun[port].sees_beam(line, clock, size)
    }

    pub fn set_controller(&mut self, port: usize, controller: Controller) {
        if let Some(slot) = self.controllers.get_mut(port) {
            *slot = controller;
            self.update_inputs();
        }
    }

    pub fn set_switches(&mut self, switches: Switches) {
        self.switches = switches;
        self.update_inputs();
    }

    pub fn switches(&self) -> Switches {
        self.switches
    }

    /// Whether the program chose the 7800's video chip. The BIOS turns it off
    /// for cartridges without a valid signature, which it takes for 2600 games.
    pub fn maria_enabled(&self) -> bool {
        self.inptctrl & inptctrl::MARIA_ENABLE != 0
    }

    /// Button lines at the TIA's inputs INPT0-5
    fn read_tia(&self, addr: u16) -> u8 {
        let input = match addr & 0x0F {
            n @ 8..=13 => n as usize - 8,
            _ => return 0,
        };
        let port = if input < 4 { input / 2 } else { input - 4 };
        let kind = self.controller_kind(port);
        let c = self.controllers[port];
        let high = match kind {
            ControllerKind::Paddles if input >= 4 => true,
            ControllerKind::Paddles | ControllerKind::Keypad => self.inputs.read(input),
            ControllerKind::LightGun => input >= 4 && !self.sees_light(port),
            kind if kind.rolls() => {
                input >= 4 && !(self.roller[port].button || c.buttons.contains(&true))
            }
            _ if input < 4 => c.buttons[1 - input % 2],
            _ => {
                let one_button = self.riot.port_b_output() & [0x04, 0x10][port] != 0;
                !(one_button && c.buttons.contains(&true))
            }
        };
        if high {
            0x80
        } else {
            0
        }
    }

    fn pokey_register(&self, addr: u16) -> Option<u8> {
        self.memory.cartridge.as_ref()?.pokey_register(addr)
    }

    /// Read without side effects or time passing.
    pub fn peek(&self, addr: u16) -> u8 {
        let device = decode(addr);
        match device {
            // The TIA drives two data lines, or one for the inputs, and MARIA
            // one. The others keep the last value on the bus.
            Device::Tia => {
                let open = if addr & 0x08 != 0 { 0x7F } else { 0x3F };
                self.read_tia(addr) | self.data_bus & open
            }
            Device::Maria => match self.maria.read(addr as u8) {
                Some(status) => status | self.data_bus & 0x7F,
                None => self.data_bus,
            },
            Device::RiotRegisters => self.riot.peek(addr as u8 & 0x1F),
            Device::RiotRam => self.riot.read_ram(addr as u8 & 0x7F),
            Device::Ram(_) | Device::Cartridge => {
                if let (Some(reg), Some(pokey)) = (self.pokey_register(addr), &self.pokey) {
                    return pokey.read(reg);
                }
                self.memory.read(device, addr).unwrap_or(self.data_bus)
            }
        }
    }

    fn access_write(&mut self, addr: u16, val: u8) {
        match decode(addr) {
            Device::Tia => {
                let reg = addr as u8 & 0x1F;
                if self.inptctrl & inptctrl::LOCK == 0 {
                    self.inptctrl = val;
                    self.memory.bios_mapped =
                        self.memory.bios.is_some() && val & inptctrl::CARTRIDGE == 0;
                }
                match reg {
                    0x01 => self.inputs.write_vblank(val),
                    0x15 | 0x16 => self.audio.write_control(reg as usize - 0x15, val),
                    0x17 | 0x18 => self.audio.write_frequency(reg as usize - 0x17, val),
                    0x19 | 0x1A => self.audio.write_volume(reg as usize - 0x19, val),
                    _ => {}
                }
            }
            Device::Maria => self.maria.write(addr as u8, val),
            Device::RiotRegisters => {
                self.riot.write(addr as u8 & 0x1F, val);
                if addr & 0x06 == 0 {
                    // Port A
                    if self.controller_kind(1) == ControllerKind::Joystick {
                        self.save_key.drive(self.riot.port_a_output());
                    }
                    self.update_inputs();
                }
            }
            Device::RiotRam => self.riot.write_ram(addr as u8 & 0x7F, val),
            Device::Ram(offset) => self.memory.ram[offset] = val,
            Device::Cartridge => {
                if let (Some(reg), Some(pokey)) = (self.pokey_register(addr), &mut self.pokey) {
                    pokey.write(reg, val);
                } else if let Some(cartridge) = &mut self.memory.cartridge {
                    cartridge.write(addr, val);
                }
                if let Some(high_score) = &mut self.memory.high_score {
                    high_score.write(addr, val);
                }
            }
        }
    }

    /// Let a CPU cycle pass. The RIOT and the cartridge get the CPU's clock,
    /// and so count a slow cycle as one. It keeps running while the CPU is
    /// stopped.
    fn run(&mut self, slow: bool) {
        self.riot.tick();
        if let Some(pokey) = &mut self.pokey {
            pokey.tick();
            if slow {
                pokey.stretch((SLOW_CYCLE - FAST_CYCLE) as f64 / FAST_CYCLE as f64);
            }
        }
        let clocks = if slow { SLOW_CYCLE } else { FAST_CYCLE };
        if self.analog_active {
            self.inputs.advance((clocks / 2) as f32);
        }
        for _ in 0..clocks / 2 {
            self.maria.step();
            // The TIA runs at half the speed, on its own line counter
            self.audio.tick(self.tia_clock);
            self.tia_clock += 1;
            if self.tia_clock == TIA_LINE_CLOCKS {
                self.tia_clock = 0;
                let moved = [self.roller[0].advance(), self.roller[1].advance()];
                if (0..2).any(|port| moved[port] && self.controller_kind(port).rolls()) {
                    self.update_inputs();
                }
            }
            self.half_cycle = !self.half_cycle;
            if !self.half_cycle {
                self.audio.advance(2);
                self.cycles += 1;
            }
        }
        self.nmi_pending |= self.maria.take_nmi();
    }

    /// One CPU cycle, after the time that others need the bus.
    fn cpu_cycle(&mut self, addr: u16, write: Option<u8>) -> u8 {
        let device = decode(addr);
        let slow = matches!(
            device,
            Device::Tia | Device::RiotRegisters | Device::RiotRam
        );
        loop {
            if self.maria.dma_due(self.slow_cycle) {
                let (memory, bus) = (&self.memory, self.data_bus);
                self.maria.run_dma(self.slow_cycle, slow, |addr| {
                    memory.read(decode(addr), addr).unwrap_or(bus)
                });
            }
            if !self.maria.stops_cpu(write.is_some()) {
                break;
            }
            self.run(false);
            self.slow_cycle = false;
            // A stopped CPU keeps sampling the interrupt line
            self.nmi_history |= self.nmi_pending as u8;
        }

        self.run(slow);
        self.slow_cycle = slow;
        match write {
            Some(val) => {
                self.data_bus = val;
                self.access_write(addr, val);
            }
            None => {
                self.data_bus = match device {
                    Device::RiotRegisters => self.riot.read(addr as u8 & 0x1F),
                    _ => self.peek(addr),
                }
            }
        }
        self.nmi_history = self.nmi_history << 1 | self.nmi_pending as u8;
        self.data_bus
    }

    /// Take the interrupt that the CPU saw `cycles_ago` cycles before the end
    /// of the instruction, if any.
    pub fn take_nmi(&mut self, cycles_ago: u8) -> bool {
        let seen = self.nmi_pending && self.nmi_history >> cycles_ago & 1 != 0;
        if seen {
            self.nmi_pending = false;
            self.nmi_history = 0;
        }
        seen
    }

    /// Mix the sound of the TIA and the cartridge.
    pub fn take_samples(&mut self, count: usize) -> Vec<i16> {
        let mut samples = self.audio.take_samples(count);
        if let Some(pokey) = &mut self.pokey {
            for (sample, extra) in samples.iter_mut().zip(pokey.take_samples(count)) {
                *sample = sample.saturating_add(extra);
            }
        }
        samples
    }

    /// Whether a saved state can continue with what is mounted
    fn accepts(&self, state: &Hardware) -> bool {
        let cartridges_fit = match (&self.memory.cartridge, &state.memory.cartridge) {
            (Some(own), Some(saved)) => own.fits(saved),
            (None, None) => true,
            _ => false,
        };
        cartridges_fit
            && self.pokey.is_some() == state.pokey.is_some()
            && self.maria.standard() == state.maria.standard()
            && state.memory.ram.len() == RAM_SIZE
            && (!state.memory.bios_mapped || self.memory.bios.is_some())
    }

    /// Take over what is not part of saved states.
    fn restore_media(&mut self, old: &mut Hardware) {
        self.memory.bios = old.memory.bios.take();
        self.memory.high_score = old.memory.high_score.take();
        self.save_key.take_contents(&mut old.save_key);
        if let (Some(new), Some(old)) = (&mut self.memory.cartridge, &mut old.memory.cartridge) {
            new.restore_rom(old);
        }
        self.controllers = old.controllers;
        self.switches = old.switches;
        self.light_gun = old.light_gun;
        self.roller = old.roller;
        self.chosen_kind = old.chosen_kind;
        self.update_inputs();
    }
}

/// The CPU's view of the console
#[derive(Debug)]
pub struct Atari7800Bus {
    hardware: RefCell<Hardware>,
}

impl Atari7800Bus {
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

    /// Continue from a saved state, keeping the mounted media. Returns `false`
    /// if the state is for another cartridge.
    pub fn restore(&mut self, mut state: Hardware) -> bool {
        let current = self.hardware.get_mut();
        if !current.accepts(&state) {
            return false;
        }
        state.restore_media(current);
        *current = state;
        true
    }
}

impl Memory6502 for Atari7800Bus {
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

    #[test]
    fn memory_map() {
        let mut b = Atari7800Bus::new();
        b.write(0x0040, 0x12);
        b.write(0x21FF, 0x34);
        assert_eq!((b.read(0x2040), b.read(0x01FF)), (0x12, 0x34));
        b.write(0x1800, 0x56);
        b.write(0x27FF, 0x78);
        assert_eq!((b.read(0x1800), b.read(0x27FF)), (0x56, 0x78));
        b.write(0x0480, 0x9A);
        assert_eq!(b.read(0x0580), 0x9A);
        b.write(0x0281, 0xF0);
        assert_eq!(b.read(0x0381), 0xF0);
        // MARIA is mirrored in the first four pages
        b.write(0x0321, 0x1F);
        assert_eq!(b.hardware().maria.colors()[1], 0x1F);
        assert_eq!(decode(0x0240), Device::Cartridge);
    }

    #[test]
    fn cycles_are_slower_for_tia_and_riot() {
        for (addr, clocks) in [(0x1800, 4), (0x0008, 6), (0x0284, 6), (0x0480, 6)] {
            let b = Atari7800Bus::new();
            b.read(addr);
            assert_eq!(b.hardware().maria.clock(), clocks, "{addr:04X}");
        }
    }

    /// The RIOT has the CPU's clock, also while the CPU is stopped.
    #[test]
    fn the_timer_counts_cpu_cycles() {
        for (addr, clocks) in [(0x1800, 100 * 4), (0x0480, 100 * 6)] {
            let mut b = Atari7800Bus::new();
            b.write(0x0294, 200);
            let start = b.hardware().maria.clock() + 454 * b.hardware().maria.line();
            (0..100).for_each(|_| _ = b.read(addr));
            let end = b.hardware().maria.clock() + 454 * b.hardware().maria.line();
            assert_eq!((end - start, b.peek(0x0284)), (clocks, 100), "{addr:04X}");
        }
        let mut b = Atari7800Bus::new();
        b.read(0x1800);
        b.write(0x24, 0);
        b.write(0x0294, 200);
        b.read(0x1800);
        let clocks = 454 * b.hardware().maria.line() + b.hardware().maria.clock() - 14;
        assert_eq!(200 - b.peek(0x0284) as u16, clocks / 4);
    }

    #[test]
    fn open_data_lines_keep_the_last_value() {
        let mut b = Atari7800Bus::new();
        b.write(0x1800, 0x55);
        b.read(0x1800);
        assert_eq!(b.read(0x24), 0x55);
        assert_eq!(b.read(0x28) & 0x7F, 0x55);
        assert_eq!(b.read(0x08) & 0x7F, 0x55);
    }

    #[test]
    fn wsync_waits_for_the_next_line() {
        let mut b = Atari7800Bus::new();
        b.write(0x24, 0);
        b.write(0x1800, 0);
        assert_eq!(b.hardware().maria.line(), 0);
        b.read(0x1800);
        assert_eq!(b.hardware().maria.line(), 1);
        assert!(b.hardware().maria.clock() <= 8);
    }

    #[test]
    fn dma_stops_the_cpu() {
        let mut b = Atari7800Bus::new();
        b.write(0x2C, 0x18);
        b.write(0x3C, 0x40);
        let cycles_in_line = |b: &Atari7800Bus, line: u16| {
            while b.hardware().maria.line() != line {
                b.read(0x1800);
            }
            let mut n = 0;
            while b.hardware().maria.line() == line {
                b.read(0x1800);
                n += 1;
            }
            n
        };
        assert!((113..=114).contains(&cycles_in_line(&b, 10)));
        // 22 clocks for an empty display list at the end of a zone
        assert!((107..=109).contains(&cycles_in_line(&b, 100)));
    }

    /// Reproduce the disputed timing in #1090. The expected read result
    /// reflects Hemulator's current policy, not a confirmed hardware result.
    #[test]
    fn dma_delayed_register_read_probe() {
        for addr in [0x0284, 0x28] {
            let mut b = Atari7800Bus::new();
            b.write(0x2C, 0x18);
            b.write(0x3C, 0x40);
            while !b.hardware().maria.dma_due(false) {
                b.read(0x1800);
            }
            let h = b.hardware_mut();
            h.riot.write(0x14, 200);
            h.data_bus = 0xA5;
            let start = h.cycles;
            let before = h.peek(addr);
            let actual = h.cpu_cycle(addr, None);
            let elapsed = h.cycles - start;
            assert!(elapsed > 2, "DMA must delay the read: {elapsed}");
            assert_eq!(
                actual,
                if addr == 0x0284 {
                    h.riot.peek(4)
                } else {
                    h.maria.read(0x28).unwrap() | 0x25
                }
            );
            assert_ne!(actual, 0xA5);
            println!("{addr:04X}: bus=A5 before={before:02X} after={actual:02X}, elapsed={elapsed} cycles");
        }
    }

    #[test]
    fn buttons() {
        let mut b = Atari7800Bus::new();
        let pressed = Controller {
            left: true,
            buttons: [true, false],
            ..Default::default()
        };
        b.hardware_mut().set_controller(0, pressed);
        let read = |b: &Atari7800Bus| [8, 9, 10, 11, 12, 13].map(|a| b.read(a) >> 7);
        assert_eq!(read(&b), [0, 1, 0, 0, 0, 1]);
        assert_eq!(b.read(0x0280), 0xBF);
        // Two-button mode
        b.write(0x0283, 0x14);
        b.write(0x0282, 0x00);
        assert_eq!(read(&b), [0, 1, 0, 0, 1, 1]);
    }

    #[test]
    fn light_gun() {
        let mut b = Atari7800Bus::new();
        let gun = LightGun {
            aim: Some([0.5, 0.5]),
            trigger: true,
        };
        b.hardware_mut().set_light_gun(0, gun);
        assert_eq!(b.read(0x0280), 0xFF, "not plugged in");
        b.hardware_mut()
            .choose_controller(0, Some(ControllerKind::LightGun));
        assert_eq!(b.read(0x0280), 0xEF);
        // The beam position at which the light comes
        while b.read(0x0C) & 0x80 != 0 {}
        let (line, clock) = b.hardware().maria.beam();
        assert_eq!(line, 120.0);
        assert!((106.0..120.0).contains(&clock), "{clock}");
        b.hardware_mut().set_light_gun(0, LightGun::default());
        for _ in 0..40_000 {
            assert!(b.read(0x0C) & 0x80 != 0);
        }
    }

    #[test]
    fn trackball_rolls_during_the_frame() {
        let mut b = Atari7800Bus::new();
        b.hardware_mut()
            .choose_controller(0, Some(ControllerKind::TrakBall));
        assert_eq!(b.read(0x0C) & 0x80, 0x80);
        b.hardware_mut().roll(0, [10.0, 0.0], true);
        let motion: Vec<u8> = (0..40_000).map(|_| b.read(0x0280) >> 5 & 1).collect();
        let steps = motion.windows(2).filter(|pair| pair[0] != pair[1]).count();
        assert_eq!(steps, 10);
        assert_eq!(b.read(0x0280) & 0x10, 0x10, "to the right");
        assert_eq!(b.read(0x0C) & 0x80, 0);
    }

    #[test]
    fn both_ports_controller_lines() {
        for port in 0..2 {
            let mut b = Atari7800Bus::new();
            let shift = (1 - port) * 4;
            let digital = 12 + port as u16;
            let h = b.hardware_mut();
            h.set_controller(
                port,
                Controller {
                    up: true,
                    buttons: [true, false],
                    paddle_buttons: [true, false],
                    ..Default::default()
                },
            );
            assert_eq!(b.peek(0x280) >> shift & 15, 14);
            assert_eq!(b.peek(digital) & 0x80, 0);
            b.hardware_mut()
                .choose_controller(port, Some(ControllerKind::Paddles));
            assert_eq!(b.peek(0x280) >> shift & 15, 7);
            assert_eq!(b.peek(digital) & 0x80, 0x80);
            for kind in [
                ControllerKind::Driving,
                ControllerKind::TrakBall,
                ControllerKind::AtariMouse,
                ControllerKind::AmigaMouse,
            ] {
                let h = b.hardware_mut();
                h.choose_controller(port, Some(kind));
                h.roll(port, [1.0, 0.0], true);
                assert_eq!(b.peek(digital) & 0x80, 0);
                assert_eq!(b.peek(8 + port as u16 * 2) & 0x80, 0);
            }
            let h = b.hardware_mut();
            h.choose_controller(port, Some(ControllerKind::LightGun));
            h.set_light_gun(
                port,
                LightGun {
                    aim: None,
                    trigger: true,
                },
            );
            assert_eq!(b.peek(0x280) >> shift & 15, 14);
            assert_eq!(b.peek(digital) & 0x80, 0x80);
        }
    }

    #[test]
    fn old_hardware_state_without_input_ports_still_loads() {
        let old = Hardware::new();
        let mut value = serde_json::to_value(&old).unwrap();
        value.as_object_mut().unwrap().remove("inputs");
        let mut restored: Hardware = serde_json::from_value(value).unwrap();
        restored.restore_media(&mut old.clone());
        assert_eq!(restored.peek(0x280), 0xFF);
        assert_eq!(restored.read_tia(0x0C), 0x80);
    }

    #[test]
    fn bios_is_replaced_by_the_cartridge_until_power_off() {
        let mut b = Atari7800Bus::new();
        let h = b.hardware_mut();
        h.memory.bios = Some(vec![0xB1; 0x1000]);
        h.memory.cartridge = Some(Cartridge::new(&[0xCA; 0x8000]).unwrap());
        h.reset();
        assert_eq!((b.read(0xFFFC), b.read(0xEFFF)), (0xB1, 0xCA));
        b.write(0x01, inptctrl::MARIA_ENABLE | inptctrl::CARTRIDGE);
        assert_eq!(b.read(0xFFFC), 0xCA);
        b.write(0x01, inptctrl::MARIA_ENABLE);
        assert_eq!(b.read(0xFFFC), 0xB1);
        b.write(0x01, inptctrl::CARTRIDGE | inptctrl::LOCK);
        b.write(0x01, 0);
        assert_eq!(b.read(0xFFFC), 0xCA);
        assert!(!b.hardware().maria_enabled());
        b.hardware_mut().reset();
        assert_eq!(b.read(0xFFFC), 0xB1);
    }

    #[test]
    fn ntsc_bios_does_not_start_a_pal_game() {
        let mut b = Atari7800Bus::new();
        let h = b.hardware_mut();
        h.memory.cartridge = Some(Cartridge::new_european(&[0xCA; 0x8000]).unwrap());
        h.memory.bios = Some(vec![0xB1; 0x1000]);
        h.reset();
        assert_eq!(b.read(0xFFFC), 0xCA);
        assert!(b.hardware().maria_enabled());
        // The PAL BIOS does
        b.hardware_mut().memory.bios = Some(vec![0xB1; 0x4000]);
        b.hardware_mut().reset();
        assert_eq!(b.read(0xFFFC), 0xB1);
    }
}

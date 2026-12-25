//! SG-1000 and SC-3000 memory and I/O bus
//!
//! Memory map:
//! - 0x0000-0xBFFF: Cartridge (see [`crate::cartridge`])
//! - 0xC000-0xFFFF: Work RAM, repeated: 1 KB (SG-1000) or 2 KB (SC-3000)
//!
//! I/O ports of the SG-1000:
//! - 0x40-0x7F: PSG (SN76489)
//! - 0x80-0xBF: VDP (even = data, odd = control/status)
//! - 0xC0-0xFF: Joysticks (even = port A, odd = port B)
//!
//! The SC-3000 enables each chip with one address line that must be low, so ports
//! can reach several chips at once:
//! - A7: PSG, officially 0x7F
//! - A6: VDP, officially 0xBE-0xBF
//! - A5: PPI (8255), officially 0xDC-0xDF
//!
//! Port A and B carry the same signals on both machines: the joysticks, and on the
//! SC-3000 also the keyboard row selected with PPI port C.

use crate::cartridge::{work_ram_size, Cartridge};
use crate::keyboard::Keyboard;
use crate::psg::Sg1000Psg;
use crate::system::Model;
use crate::tape::Recorder;
use emu_core::cpu_z80::MemoryZ80;
use emu_core::logging::{log, LogCategory, LogLevel};
use emu_core::ppi_8255::{Port, Ppi8255};
use emu_core::tms9918a::Tms9918a;
use serde::Deserialize;
use std::cell::RefCell;
use std::rc::Rc;

/// Bits of a joystick state, see [`Sg1000Memory::set_controller`]
pub mod buttons {
    pub const UP: u8 = 0x01;
    pub const DOWN: u8 = 0x02;
    pub const LEFT: u8 = 0x04;
    pub const RIGHT: u8 = 0x08;
    pub const FIRE_LEFT: u8 = 0x10;
    pub const FIRE_RIGHT: u8 = 0x20;
}

/// Signal of the PPI port C bit that drives the cassette output
const TAPE_OUT: u8 = 0x10;
/// Keyboard row with the joysticks
const JOYSTICK_ROW: u8 = 7;

/// Memory, I/O devices and the bus between them
pub struct Sg1000Memory {
    model: Model,
    ram: Vec<u8>,
    pub(crate) cartridge: Option<Cartridge>,

    // Shared components
    vdp: Rc<RefCell<Tms9918a>>,
    psg: Rc<RefCell<Sg1000Psg>>,

    // SC-3000
    ppi: Ppi8255,
    pub(crate) keyboard: Keyboard,
    pub(crate) recorder: Recorder,

    /// Pressed joystick buttons (see [`buttons`]), active high
    controllers: [u8; 2],
    /// CPU cycle counter, for the timing of the tape
    pub(crate) now: u64,
    /// Cycles that the sound chip has held the CPU
    wait_states: u32,
}

impl Sg1000Memory {
    /// Create a bus without a cartridge
    pub fn new(model: Model, vdp: Rc<RefCell<Tms9918a>>, psg: Rc<RefCell<Sg1000Psg>>) -> Self {
        Self {
            model,
            ram: vec![0; model.work_ram()],
            cartridge: None,
            vdp,
            psg,
            ppi: Ppi8255::new(),
            keyboard: Keyboard::default(),
            recorder: Recorder::default(),
            controllers: [0; 2],
            now: 0,
            wait_states: 0,
        }
    }

    /// Insert a cartridge, or remove it with `None`
    pub fn set_cartridge(&mut self, rom: Option<Vec<u8>>) {
        let built_in = self.model.work_ram();
        let size = rom
            .as_deref()
            .map_or(built_in, |rom| work_ram_size(rom, built_in));
        self.ram = vec![0; size];
        self.cartridge = rom.map(|rom| Cartridge::new(rom, self.model == Model::Sc3000));
    }

    pub fn reset(&mut self) {
        self.ram.fill(0);
        if let Some(cartridge) = &mut self.cartridge {
            cartridge.reset();
        }
        self.ppi = Ppi8255::new();
        self.recorder.reset();
        self.now = 0;
    }

    /// Size of the work RAM in bytes
    pub fn work_ram_len(&self) -> usize {
        self.ram.len()
    }

    /// Set the pressed buttons (see [`buttons`]) of joystick 0 or 1
    pub fn set_controller(&mut self, port: usize, pressed: u8) {
        if let Some(controller) = self.controllers.get_mut(port) {
            *controller = pressed;
        }
    }

    /// Joystick lines, active low: bits 0-5 joystick 1, 6-11 joystick 2
    fn joystick_lines(&self) -> u16 {
        let pressed = |i: usize| (self.controllers[i] & 0x3F) as u16;
        0x0FFF & !(pressed(0) | pressed(1) << 6)
    }

    /// Levels of the 12 input lines, from the joysticks or a keyboard row
    fn input_lines(&self) -> u16 {
        if self.model == Model::Sg1000 {
            return self.joystick_lines();
        }
        match self.ppi.output(Port::C) & 7 {
            JOYSTICK_ROW => self.joystick_lines(),
            row => self.keyboard.row(row),
        }
    }

    /// Port A: input lines 0-7
    fn read_port_a(&self) -> u8 {
        self.input_lines() as u8
    }

    /// Port B: input lines 8-11. The upper bits are /CONT from the cartridge slot
    /// and FAULT and BUSY from the printer, all pulled up, and the tape signal.
    fn read_port_b(&mut self) -> u8 {
        let tape = match self.model {
            Model::Sg1000 => true, // not connected
            Model::Sc3000 => self.recorder.read(self.now),
        };
        (self.input_lines() >> 8) as u8 | 0x70 | (tape as u8) << 7
    }

    fn read_ppi(&mut self, port: u8) -> u8 {
        match port & 3 {
            0 => {
                let pins = self.read_port_a();
                self.ppi.read(Port::A, pins)
            }
            1 => {
                let pins = self.read_port_b();
                self.ppi.read(Port::B, pins)
            }
            2 => self.ppi.output(Port::C),
            _ => 0xFF, // the control register cannot be read
        }
    }

    fn write_ppi(&mut self, port: u8, value: u8) {
        self.ppi.write(port & 3, value);
        let level = self.ppi.output(Port::C) & TAPE_OUT != 0;
        self.recorder.write(level, self.now);
    }

    fn read_vdp(&mut self, port: u8) -> u8 {
        let mut vdp = self.vdp.borrow_mut();
        if port & 1 == 0 {
            vdp.read_data()
        } else {
            vdp.read_status()
        }
    }

    fn write_vdp(&mut self, port: u8, value: u8) {
        let mut vdp = self.vdp.borrow_mut();
        if port & 1 == 0 {
            vdp.write_data(value)
        } else {
            vdp.write_control(value)
        }
    }

    /// Get state for save state
    pub fn get_state(&self) -> serde_json::Value {
        serde_json::json!({
            "ram": self.ram,
            "cartridge": self.cartridge.as_ref().map(Cartridge::state),
            "ppi": self.ppi,
            "tape": self.recorder.state(),
        })
    }

    /// Set state from save state
    pub fn set_state(&mut self, state: &serde_json::Value) -> Result<(), serde_json::Error> {
        if let Some(ram) = state.get("ram") {
            let ram = Vec::<u8>::deserialize(ram)?;
            for (cell, value) in self.ram.iter_mut().zip(ram) {
                *cell = value;
            }
        }
        // States from before these parts were emulated do not have them
        if let Some(cartridge_state) = state.get("cartridge").filter(|s| !s.is_null()) {
            let cartridge_state = Deserialize::deserialize(cartridge_state)?;
            if let Some(cartridge) = &mut self.cartridge {
                cartridge.set_state(cartridge_state);
            }
        }
        if let Some(ppi) = state.get("ppi") {
            self.ppi = Deserialize::deserialize(ppi)?;
        }
        if let Some(tape) = state.get("tape") {
            self.recorder.set_state(tape)?;
        }
        Ok(())
    }
}

impl Sg1000Memory {
    /// What the CPU would read at an address
    pub fn peek(&self, addr: u16) -> u8 {
        if let Some(value) = self.cartridge.as_ref().and_then(|c| c.read(addr)) {
            value
        } else if addr >= 0xC000 {
            self.ram[addr as usize % self.ram.len()]
        } else {
            0xFF
        }
    }

    fn write_psg(&mut self, value: u8) {
        let mut psg = self.psg.borrow_mut();
        psg.write(value);
        self.wait_states += psg.clocks_to_ready();
    }
}

impl MemoryZ80 for Sg1000Memory {
    fn read(&mut self, addr: u16) -> u8 {
        self.peek(addr)
    }

    fn write(&mut self, addr: u16, value: u8) {
        let taken = self
            .cartridge
            .as_mut()
            .is_some_and(|c| c.write(addr, value));
        if !taken && addr >= 0xC000 {
            let size = self.ram.len();
            self.ram[addr as usize % size] = value;
        }
    }

    fn io_read(&mut self, port: u16) -> u8 {
        // Only the lower address lines are connected
        let port = port as u8;
        match self.model {
            Model::Sg1000 => match port {
                0x80..=0xBF => self.read_vdp(port),
                0xC0..=0xFF if port & 1 == 0 => self.read_port_a(),
                0xC0..=0xFF => self.read_port_b(),
                _ => unmapped_read(port),
            },
            Model::Sc3000 => {
                // The PPI wins if both chips drive the bus
                let vdp = (port & 0x40 == 0).then(|| self.read_vdp(port));
                let ppi = (port & 0x20 == 0).then(|| self.read_ppi(port));
                ppi.or(vdp).unwrap_or_else(|| unmapped_read(port))
            }
        }
    }

    fn take_wait_states(&mut self) -> u32 {
        std::mem::take(&mut self.wait_states)
    }

    fn io_write(&mut self, port: u16, value: u8) {
        // Only the lower address lines are connected
        let port = port as u8;
        match self.model {
            Model::Sg1000 => match port {
                0x40..=0x7F => self.write_psg(value),
                0x80..=0xBF => self.write_vdp(port, value),
                _ => log(LogCategory::Bus, LogLevel::Debug, || {
                    format!("SG-1000: Write ${value:02X} to unmapped port ${port:02X}")
                }),
            },
            Model::Sc3000 => {
                if port & 0x80 == 0 {
                    self.write_psg(value);
                }
                if port & 0x40 == 0 {
                    self.write_vdp(port, value);
                }
                if port & 0x20 == 0 {
                    self.write_ppi(port, value);
                }
            }
        }
    }
}

fn unmapped_read(port: u8) -> u8 {
    log(LogCategory::Bus, LogLevel::Debug, || {
        format!("SG-1000: Read from unmapped port ${port:02X}")
    });
    0xFF
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::RefCell;
    use std::rc::Rc;

    fn create_bus(model: Model) -> Sg1000Memory {
        let vdp = Rc::new(RefCell::new(Tms9918a::new()));
        let psg = Rc::new(RefCell::new(Sg1000Psg::new()));
        let mut bus = Sg1000Memory::new(model, vdp, psg);
        bus.set_cartridge(Some(vec![0; 0x8000]));
        bus
    }

    fn create_test_bus() -> Sg1000Memory {
        create_bus(Model::Sg1000)
    }

    #[test]
    fn test_psg_mirroring() {
        // PSG should be accessible on all ports 0x40-0x7F
        let mut bus = create_test_bus();

        // Get initial PSG state
        let initial_state = bus.psg.borrow().get_state();

        // Write to different PSG ports - all should write to the same PSG
        bus.io_write(0x40, 0x80); // Tone 0 frequency low
        bus.io_write(0x50, 0x81); // Tone 0 frequency high
        bus.io_write(0x60, 0x90); // Tone 0 attenuation
        bus.io_write(0x7F, 0xBF); // Noise attenuation

        // PSG state should have changed after writes
        let updated_state = bus.psg.borrow().get_state();
        assert_ne!(
            initial_state, updated_state,
            "PSG state should change after writes through mirrored ports"
        );

        // Write through unmapped port should not affect PSG
        let state_before = bus.psg.borrow().get_state();
        bus.io_write(0x3F, 0xFF); // Port before PSG range
        let state_after = bus.psg.borrow().get_state();
        assert_eq!(
            state_before, state_after,
            "PSG state should not change from writes to unmapped ports"
        );
    }

    #[test]
    fn test_vdp_data_mirroring() {
        // VDP data should be accessible on all even ports 0x80-0xBF
        // (0xC0+ is reserved for controllers and takes priority)
        let mut bus = create_test_bus();

        // Write the same byte through different even VDP data ports in the VDP range
        bus.io_write(0x80, 0x55);
        bus.io_write(0x82, 0x55);
        bus.io_write(0xA0, 0x55);
        bus.io_write(0xBE, 0x55);

        // All writes should have been accepted and VDP VRAM should have changed
        let vdp_state = bus.vdp.borrow().get_state();
        let vram = vdp_state.get("vram").unwrap().as_array().unwrap();
        assert!(!vram.is_empty(), "VDP VRAM should exist after data writes");

        // Set VRAM read address 0x0000 through a mirrored control port
        bus.io_write(0x81, 0x00);
        bus.io_write(0xBF, 0x00);

        // Reading from even ports in VDP range should return mirrored VDP data
        let data1 = bus.io_read(0x80);
        let data2 = bus.io_read(0xA0);
        let data3 = bus.io_read(0xBE);

        // All mirrored ports should read from the same underlying VDP data register
        assert_eq!(
            data1, data2,
            "Even ports should mirror the same VDP data register"
        );
        assert_eq!(
            data1, data3,
            "Even ports should mirror the same VDP data register"
        );
    }

    #[test]
    fn test_vdp_control_mirroring() {
        // VDP control should be accessible on all odd ports 0x80-0xBF
        // (0xC0+ is reserved for controllers and takes priority)
        let mut bus = create_test_bus();

        // Get initial VDP state
        let initial_state = bus.vdp.borrow().get_state();

        // Write to different odd VDP control ports in the VDP range
        bus.io_write(0x81, 0x00);
        bus.io_write(0x83, 0x80);
        bus.io_write(0xA1, 0xC0);
        bus.io_write(0xBF, 0xE0);

        // VDP registers should have changed after control writes
        let updated_state = bus.vdp.borrow().get_state();
        assert_ne!(
            initial_state, updated_state,
            "VDP state should change after control writes through mirrored ports"
        );

        // Reading from odd ports in the VDP range should return mirrored VDP status
        let status1 = bus.io_read(0x81);
        let status2 = bus.io_read(0xA1);
        let status3 = bus.io_read(0xBF);

        // All mirrored ports should read from the same underlying VDP status register
        assert_eq!(
            status1, status2,
            "Odd ports should mirror the same VDP status register"
        );
        assert_eq!(
            status1, status3,
            "Odd ports should mirror the same VDP status register"
        );
    }

    #[test]
    fn test_joystick_lines() {
        for (model, mirror) in [(Model::Sg1000, 0xC0), (Model::Sc3000, 0xD0)] {
            let mut bus = create_bus(model);
            if model == Model::Sc3000 {
                bus.io_write(0xDF, 0x92);
                bus.io_write(0xDE, 0x07);
            }
            let tape = if model == Model::Sc3000 { 0x00 } else { 0x80 };
            assert_eq!(bus.io_read(0xDC), 0xFF);
            assert_eq!(bus.io_read(0xDD), 0x7F | tape);

            bus.set_controller(0, buttons::LEFT | buttons::FIRE_RIGHT);
            bus.set_controller(1, buttons::UP | buttons::RIGHT | buttons::FIRE_LEFT);
            assert_eq!(bus.io_read(0xDC), !(0x04 | 0x20 | 0x40));
            assert_eq!(bus.io_read(0xDD), (0x7F & !(0x02 | 0x04)) | tape);
            assert_eq!(bus.io_read(mirror), !(0x04 | 0x20 | 0x40));
        }
    }

    #[test]
    fn test_keyboard_rows() {
        let mut bus = create_bus(Model::Sc3000);
        bus.set_controller(0, buttons::UP);
        bus.keyboard.key_event(37, true); // 8: row 0, column 8
        bus.io_write(0xDF, 0x92);
        bus.io_write(0xDE, 0x00);
        assert_eq!(bus.io_read(0xDC), 0xFF);
        assert_eq!(bus.io_read(0xDD) & 0x0F, 0x0E);
        bus.io_write(0xDE, 0x07);
        assert_eq!(bus.io_read(0xDC), 0xFE);
        assert_eq!(bus.io_read(0xDE), 0x07);
        assert_eq!(bus.io_read(0xDF), 0xFF);
    }

    #[test]
    fn test_sc3000_port_enables_overlap() {
        // Port $00 has A7, A6 and A5 low: PSG, VDP and PPI all take the write
        let mut bus = create_bus(Model::Sc3000);
        let psg_before = bus.psg.borrow().get_state();
        bus.io_write(0x02, 0x9F & 0x90);
        assert_ne!(bus.psg.borrow().get_state(), psg_before);
        assert_eq!(bus.vdp.borrow().get_state()["vram"][0], 0x90);
        // Only the VDP answers on $A0-$BF and nothing on $E0-$FF
        bus.io_write(0xBF, 0x00);
        bus.io_write(0xBF, 0x00);
        assert_eq!(bus.io_read(0xBE), 0x90);
        assert_eq!(bus.io_read(0xE0), 0xFF);
    }

    #[test]
    fn test_work_ram_mirrors() {
        for (model, size) in [(Model::Sg1000, 0x400u16), (Model::Sc3000, 0x800)] {
            let mut bus = create_bus(model);
            bus.set_cartridge(None);
            bus.write(0xC000, 0x5A);
            assert_eq!(bus.read(0xC000 + size), 0x5A);
            assert_eq!(bus.read(0xC000 + size / 2), 0x00);
            assert_eq!(bus.read(0x8000), 0xFF);
        }
    }

    #[test]
    fn test_vdp_below_controller_range() {
        // VDP should still work in 0x80-0xBF range (before controller priority)
        let mut bus = create_test_bus();

        // These should access VDP, not controllers
        bus.io_write(0x80, 0x12); // VDP data
        bus.io_write(0x81, 0x80); // VDP control
        bus.io_write(0xBE, 0x34); // VDP data
        bus.io_write(0xBF, 0xC0); // VDP control

        // Reading should return VDP values
        let _data = bus.io_read(0x80); // VDP data
        let _status = bus.io_read(0x81); // VDP status
    }

    #[test]
    fn test_unmapped_ports() {
        // Ports outside the defined ranges should return 0xFF
        let mut bus = create_test_bus();

        // Read from unmapped ports
        assert_eq!(bus.io_read(0x00), 0xFF);
        assert_eq!(bus.io_read(0x3F), 0xFF);

        // Writes to unmapped ports should not crash
        bus.io_write(0x00, 0x12);
        bus.io_write(0x3F, 0x34);
    }
}

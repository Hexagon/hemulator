//! TIA input ports: four that can be discharged (INPT0-3) and two with
//! latches (INPT4-5).

use serde::{Deserialize, Serialize};

/// What is connected to one of the pins INPT0-INPT3
#[derive(Debug, Clone, Copy, PartialEq, Default, Serialize, Deserialize)]
pub enum AnalogPin {
    /// Nothing: the capacitor never charges
    #[default]
    Open,
    /// Pulled to ground
    Low,
    /// Connected to +5 V
    High,
    /// A 1 megohm potentiometer to +5 V at this fraction of its range
    Pot(f32),
}

/// Color clocks until a pin reads high through a potentiometer at full
/// resistance (380 scanlines), and through the series resistor alone.
const FULL_CHARGE: f32 = 380.0 * 228.0;
const SERIES_RESISTANCE: f32 = 0.0018;

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct InputPorts {
    analog: [AnalogPin; 4],
    /// Charge of each capacitor, 1.0 = reads high
    charge: [f32; 4],
    /// VBLANK D7: discharge the capacitors
    dumped: bool,
    /// VBLANK D6: latch INPT4-5
    latching: bool,
    /// Levels of the INPT4-5 pins, and of their latches
    digital: [bool; 2],
    latches: [bool; 2],
}

impl InputPorts {
    pub fn new() -> Self {
        Self {
            digital: [true; 2],
            latches: [true; 2],
            ..Default::default()
        }
    }

    pub fn set_analog(&mut self, pin: usize, state: AnalogPin) {
        self.analog[pin] = state;
    }

    pub fn set_digital(&mut self, pin: usize, high: bool) {
        self.digital[pin] = high;
        if self.latching && !high {
            self.latches[pin] = false;
        }
    }

    pub fn write_vblank(&mut self, val: u8) {
        self.dumped = val & 0x80 != 0;
        let latching = val & 0x40 != 0;
        if latching && !self.latching {
            self.latches = self.digital;
        }
        self.latching = latching;
    }

    pub fn dumped(&self) -> bool {
        self.dumped
    }

    /// Let `clocks` color clocks pass.
    #[inline]
    pub fn advance(&mut self, clocks: f32) {
        for (pin, charge) in self.analog.iter().zip(&mut self.charge) {
            if self.dumped {
                *charge = 0.0;
                continue;
            }
            match *pin {
                AnalogPin::Open => {}
                AnalogPin::Low => *charge = 0.0,
                AnalogPin::High => *charge = 1.0,
                AnalogPin::Pot(position) => {
                    let resistance = (position + SERIES_RESISTANCE) / (1.0 + SERIES_RESISTANCE);
                    *charge += clocks / (FULL_CHARGE * resistance);
                }
            }
        }
    }

    /// Level of input port 0-5
    pub fn read(&self, port: usize) -> bool {
        match port {
            0..=3 => self.charge[port] >= 1.0,
            _ if self.latching => self.latches[port - 4],
            _ => self.digital[port - 4],
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn charge_lines(position: f32) -> u32 {
        let mut ports = InputPorts::new();
        ports.set_analog(1, AnalogPin::Pot(position));
        ports.write_vblank(0x80);
        ports.advance(3.0);
        assert!(!ports.read(1));
        ports.write_vblank(0);
        let mut lines = 0;
        while !ports.read(1) {
            ports.advance(228.0);
            lines += 1;
        }
        lines
    }

    #[test]
    fn pot_charge_time_is_proportional() {
        assert_eq!(charge_lines(0.0), 1);
        assert!((379..=381).contains(&charge_lines(1.0)));
        assert!((189..=192).contains(&charge_lines(0.5)));
    }

    #[test]
    fn dumped_ports_read_low() {
        let mut ports = InputPorts::new();
        ports.set_analog(0, AnalogPin::High);
        ports.advance(3.0);
        assert!(ports.read(0));
        ports.write_vblank(0x80);
        ports.advance(3.0);
        assert!(!ports.read(0));
    }

    #[test]
    fn latched_buttons_stay_pressed() {
        let mut ports = InputPorts::new();
        ports.set_digital(0, false);
        ports.set_digital(0, true);
        assert!(ports.read(4));
        ports.write_vblank(0x40);
        assert!(ports.read(4) && ports.read(5));
        ports.set_digital(0, false);
        ports.set_digital(0, true);
        assert!(!ports.read(4));
        assert!(ports.read(5));
        ports.write_vblank(0);
        assert!(ports.read(4));
    }
}

/// Paddle triggers pull the right and left direction pins low.
pub fn paddle_lines(buttons: [bool; 2]) -> u8 {
    0x0F & !((buttons[0] as u8) << 3 | (buttons[1] as u8) << 2)
}

/// Keys in row-major order, from the top left.
pub const KEY_LAYOUT: [char; 12] = ['1', '2', '3', '4', '5', '6', '7', '8', '9', '*', '0', '#'];

/// A selected (low) row pulls each pressed key's column low.
pub fn keypad_columns(keys: u16, driven: u8) -> [bool; 3] {
    std::array::from_fn(|column| {
        !(0..4).any(|row| driven >> row & 1 == 0 && keys >> (row * 3 + column) & 1 != 0)
    })
}

/// The TIA's analog pins for two paddles.
pub fn paddle_pins(positions: [f32; 2]) -> [AnalogPin; 2] {
    positions.map(|p| AnalogPin::Pot(p.clamp(0.0, 1.0)))
}

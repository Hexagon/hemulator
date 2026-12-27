//! Controllers that turn: the steering wheel (Expansion Module #2, for Turbo and Dukes
//! of Hazzard) and the Roller Controller, a trackball (Slither, Victory)
//!
//! A small step of the wheel gives a pulse on two lines of the controller port and an
//! interrupt of the CPU. The program reads from the lines in which direction the step
//! went, and counts. A trackball is one wheel for each axis, on the two ports.
//!
//! Source: MAME.

use emu_core::options::OptionValue;

/// CPU cycles from one pulse to the next at the highest speed: 1 ms
const PULSE_DISTANCE: u32 = 3580;
/// Cycles for which the lines show a pulse, and for which the CPU is interrupted
const PULSE: u32 = 1790;
const INTERRUPT: u32 = 40;
/// Steps that wait for their pulse. More are lost, or the wheel would turn on after
/// the hand stops.
const MOST_WAITING: f32 = 20.0;

/// What the player holds
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum ControllerKind {
    #[default]
    HandController,
    SteeringWheel,
    RollerController,
}

impl OptionValue for ControllerKind {
    fn choices() -> Vec<Self> {
        vec![
            Self::HandController,
            Self::SteeringWheel,
            Self::RollerController,
        ]
    }

    fn label(self) -> String {
        match self {
            Self::HandController => "Hand controller",
            Self::SteeringWheel => "Steering wheel",
            Self::RollerController => "Roller Controller",
        }
        .to_string()
    }
}

/// The wheel in one port
#[derive(Debug, Clone, Copy)]
pub struct Spinner {
    /// Steps without a pulse so far. To the right and down is positive.
    waiting: f32,
    /// Cycles since the last pulse began
    age: u32,
    is_positive: bool,
}

impl Default for Spinner {
    fn default() -> Self {
        Self {
            waiting: 0.0,
            age: PULSE_DISTANCE,
            is_positive: false,
        }
    }
}

impl Spinner {
    pub fn turn(&mut self, steps: f32) {
        self.waiting = (self.waiting + steps).clamp(-MOST_WAITING, MOST_WAITING);
    }

    /// Run for a number of CPU cycles.
    pub fn run(&mut self, cycles: u32) {
        self.age = (self.age + cycles).min(PULSE_DISTANCE);
        if self.age == PULSE_DISTANCE && self.waiting.abs() >= 1.0 {
            self.is_positive = self.waiting > 0.0;
            self.waiting -= self.waiting.signum();
            self.age = 0;
        }
    }

    pub fn interrupts(&self) -> bool {
        self.age < INTERRUPT
    }

    /// `lines` of the port in the joystick mode, with those of the wheel
    pub fn apply(&self, lines: u8) -> u8 {
        if self.age >= PULSE {
            lines & 0x7F
        } else if self.is_positive {
            lines & !0x10 | 0x80
        } else {
            lines & !0x30 | 0x80
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn each_step_is_a_pulse() {
        let mut spinner = Spinner::default();
        let mut count = |steps: f32| {
            spinner.turn(steps);
            let (mut pulses, mut before) = (0, false);
            for _ in 0..10 * PULSE_DISTANCE {
                spinner.run(1);
                let lines = spinner.apply(0x7F);
                let is_pulse = lines & 0x10 == 0;
                if is_pulse && !before {
                    assert!(spinner.interrupts());
                    pulses += if lines & 0x20 != 0 { 1 } else { -1 };
                }
                before = is_pulse;
            }
            pulses
        };
        assert_eq!([3.0, -4.0, 0.6, 0.6].map(&mut count), [3, -4, 0, 1]);
    }
}

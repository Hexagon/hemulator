//! The Paddle Control, a knob for the Japanese consoles (Alex Kidd: BMX Trial, Woody
//! Pop, Galactic Protector)
//!
//! It sends its position in two halves that take turns by themselves; the TR line says
//! which one is there. On a console sold elsewhere the games choose the half with the TH
//! line, although no paddle that listens to it is known. This one does.
//!
//! Source: MAME.

/// CPU cycles for which a half stays: an estimate
const CYCLES_PER_HALF: u32 = 100;

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Paddle {
    /// From 0.0 at the left end to 255.0 at the right one
    position: f32,
    pub button: bool,
    /// By time, the upper half is there.
    shows_upper: bool,
}

impl Default for Paddle {
    fn default() -> Self {
        Self {
            position: 128.0,
            button: false,
            shows_upper: false,
        }
    }
}

impl Paddle {
    pub fn turn(&mut self, steps: f32) {
        self.position = (self.position + steps).clamp(0.0, 255.0);
    }

    /// Set the time, in CPU cycles from the start of the picture.
    pub fn run_to(&mut self, cycle: u32) {
        self.shows_upper = !(cycle / CYCLES_PER_HALF).is_multiple_of(2);
    }

    /// Lines of the port, with the level of the TH line if the console drives it
    pub fn lines(&self, th: Option<bool>) -> u8 {
        let is_upper = th.unwrap_or(self.shows_upper);
        let position = self.position as u8;
        let half = if is_upper {
            position >> 4
        } else {
            position & 0x0F
        };
        0xC0 | (is_upper as u8) << 5 | (!self.button as u8) << 4 | half
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_halves_take_turns() {
        let mut paddle = Paddle::default();
        paddle.turn(35.0); // To $A3
        paddle.run_to(0);
        assert_eq!(paddle.lines(None), 0xD3);
        paddle.run_to(CYCLES_PER_HALF);
        assert_eq!(paddle.lines(None), 0xFA);
        assert_eq!(paddle.lines(Some(false)), 0xD3, "chosen by the console");
        paddle.button = true;
        assert_eq!(paddle.lines(None), 0xEA);
    }

    #[test]
    fn the_knob_has_ends() {
        let mut paddle = Paddle::default();
        paddle.turn(-1000.0);
        assert_eq!(paddle.lines(Some(false)) & 0xF, 0);
        paddle.turn(1000.0);
        assert_eq!(paddle.lines(Some(true)) & 0xF, 0xF);
    }
}

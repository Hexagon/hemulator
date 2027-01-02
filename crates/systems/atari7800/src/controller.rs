//! Joysticks and console switches.

use emu_core::rolling_ball::{BallKind, RollingBall, BALL_WRAP};
use serde::{Deserialize, Serialize};

/// The 7800's joystick with two buttons (Pro-Line, or the European pad). Games
/// for one button get both on the same line.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Controller {
    pub up: bool,
    pub down: bool,
    pub left: bool,
    pub right: bool,
    /// Left and right button. The left one is the main fire button.
    pub buttons: [bool; 2],
    pub paddles: [f32; 2],
    pub paddle_buttons: [bool; 2],
    /// Row-major keypad bits, as in emu_core::atari_input::KEY_LAYOUT.
    pub keys: u16,
}

impl Default for Controller {
    fn default() -> Self {
        Self {
            up: false,
            down: false,
            left: false,
            right: false,
            buttons: [false; 2],
            paddles: [0.5; 2],
            paddle_buttons: [false; 2],
            keys: 0,
        }
    }
}

impl Controller {
    /// Levels of the direction lines (0 = pressed): up, down, left, right from
    /// bit 0
    pub fn directions(&self) -> u8 {
        0x0F & !(self.up as u8
            | (self.down as u8) << 1
            | (self.left as u8) << 2
            | (self.right as u8) << 3)
    }
}

/// What is plugged into a port
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum ControllerKind {
    #[default]
    Joystick,
    /// Atari XG-1 light gun
    LightGun,
    /// Atari CX22 and CX80 Trak-Ball
    TrakBall,
    /// Driving controller of the Atari 2600: a dial without stops
    Driving,
    /// Mouse of the Atari ST
    AtariMouse,
    /// Mouse of the Commodore Amiga
    AmigaMouse,
    Paddles,
    Keypad,
}

impl ControllerKind {
    /// A78 Header Specification: https://7800.8bitdev.org/index.php/A78_Header_Specification
    pub fn from_header(number: u8) -> Self {
        match number {
            2 => Self::LightGun,
            3 => Self::Paddles,
            4 => Self::TrakBall,
            6 => Self::Driving,
            7 => Self::Keypad,
            8 => Self::AtariMouse,
            9 => Self::AmigaMouse,
            _ => Self::Joystick,
        }
    }

    fn ball(self) -> Option<BallKind> {
        match self {
            Self::TrakBall => Some(BallKind::TrakBall),
            Self::AtariMouse => Some(BallKind::AtariMouse),
            Self::AmigaMouse => Some(BallKind::AmigaMouse),
            _ => None,
        }
    }

    /// Whether the mouse turns or rolls it
    pub fn rolls(self) -> bool {
        self == Self::Driving || self.ball().is_some()
    }
}

impl emu_core::options::OptionValue for ControllerKind {
    fn choices() -> Vec<Self> {
        vec![
            Self::Joystick,
            Self::LightGun,
            Self::TrakBall,
            Self::Driving,
            Self::AtariMouse,
            Self::AmigaMouse,
            Self::Paddles,
            Self::Keypad,
        ]
    }

    fn label(self) -> String {
        match self {
            Self::Joystick => "Joystick",
            Self::LightGun => "Light gun",
            Self::TrakBall => "Trak-Ball",
            Self::Driving => "Driving controller",
            Self::AtariMouse => "Atari ST mouse",
            Self::AmigaMouse => "Amiga mouse",
            Self::Paddles => "Paddles",
            Self::Keypad => "Keypad",
        }
        .into()
    }
}

/// Lines of the picture at which the gun sees the beam, from its aim on
const SPOT_LINES: std::ops::Range<f32> = 0.0..4.0;
/// Color clocks from the beam at the aim until the sensor answers. Games subtract
/// it. The answer stays until the end of the line.
const SENSOR_DELAY: f32 = 26.0;

/// The light gun
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct LightGun {
    /// Position in the picture from 0.0 to 1.0, from the left and the top. `None` is
    /// beside the television.
    pub aim: Option<[f32; 2]>,
    pub trigger: bool,
}

impl LightGun {
    /// Whether the sensor answers, with the beam at `clock` color clocks after the
    /// first of `width` in picture line `line` of `height`.
    pub fn sees_beam(&self, line: f32, clock: f32, [width, height]: [f32; 2]) -> bool {
        self.aim.is_some_and(|[x, y]| {
            SPOT_LINES.contains(&(line - (y * height).floor())) && clock >= x * width + SENSOR_DELAY
        })
    }

    /// Levels of the direction lines: the trigger is on the first one
    pub fn lines(&self) -> u8 {
        0x0F & !(self.trigger as u8)
    }
}

/// Gray code of the driving controller, on the up and down lines
const GRAY_CODE: [u8; 4] = [0b11, 0b01, 0b00, 0b10];

/// The ball of a Trak-Ball or mouse, or the dial of the driving controller
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct Roller {
    ball: RollingBall,
    /// Steps to the right and down
    position: [f32; 2],
    pub button: bool,
}

impl Roller {
    /// Roll by a number of steps to the right and down, within `lines` scanlines.
    pub fn roll(&mut self, steps: [f32; 2], lines: u32) {
        for (position, steps) in self.position.iter_mut().zip(steps) {
            *position = (*position + steps).rem_euclid(BALL_WRAP);
        }
        self.ball.roll_to(self.position, lines);
    }

    /// Let a scanline pass. Returns whether something moved.
    pub fn advance(&mut self) -> bool {
        self.ball.roll()
    }

    /// Levels of the direction lines
    pub fn lines(&self, kind: ControllerKind) -> u8 {
        match kind.ball() {
            Some(ball) => self.ball.lines(ball),
            None => 0x0C | GRAY_CODE[self.position[0] as usize & 3],
        }
    }
}

/// Switches on the console
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Switches {
    pub reset: bool,
    pub select: bool,
    pub pause: bool,
    /// Left and right difficulty switch: `true` in the right position (A)
    pub difficulty: [bool; 2],
}

impl Switches {
    /// Levels of the RIOT's port B. The unused lines are pulled up.
    pub fn lines(&self) -> u8 {
        !(self.reset as u8
            | (self.select as u8) << 1
            | (self.pause as u8) << 3
            | (!self.difficulty[0] as u8) << 6
            | (!self.difficulty[1] as u8) << 7)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn light_gun_sees_the_beam_after_its_aim() {
        let mut gun = LightGun::default();
        let size = [160.0, 240.0];
        assert!(!gun.sees_beam(60.0, 150.0, size));
        gun.aim = Some([0.5, 0.25]);
        let sees = |line, clock| gun.sees_beam(line, clock, size);
        assert!(sees(60.0, 106.0) && sees(63.0, 180.0));
        assert!(!sees(59.0, 150.0) && !sees(64.0, 150.0) && !sees(60.0, 105.0));
    }

    #[test]
    fn dial_turns_both_ways() {
        let mut dial = Roller::default();
        let mut turn = |steps: f32| {
            dial.roll([steps, 0.0], 1);
            dial.lines(ControllerKind::Driving)
        };
        assert_eq!([1.0; 4].map(&mut turn), [0x0D, 0x0C, 0x0E, 0x0F]);
        assert_eq!([-1.0; 4].map(&mut turn), [0x0E, 0x0C, 0x0D, 0x0F]);
    }

    #[test]
    fn lines() {
        let c = Controller {
            up: true,
            right: true,
            ..Default::default()
        };
        assert_eq!(c.directions(), 0b0110);
        let mut s = Switches::default();
        assert_eq!(s.lines(), 0x3F);
        s.pause = true;
        s.difficulty = [true, false];
        assert_eq!(s.lines(), 0x77);
    }
}

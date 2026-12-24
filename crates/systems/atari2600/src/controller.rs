//! Controllers for the two joystick ports.
//!
//! A port has four data lines on the RIOT's port A, a button line to INPT4 or
//! INPT5 and two analog lines to INPT0-1 or INPT2-3.

use crate::tia::input::AnalogPin;
use serde::{Deserialize, Serialize};

/// Kind of controller plugged into a port
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub enum ControllerKind {
    #[default]
    Joystick,
    /// A pair of paddles
    Paddles,
    /// Keyboard controller, Kid's Controller and Video Touch Pad: 12 keys
    Keypad,
    /// Driving controller: a dial without stops
    Driving,
    /// CBS Booster Grip: a joystick with two more buttons
    BoosterGrip,
    /// Sega Genesis control pad: the C button is a second button
    Genesis,
    /// Atari XG-1 light gun
    LightGun,
    /// Atari CX22 and CX80 Trak-Ball
    TrakBall,
    /// Mouse of the Atari ST
    AtariMouse,
    /// Mouse of the Commodore Amiga
    AmigaMouse,
}

impl emu_core::options::OptionValue for ControllerKind {
    fn choices() -> Vec<Self> {
        Self::ALL.into()
    }

    fn label(self) -> String {
        self.name().into()
    }
}

impl ControllerKind {
    pub const ALL: [ControllerKind; 10] = [
        ControllerKind::Joystick,
        ControllerKind::Paddles,
        ControllerKind::Keypad,
        ControllerKind::Driving,
        ControllerKind::BoosterGrip,
        ControllerKind::Genesis,
        ControllerKind::LightGun,
        ControllerKind::TrakBall,
        ControllerKind::AtariMouse,
        ControllerKind::AmigaMouse,
    ];

    pub fn name(self) -> &'static str {
        match self {
            ControllerKind::Joystick => "Joystick",
            ControllerKind::Paddles => "Paddles",
            ControllerKind::Keypad => "Keypad",
            ControllerKind::Driving => "Driving controller",
            ControllerKind::BoosterGrip => "Booster Grip",
            ControllerKind::Genesis => "Genesis pad",
            ControllerKind::LightGun => "Light gun",
            ControllerKind::TrakBall => "Trak-Ball",
            ControllerKind::AtariMouse => "Atari ST mouse",
            ControllerKind::AmigaMouse => "Amiga mouse",
        }
    }

    /// Whether it has a [`RollingBall`]
    pub fn has_ball(self) -> bool {
        matches!(
            self,
            ControllerKind::TrakBall | ControllerKind::AtariMouse | ControllerKind::AmigaMouse
        )
    }
}

/// Keys of the keypad as bits of [`Controller::keys`]: 1-9, `*`, 0, `#`
pub const KEY_LAYOUT: [char; 12] = ['1', '2', '3', '4', '5', '6', '7', '8', '9', '*', '0', '#'];

/// What the player does with a controller. Only the fields that the plugged
/// in kind has matter.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct Controller {
    pub up: bool,
    pub down: bool,
    pub left: bool,
    pub right: bool,
    pub fire: bool,
    /// Booster and trigger of the Booster Grip; the first is Genesis C
    pub extra: [bool; 2],
    /// Paddle positions, 0.0 = right stop (clockwise), 1.0 = left stop
    pub paddles: [f32; 2],
    pub paddle_buttons: [bool; 2],
    /// Pressed keys, bit n = [`KEY_LAYOUT`]`[n]`
    pub keys: u16,
    /// Position of the driving controller in steps, 16 per turn clockwise
    pub dial: f32,
    /// Distance that the ball has rolled to the right and down, in steps.
    /// Starts over at [`BALL_WRAP`], so that it stays exact.
    pub ball: [f32; 2],
    /// Where the light gun points: position in the picture from 0.0 to 1.0,
    /// from the left and the top. `None` is beside the television.
    pub aim: Option<[f32; 2]>,
}

/// The ball's position repeats after this many steps; a multiple of the
/// patterns in the wheels.
pub const BALL_WRAP: f32 = 1024.0;

impl Default for Controller {
    /// Nothing pressed, and the paddles in the middle
    fn default() -> Self {
        Self {
            up: false,
            down: false,
            left: false,
            right: false,
            fire: false,
            extra: [false; 2],
            paddles: [0.5; 2],
            paddle_buttons: [false; 2],
            keys: 0,
            dial: 0.0,
            ball: [0.0; 2],
            aim: None,
        }
    }
}

/// Electrical state of a port
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct PortLines {
    /// Levels of the four data lines (bit 0 = up/pin 1)
    pub data: u8,
    /// Level of the button line
    pub button: bool,
    pub analog: [AnalogPin; 2],
}

/// Gray code of the driving controller, on the up and down lines
const GRAY_CODE: [u8; 4] = [0b11, 0b01, 0b00, 0b10];

/// The ball in a Trak-Ball or mouse. It turns two wheels with slots in front
/// of light barriers.
///
/// Games look at the wheels many times per frame and miss a step if there is
/// more than one in between. The player's input arrives once per frame, so the
/// movement is spread over the frame.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct RollingBall {
    /// Position to the right and down, in steps
    position: [f32; 2],
    target: [f32; 2],
    speed: [f32; 2],
    /// Rolled right or down last
    forward: [bool; 2],
}

impl RollingBall {
    /// Roll to a position within a number of scanlines.
    pub fn roll_to(&mut self, target: [f32; 2], lines: u32) {
        self.target = target;
        for axis in 0..2 {
            // The short way around
            let way = target[axis] - self.position[axis];
            self.position[axis] += (way / BALL_WRAP).round() * BALL_WRAP;
            self.speed[axis] = (target[axis] - self.position[axis]).abs() / lines.max(1) as f32;
        }
    }

    /// Let a scanline pass. Returns `true` if the ball rolled.
    pub fn roll(&mut self) -> bool {
        if self.position == self.target {
            return false;
        }
        for axis in 0..2 {
            let left = self.target[axis] - self.position[axis];
            if left == 0.0 {
                continue;
            }
            self.forward[axis] = left > 0.0;
            if left.abs() <= self.speed[axis] {
                self.position[axis] = self.target[axis];
            } else {
                self.position[axis] += self.speed[axis].copysign(left);
            }
        }
        true
    }

    /// Levels of the four data lines
    pub fn lines(&self, kind: ControllerKind) -> u8 {
        let [x, y] = self.position.map(|p| p.floor() as i64);
        let [right, down] = self.forward.map(|f| f as u8);
        // Two signals that change in turns; the first one leads to the left
        // and up
        let quadrature = |step: i64| {
            let phase = step.rem_euclid(4) as u8;
            [
                (phase == 2 || phase == 3) as u8,
                (phase == 1 || phase == 2) as u8,
            ]
        };
        match kind {
            // A direction and a line that changes with every step
            ControllerKind::TrakBall => right | (x as u8 & 1) << 1 | down << 2 | (y as u8 & 1) << 3,
            ControllerKind::AtariMouse => {
                let ([xb, xa], [ya, yb]) = (quadrature(x), quadrature(y));
                xb | xa << 1 | ya << 2 | yb << 3
            }
            ControllerKind::AmigaMouse => {
                let ([x3, x1], [y2, y0]) = (quadrature(x), quadrature(y));
                y0 | x1 << 1 | y2 << 2 | x3 << 3
            }
            _ => 0x0F,
        }
    }
}

/// The spot that a light gun sees, and its delay.
///
/// The lens shows the sensor a spot several lines high. It answers when the
/// beam comes by, after a while that a game has to subtract. These are typical
/// values; they differ between guns and televisions.
///
/// TODO: the sensor should not react where the picture is black.
const SPOT_LINES: std::ops::Range<f32> = -1.0..15.0;
const SENSOR_CLOCKS: std::ops::Range<f32> = 23.0..38.0;

/// Whether a light gun sees the light of the beam. `clock` counts from the
/// first pixel of picture line `line`.
pub fn sees_beam(aim: Option<[f32; 2]>, line: f32, clock: f32, size: [f32; 2]) -> bool {
    let Some([x, y]) = aim else {
        return false;
    };
    SPOT_LINES.contains(&(line - y * size[1])) && SENSOR_CLOCKS.contains(&(clock - x * size[0]))
}

impl Controller {
    /// Roll the ball by a number of steps to the right and down.
    pub fn roll(&mut self, steps: [f32; 2]) {
        for (position, steps) in self.ball.iter_mut().zip(steps) {
            *position = (*position + steps).rem_euclid(BALL_WRAP);
        }
    }

    /// Connect the controller to a port whose data lines the console drives
    /// with `driven` (pulled up where they are inputs). The light gun's sensor
    /// is on the button line, but see [`sees_beam`].
    pub fn lines(&self, kind: ControllerKind, driven: u8, ball: &RollingBall) -> PortLines {
        let directions = 0x0F
            & !(self.up as u8
                | (self.down as u8) << 1
                | (self.left as u8) << 2
                | (self.right as u8) << 3);
        let mut lines = PortLines {
            data: 0x0F,
            button: true,
            analog: [AnalogPin::Open; 2],
        };
        let pressed = |on: bool| if on { AnalogPin::High } else { AnalogPin::Low };
        match kind {
            ControllerKind::Joystick => {
                lines.data = directions;
                lines.button = !self.fire;
            }
            ControllerKind::BoosterGrip => {
                lines.data = directions;
                lines.button = !self.fire;
                lines.analog = self.extra.map(pressed);
            }
            ControllerKind::Genesis => {
                lines.data = directions;
                lines.button = !self.fire;
                lines.analog = [AnalogPin::High, pressed(!self.extra[0])];
            }
            ControllerKind::Paddles => {
                lines.data = 0x0F
                    & !((self.paddle_buttons[0] as u8) << 3 | (self.paddle_buttons[1] as u8) << 2);
                lines.analog = self.paddles.map(|p| AnalogPin::Pot(p.clamp(0.0, 1.0)));
            }
            ControllerKind::Driving => {
                lines.data = 0x0C | GRAY_CODE[self.dial.rem_euclid(4.0) as usize & 3];
                lines.button = !self.fire;
            }
            ControllerKind::Keypad => {
                // A key connects its column to its row, which the console
                // pulls low to look at it.
                let column = |n: usize| {
                    (0..4).any(|row| driven >> row & 1 == 0 && self.keys >> (row * 3 + n) & 1 != 0)
                };
                lines.analog = [pressed(!column(0)), pressed(!column(1))];
                lines.button = !column(2);
            }
            ControllerKind::LightGun => lines.data = 0x0F & !(self.fire as u8),
            ControllerKind::TrakBall | ControllerKind::AtariMouse | ControllerKind::AmigaMouse => {
                lines.data = ball.lines(kind);
                lines.button = !self.fire;
            }
        }
        lines
    }
}

/// Finds out which controller a game wants from how it reads the ports.
///
/// Only paddles and keypads can be recognized; the others look like a joystick
/// to the console. Light guns are recognized by the cartridge's code, as games
/// do not look at them before the trigger is pulled.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct ControllerDetector {
    /// Frames in which the port was read like a paddle, minus those in which
    /// it was read like a joystick
    paddle_score: u8,
    /// Frames in which the port was read like a keypad
    keypad_frames: u8,
    /// Seen in the current frame
    dumped: bool,
    paddle_reads: u8,
    keypad_read: bool,
    button_read: bool,
}

/// Frames that settle the matter
const DETECTION_FRAMES: u8 = 6;
/// A paddle's position is the time its capacitor needs to charge, so a game
/// keeps reading it. Some joystick games look at the line a few times.
const PADDLE_READS: u8 = 4;
/// So many reads that it has to be a paddle, whatever else the game reads
const MANY_PADDLE_READS: u8 = 100;

impl ControllerDetector {
    /// The game discharges the analog lines' capacitors.
    pub fn dump(&mut self) {
        self.dumped = true;
    }

    /// The game reads the button line, which paddles do not use.
    pub fn button_read(&mut self) {
        self.button_read = true;
    }

    /// The game reads an analog line of the port. `outputs`: data lines of
    /// the port that are outputs.
    pub fn analog_read(&mut self, outputs: u8) {
        if outputs == 0x0F {
            self.keypad_read = true;
        } else if self.dumped {
            self.paddle_reads = self.paddle_reads.saturating_add(1);
        }
    }

    /// End of a frame. Returns the kind that the game wants if it differs
    /// from the one in use.
    pub fn end_frame(&mut self, current: ControllerKind) -> Option<ControllerKind> {
        let reads = std::mem::take(&mut self.paddle_reads);
        let button = std::mem::take(&mut self.button_read);
        if reads != 0 {
            self.dumped = false;
        }
        if std::mem::take(&mut self.keypad_read) {
            self.keypad_frames = (self.keypad_frames + 1).min(DETECTION_FRAMES);
        } else if reads >= MANY_PADDLE_READS || reads >= PADDLE_READS && !button {
            self.paddle_score = (self.paddle_score + 1).min(DETECTION_FRAMES);
        } else if button {
            self.paddle_score = self.paddle_score.saturating_sub(1);
        }

        let wanted = if self.keypad_frames == DETECTION_FRAMES {
            ControllerKind::Keypad
        } else if self.paddle_score == DETECTION_FRAMES {
            ControllerKind::Paddles
        } else if self.paddle_score == 0 {
            ControllerKind::Joystick
        } else {
            current
        };
        (wanted != current).then_some(wanted)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn joystick_lines_are_active_low() {
        let c = Controller {
            up: true,
            right: true,
            fire: true,
            ..Default::default()
        };
        let lines = c.lines(ControllerKind::Joystick, 0x0F, &RollingBall::default());
        assert_eq!((lines.data, lines.button), (0b0110, false));
        assert_eq!(lines.analog, [AnalogPin::Open; 2]);
    }

    #[test]
    fn keypad_shows_the_selected_row() {
        let key = |c: char| 1 << KEY_LAYOUT.iter().position(|&k| k == c).unwrap();
        let c = Controller {
            keys: key('5') | key('#'),
            ..Default::default()
        };
        let columns = |driven| {
            let l = c.lines(ControllerKind::Keypad, driven, &RollingBall::default());
            (
                l.analog[0] == AnalogPin::Low,
                l.analog[1] == AnalogPin::Low,
                !l.button,
            )
        };
        assert_eq!(columns(0b1110), (false, false, false));
        assert_eq!(columns(0b1101), (false, true, false));
        assert_eq!(columns(0b0111), (false, false, true));
    }

    #[test]
    fn driving_controller_changes_one_line_per_step() {
        for dial in -8..8 {
            let line = |dial: i32| {
                Controller {
                    dial: dial as f32 + 0.5,
                    ..Default::default()
                }
                .lines(ControllerKind::Driving, 0x0F, &RollingBall::default())
                .data
            };
            assert_eq!((line(dial) ^ line(dial + 1)).count_ones(), 1);
        }
    }

    /// Runs frames and returns the kind in use after them.
    fn detect(
        d: &mut ControllerDetector,
        mut kind: ControllerKind,
        frames: u8,
        frame: impl Fn(&mut ControllerDetector),
    ) -> ControllerKind {
        for _ in 0..frames {
            frame(d);
            kind = d.end_frame(kind).unwrap_or(kind);
        }
        kind
    }

    #[test]
    fn paddles_are_detected() {
        use ControllerKind::*;
        let paddle = |d: &mut ControllerDetector| {
            d.dump();
            (0..PADDLE_READS).for_each(|_| d.analog_read(0));
        };
        let mut d = ControllerDetector::default();
        assert_eq!(
            detect(&mut d, Joystick, DETECTION_FRAMES - 1, paddle),
            Joystick
        );
        assert_eq!(detect(&mut d, Joystick, 1, paddle), Paddles);
        // Frames without reads do not matter
        assert_eq!(detect(&mut d, Paddles, 100, |_| ()), Paddles);
        // Reading the button does
        let joystick = |d: &mut ControllerDetector| {
            paddle(d);
            d.button_read();
        };
        assert_eq!(
            detect(&mut d, Paddles, DETECTION_FRAMES, joystick),
            Joystick
        );

        // Reads without discharging the capacitors first do not count, and
        // neither do a few reads
        let undumped = |d: &mut ControllerDetector| (0..50).for_each(|_| d.analog_read(0));
        assert_eq!(detect(&mut d, Joystick, 100, undumped), Joystick);
        let single = |d: &mut ControllerDetector| {
            d.dump();
            d.analog_read(0);
        };
        assert_eq!(detect(&mut d, Joystick, 100, single), Joystick);
    }

    #[test]
    fn keypads_are_detected() {
        use ControllerKind::*;
        let mut d = ControllerDetector::default();
        let keypad = |d: &mut ControllerDetector| d.analog_read(0x0F);
        assert_eq!(
            detect(&mut d, Joystick, DETECTION_FRAMES - 1, keypad),
            Joystick
        );
        assert_eq!(detect(&mut d, Joystick, 1, keypad), Keypad);
        let button = |d: &mut ControllerDetector| d.button_read();
        assert_eq!(detect(&mut d, Keypad, 100, button), Keypad);
    }

    #[test]
    fn light_gun_sees_the_beam_at_its_aim() {
        let size = [160.0, 200.0];
        let sees = |line, clock| sees_beam(Some([0.5, 0.25]), line, clock, size);
        assert!(!sees(48.0, 110.0));
        assert!(sees(50.0, 80.0 + 23.0) && sees(55.0, 80.0 + 37.0));
        assert!(!sees(50.0, 80.0 + 22.0) && !sees(50.0, 80.0 + 38.0));
        assert!(!sees_beam(None, 50.0, 110.0, size));
    }

    /// Lines for each step while the ball rolls `steps` along an axis
    fn roll(kind: ControllerKind, axis: usize, steps: i32) -> Vec<u8> {
        let mut ball = RollingBall::default();
        let mut target = [0.5; 2];
        ball.roll_to(target, 1);
        ball.roll();
        let mut seen = vec![ball.lines(kind)];
        for _ in 0..steps.abs() {
            target[axis] += steps.signum() as f32;
            ball.roll_to(target, 1);
            assert!(ball.roll() && !ball.roll());
            seen.push(ball.lines(kind));
        }
        seen.remove(0);
        seen
    }

    #[test]
    fn trak_ball_has_direction_and_steps() {
        for (axis, motion) in [(0, 1), (1, 3)] {
            for steps in [5, -5] {
                let seen = roll(ControllerKind::TrakBall, axis, steps);
                let direction = 2 * axis;
                assert!(seen.iter().all(|l| l >> direction & 1 == (steps > 0) as u8));
                assert!(seen.windows(2).all(|l| (l[0] ^ l[1]) == 1 << motion));
            }
        }
    }

    #[test]
    fn mice_change_one_line_per_step() {
        for (kind, x_lines) in [
            (ControllerKind::AtariMouse, 0b0011),
            (ControllerKind::AmigaMouse, 0b1010),
        ] {
            for (axis, lines) in [(0, x_lines), (1, 0x0F & !x_lines)] {
                let mut forward = roll(kind, axis, 8);
                assert!(forward.windows(2).all(|l| {
                    let changed = l[0] ^ l[1];
                    changed.count_ones() == 1 && changed & lines != 0
                }));
                let backward = roll(kind, axis, -8);
                forward.reverse();
                assert_eq!(forward[1..], backward[..7]);
            }
        }
    }

    #[test]
    fn the_ball_rolls_during_the_frame() {
        let mut ball = RollingBall::default();
        ball.roll_to([10.0, -20.0], 100);
        for _ in 0..50 {
            ball.roll();
        }
        assert!((ball.position[0] - 5.0).abs() < 0.01 && (ball.position[1] + 10.0).abs() < 0.01);
        for _ in 0..51 {
            ball.roll();
        }
        assert_eq!(ball.position, [10.0, -20.0]);
        assert!(!ball.roll());
    }
}

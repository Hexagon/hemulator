//! The ball of the Atari Trak-Ball, and of the mice that fit the same port
//!
//! A ball turns two wheels with slots in front of light barriers, whose signals are on
//! the four direction lines of the joystick port.
//!
//! # References
//! - Atari CX22 Trak-Ball Field Service Manual
//! - Stella, `PointingDevice`, `TrakBall`, `AtariMouse` and `AmigaMouse`

/// What the ball is in
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BallKind {
    /// Atari CX22 and CX80 Trak-Ball
    TrakBall,
    /// Mouse of the Atari ST
    AtariMouse,
    /// Mouse of the Commodore Amiga
    AmigaMouse,
}

/// The ball's position repeats after this many steps; a multiple of the
/// patterns in the wheels.
pub const BALL_WRAP: f32 = 1024.0;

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
    pub fn lines(&self, kind: BallKind) -> u8 {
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
            BallKind::TrakBall => right | (x as u8 & 1) << 1 | down << 2 | (y as u8 & 1) << 3,
            BallKind::AtariMouse => {
                let ([xb, xa], [ya, yb]) = (quadrature(x), quadrature(y));
                xb | xa << 1 | ya << 2 | yb << 3
            }
            BallKind::AmigaMouse => {
                let ([x3, x1], [y2, y0]) = (quadrature(x), quadrature(y));
                y0 | x1 << 1 | y2 << 2 | x3 << 3
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Lines for each step while the ball rolls `steps` along an axis
    fn roll(kind: BallKind, axis: usize, steps: i32) -> Vec<u8> {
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
                let seen = roll(BallKind::TrakBall, axis, steps);
                let direction = 2 * axis;
                assert!(seen.iter().all(|l| l >> direction & 1 == (steps > 0) as u8));
                assert!(seen.windows(2).all(|l| (l[0] ^ l[1]) == 1 << motion));
            }
        }
    }

    #[test]
    fn mice_change_one_line_per_step() {
        for (kind, x_lines) in [
            (BallKind::AtariMouse, 0b0011),
            (BallKind::AmigaMouse, 0b1010),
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

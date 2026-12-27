//! The Light Phaser, a light gun for the Master System
//!
//! Its sensor pulls the TH line down when the beam of the television passes the place
//! where the gun points. That also keeps the H counter of the VDP, from which games
//! take the column; the line comes from the V counter. The trigger is button 1.

use emu_core::options::OptionValue;

/// Length of a line in pixels, with the blanking
const LINE: i32 = 342;
/// Pixels from the beam at the aim until the sensor answers. Games subtract it.
const DELAY: i32 = 20;
/// Pixels for which it answers. Games look at the line in a loop.
const PULSE: i32 = 100;
/// Lines above and below the aim that the sensor also sees
const SPOT: i32 = 4;

/// What is plugged into the first port
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ControllerKind {
    ControlPad,
    LightPhaser,
    Paddle,
}

impl OptionValue for ControllerKind {
    fn choices() -> Vec<Self> {
        vec![Self::ControlPad, Self::LightPhaser, Self::Paddle]
    }

    fn label(self) -> String {
        match self {
            Self::ControlPad => "Control pad",
            Self::LightPhaser => "Light Phaser",
            Self::Paddle => "Paddle",
        }
        .to_string()
    }
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct LightPhaser {
    /// The pixel in the picture, or `None` beside it
    pub aim: Option<(i32, i32)>,
    pub trigger: bool,
    pub sees_beam: bool,
}

impl LightPhaser {
    /// Look at the beam, `dot` pixels after the start of the picture in `line`. If the
    /// sensor begins to answer, returns the pixel at which that is.
    pub fn look(&mut self, line: i32, dot: i32) -> Option<i32> {
        let before = std::mem::take(&mut self.sees_beam);
        let (x, y) = self.aim?;
        // The pulse can go on in the next line
        let since = line * LINE + dot - (x + DELAY);
        let (seen_line, since) = (since.div_euclid(LINE), since.rem_euclid(LINE));
        self.sees_beam = since < PULSE && (seen_line - y).abs() <= SPOT;
        (self.sees_beam && !before).then_some(x + DELAY)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sees_the_beam_at_the_aim() {
        let seen = |aim| {
            let mut phaser = LightPhaser {
                aim,
                ..LightPhaser::default()
            };
            let mut seen = Vec::new();
            for line in 0..192 {
                for dot in (0..LINE).step_by(6) {
                    seen.extend(phaser.look(line, dot).map(|column| (line, column)));
                }
            }
            seen
        };
        let lines = seen(Some((100, 50)));
        assert_eq!(lines.first(), Some(&(46, 120)));
        assert_eq!((lines.len(), lines.last()), (9, Some(&(54, 120))));
        // The answer comes in the blanking, and goes on in the next line
        assert_eq!(seen(Some((250, 50))).len(), 9);
        assert!(seen(None).is_empty());
    }
}

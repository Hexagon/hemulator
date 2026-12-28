//! From the movement of the host's mouse to that of the one in the machine.
//!
//! The host gives counts of its own mouse, which are not pixels. Most mice today
//! count 800 or more to the inch, and those of the 1990s 200 to 400. The systems
//! that the machines ran were made for the latter: Windows 98 moves its pointer one
//! pixel for each count, and two when the mouse is fast, on a screen of 640 pixels.

use crate::rom_detect::SystemType;

/// Counts in the machine for each count of the host's mouse, at the sensitivity 1.0
pub fn speed(system: SystemType) -> f32 {
    match system {
        // About a mouse with 400 counts to the inch
        SystemType::PC => 0.5,
        // Their pictures are 256 dots wide, or little more, and a count is about a dot.
        SystemType::MSX | SystemType::PcEngine | SystemType::Atari7800 => 0.4,
        // Knobs, which turn from one end to the other in about the same movement
        SystemType::Atari800 | SystemType::SMS => 0.5,
        SystemType::NES | SystemType::ColecoVision => 0.25,
        // These have a speed for each of their controllers, or need none.
        _ => 1.0,
    }
}

/// Whole counts for machines that take no others. What is left is part of the next
/// movement, so that a slow one goes as far as a fast one.
#[derive(Debug, Clone, Copy, Default)]
pub struct WholeCounts {
    rest: [f32; 2],
}

impl WholeCounts {
    pub fn take(&mut self, motion: [f32; 2]) -> [i32; 2] {
        for (rest, motion) in self.rest.iter_mut().zip(motion) {
            *rest += motion;
        }
        let whole = self.rest.map(f32::trunc);
        for (rest, whole) in self.rest.iter_mut().zip(whole) {
            *rest -= whole;
        }
        whole.map(|counts| counts as i32)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn slow_movements_go_as_far_as_fast_ones() {
        for scale in [0.05_f32, 0.25, 0.5, 1.0, 2.5] {
            let distance = 1200.0 * scale;
            for step in [1, 2, 3, 40, 1200] {
                let mut counts = WholeCounts::default();
                let mut sum = [0; 2];
                for _ in 0..1200 / step {
                    let motion = step as f32 * scale;
                    let [x, y] = counts.take([motion, -motion]);
                    sum = [sum[0] + x, sum[1] + y];
                }
                // Less than one can be left.
                assert!((sum[0] as f32 - distance).abs() <= 1.0, "{scale} {step}");
                assert_eq!(sum[1], -sum[0]);
            }
        }
    }

    #[test]
    fn going_back_ends_where_it_began() {
        let mut counts = WholeCounts::default();
        let mut at = 0;
        for motion in [3.0, 5.0, -1.0, -7.0].map(|motion| motion * speed(SystemType::PC)) {
            at += counts.take([motion, 0.0])[0];
        }
        assert_eq!(at, 0);
    }
}

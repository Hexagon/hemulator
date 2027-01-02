//! The mouse of the host as that of the machine, or as its paddle, ball, light gun or pen.
//!
//! The host gives counts of its own mouse, which are not pixels. Most mice today
//! count 800 or more to the inch, and those of the 1990s 200 to 400. The systems
//! that the machines ran were made for the latter: Windows 98 moves its pointer one
//! pixel for each count, and two when the mouse is fast, on a screen of 640 pixels.

use crate::rom_detect::SystemType;
use crate::{atari2600_input, c64, EmulatorSystem};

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

/// What the mouse did since the last time
#[derive(Debug, Clone, Copy, Default)]
pub struct Movement {
    /// To the right and down, with the [`speed`] of the system
    pub motion: [f32; 2],
    /// Left, right and middle
    pub buttons: [bool; 3],
    /// Steps, up is positive
    pub wheel: i32,
}

/// Whether the machine has a mouse, or something that it turns or rolls
pub fn is_used(sys: &EmulatorSystem) -> bool {
    match sys {
        EmulatorSystem::PC(_) => true,
        EmulatorSystem::Starling(s) => s.uses_mouse(),
        EmulatorSystem::Atari2600(s) => atari2600_input::uses_mouse(s),
        EmulatorSystem::C64(s) => c64::uses_mouse(s),
        EmulatorSystem::MSX(s) => s.uses_mouse(),
        EmulatorSystem::Atari800(s) => s.uses_mouse(),
        EmulatorSystem::Atari5200(s) => s.uses_mouse(),
        EmulatorSystem::Atari7800(s) => s.uses_mouse(),
        EmulatorSystem::ColecoVision(s) => s.uses_mouse(),
        EmulatorSystem::SMS(s) => s.uses_mouse(),
        EmulatorSystem::NES(s) => s.uses_mouse(),
        EmulatorSystem::PcEngine(s) => s.uses_mouse(),
        _ => false,
    }
}

/// Give the machine the movement and the buttons, for each frame after its controllers
pub fn apply(
    sys: &mut EmulatorSystem,
    movement: Movement,
    counts: &mut WholeCounts,
    c64_input: c64::InputConfig,
) {
    let Movement {
        motion,
        buttons: [left, right, middle],
        wheel,
    } = movement;
    match sys {
        EmulatorSystem::PC(sys) => {
            let [x, y] = counts.take(motion);
            if x != 0 || y != 0 {
                sys.mouse_motion(x, y);
            }
            sys.mouse_buttons(left, right, middle);
            sys.mouse_wheel(wheel);
        }
        EmulatorSystem::Starling(sys) => {
            let [x, y] = counts.take(motion);
            sys.mouse(x, y, left, right);
        }
        EmulatorSystem::MSX(sys) => {
            let [x, y] = counts.take(motion);
            sys.move_mouse(x, y);
            sys.set_mouse_buttons(left, right);
        }
        EmulatorSystem::PcEngine(sys) => {
            let [x, y] = counts.take(motion);
            sys.move_mouse(x, y);
            sys.set_mouse_buttons(left, right);
        }
        EmulatorSystem::Atari5200(sys) => sys.roll_trackball(motion, [left, right]),
        EmulatorSystem::Atari7800(sys) => sys.roll(motion, left),
        EmulatorSystem::ColecoVision(sys) => sys.turn(motion, [left, right]),
        EmulatorSystem::SMS(sys) => sys.turn_paddle(motion[0], left),
        EmulatorSystem::NES(sys) => sys.turn_paddle(motion[0], left),
        EmulatorSystem::Atari800(sys) => {
            // Both paddles of a pair: one for each axis
            let steps = counts.take(motion);
            for (paddle, pressed) in [left, right].into_iter().enumerate() {
                sys.turn_paddle(paddle, steps[paddle]);
                if pressed {
                    sys.press_paddle_button(paddle);
                }
            }
        }
        EmulatorSystem::Atari2600(sys) => atari2600_input::apply_mouse(sys, motion, left),
        EmulatorSystem::C64(sys) => c64::apply_mouse(sys, motion, [left, right], c64_input),
        _ => {}
    }
}

/// Let go of what [`apply`] held
pub fn release(sys: &mut EmulatorSystem) {
    match sys {
        EmulatorSystem::Starling(sys) => sys.mouse(0, 0, false, false),
        EmulatorSystem::PcEngine(sys) => sys.set_mouse_buttons(false, false),
        EmulatorSystem::SMS(sys) => sys.turn_paddle(0.0, false),
        EmulatorSystem::NES(sys) => sys.turn_paddle(0.0, false),
        EmulatorSystem::Atari7800(sys) => sys.roll([0.0; 2], false),
        _ => {}
    }
}

/// Whether the machine has a light gun, a pen or a mouse that is where the pointer is
pub fn aims(sys: &EmulatorSystem) -> bool {
    match sys {
        EmulatorSystem::NDS(_) | EmulatorSystem::PC64(_) => true,
        EmulatorSystem::SMS(s) => s.uses_light_phaser(),
        EmulatorSystem::NES(s) => s.uses_light_gun(),
        EmulatorSystem::SG1000(s) => s.uses_pen(),
        EmulatorSystem::PS1(s) => s.uses_light_gun(),
        EmulatorSystem::Atari7800(s) => s.uses_light_gun(),
        EmulatorSystem::Atari2600(s) => atari2600_input::uses_pointer(s),
        _ => false,
    }
}

/// The pointer of the host, where the machine [`aims`]
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct Pointer {
    /// Its position in the picture, from 0 to 1, or beside it
    pub position: Option<[f32; 2]>,
    /// Left, right and middle
    pub buttons: [bool; 3],
    /// Steps since the last time, positive towards the user
    pub wheel: i32,
}

/// Point the light gun, the pen or the mouse at a position in the picture. For each frame
/// after the controllers.
pub fn aim(sys: &mut EmulatorSystem, pointer: Pointer) {
    let Pointer {
        position,
        buttons,
        wheel,
    } = pointer;
    let [pressed, ..] = buttons;
    let pen = position.filter(|_| pressed);
    match sys {
        EmulatorSystem::NDS(sys) => sys.set_pen(pen),
        EmulatorSystem::PC64(sys) => {
            sys.point(position);
            sys.mouse(buttons, wheel);
        }
        EmulatorSystem::SMS(sys) => sys.set_light_phaser(position, pressed),
        EmulatorSystem::NES(sys) => sys.set_light_gun(position, pressed),
        // The surface of the graphic board stands for the picture
        EmulatorSystem::SG1000(sys) => {
            sys.set_pen(pen.map(|[x, y]| ((x * 255.0) as u8, (y * 191.0) as u8)));
        }
        EmulatorSystem::PS1(sys) => sys.set_light_gun(position, pressed),
        EmulatorSystem::Atari7800(sys) => sys.set_light_gun(position, pressed),
        EmulatorSystem::Atari2600(sys) => atari2600_input::apply_pointer(sys, position, pressed),
        _ => {}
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

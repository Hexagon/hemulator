//! Maps the virtual controllers to those of the Atari 2600.
//!
//! A joystick port holds one joystick or two paddles, so which player has
//! which controller depends on what is plugged in.

use crate::input::{PadState, VirtualButton as V};
use emu_atari2600::controller::{Controller, ControllerKind, KEY_LAYOUT};
use emu_atari2600::Atari2600System;

/// Turn of a paddle per frame with the stick or key all the way, where 1.0 is
/// from stop to stop
const PADDLE_SPEED: f32 = 1.0 / 45.0;
/// Turn per unit of mouse movement
const PADDLE_MOUSE_SPEED: f32 = 1.0 / 600.0;
/// Steps of the driving controller per frame, 16 of them per turn
const DIAL_SPEED: f32 = 0.5;
const DIAL_MOUSE_SPEED: f32 = 1.0 / 15.0;
/// Steps of a ball per frame with the stick or key all the way
const BALL_SPEED: f32 = 4.0;
/// Steps of a ball per unit of mouse movement. A Trak-Ball has half as many
/// slots in its wheels.
const TRAKBALL_MOUSE_SPEED: f32 = 0.4;
const MOUSE_SPEED: f32 = 0.8;

/// Port of each player, and which paddle or joystick there
fn players(sys: &Atari2600System) -> impl Iterator<Item = (usize, usize)> + '_ {
    (0..2).flat_map(|port| {
        let count = match sys.controller_kind(port) {
            ControllerKind::Paddles | ControllerKind::QuadTari => 2,
            _ => 1,
        };
        (0..count).map(move |paddle| (port, paddle))
    })
}

pub fn player_count(sys: &Atari2600System) -> usize {
    players(sys).count()
}

/// Whether the movement of the mouse turns or rolls something
pub fn uses_mouse(sys: &Atari2600System) -> bool {
    mouse_port(sys).is_some()
}

fn mouse_port(sys: &Atari2600System) -> Option<usize> {
    (0..2).find(|&port| {
        let kind = sys.controller_kind(port);
        kind.has_ball() || matches!(kind, ControllerKind::Paddles | ControllerKind::Driving)
    })
}

/// Whether a light gun is connected, for [`apply_pointer`]
pub fn uses_pointer(sys: &Atari2600System) -> bool {
    (0..2).any(|port| sys.controller_kind(port) == ControllerKind::LightGun)
}

/// Keypad keys as bits of [`Controller::keys`]
fn keys(pad: &PadState) -> u16 {
    let pressed = pad.keypad_u16();
    KEY_LAYOUT
        .into_iter()
        .enumerate()
        .filter(|(_, key)| {
            let bit = match key {
                '*' => 10,
                '#' => 11,
                digit => *digit as u8 - b'0',
            };
            pressed >> bit & 1 != 0
        })
        .fold(0, |keys, (n, _)| keys | 1 << n)
}

/// Feed one player's controller and the console's switches for a frame.
pub fn apply(sys: &mut Atari2600System, player: usize, pad: &PadState) {
    let mut switches = sys.switches();
    if player == 0 {
        switches.select = false;
        switches.reset = false;
    }
    switches.select |= pad.pressed(V::Select);
    switches.reset |= pad.pressed(V::Start);
    sys.set_switches(switches);

    let Some((port, paddle)) = players(sys).nth(player) else {
        return;
    };
    let kind = sys.controller_kind(port);
    let old = sys.controller(port);
    let mut c = Controller {
        up: pad.pressed(V::Up),
        down: pad.pressed(V::Down),
        left: pad.pressed(V::Left),
        right: pad.pressed(V::Right),
        fire: pad.pressed(V::A),
        extra: [pad.pressed(V::B), pad.pressed(V::X)],
        paddles: old.paddles,
        paddle_buttons: old.paddle_buttons,
        keys: keys(pad),
        dial: old.dial,
        ball: old.ball,
        aim: old.aim,
    };
    // With the stick in one direction, either input is at 1.0 at most
    let turn = (pad.value(V::Right).max(pad.value(V::StickRight))
        - pad.value(V::Left).max(pad.value(V::StickLeft)))
    .clamp(-1.0, 1.0);
    match kind {
        ControllerKind::Paddles => {
            c.paddles[paddle] = (c.paddles[paddle] - turn * PADDLE_SPEED).clamp(0.0, 1.0);
            c.paddle_buttons[paddle] = c.fire;
        }
        ControllerKind::Driving => turn_dial(&mut c, turn * DIAL_SPEED),
        kind if kind.has_ball() => {
            let down = (pad.value(V::Down).max(pad.value(V::StickDown))
                - pad.value(V::Up).max(pad.value(V::StickUp)))
            .clamp(-1.0, 1.0);
            c.roll([turn, down].map(|v| v * BALL_SPEED));
        }
        _ => {}
    }
    if kind == ControllerKind::QuadTari && paddle == 1 {
        sys.set_second_controller(port, c);
        return;
    }
    sys.set_controller(port, c);

    // A game with a joystick to the left and a keypad to the right (Star
    // Raiders) has one player
    if player == 0
        && kind != ControllerKind::Keypad
        && sys.controller_kind(1) == ControllerKind::Keypad
    {
        let c = Controller {
            keys: c.keys,
            ..Default::default()
        };
        sys.set_controller(1, c);
    }
}

/// Move the first paddle, driving controller or ball with the mouse. `motion`
/// is to the right and down. Called after [`apply`], as the button adds to that
/// of the controller.
pub fn apply_mouse(sys: &mut Atari2600System, motion: [f32; 2], button: bool) {
    let Some(port) = mouse_port(sys) else {
        return;
    };
    let mut c = sys.controller(port);
    match sys.controller_kind(port) {
        ControllerKind::Paddles => {
            c.paddles[0] = (c.paddles[0] - motion[0] * PADDLE_MOUSE_SPEED).clamp(0.0, 1.0);
            c.paddle_buttons[0] |= button;
        }
        ControllerKind::Driving => {
            turn_dial(&mut c, motion[0] * DIAL_MOUSE_SPEED);
            c.fire |= button;
        }
        kind => {
            let speed = match kind {
                ControllerKind::TrakBall => TRAKBALL_MOUSE_SPEED,
                _ => MOUSE_SPEED,
            };
            c.roll(motion.map(|m| m * speed));
            c.fire |= button;
        }
    }
    sys.set_controller(port, c);
}

/// Aim the first light gun at a position in the picture, from 0.0 to 1.0, or
/// beside it. Called after [`apply`], like [`apply_mouse`].
pub fn apply_pointer(sys: &mut Atari2600System, position: Option<[f32; 2]>, button: bool) {
    let Some(port) = (0..2).find(|&port| sys.controller_kind(port) == ControllerKind::LightGun)
    else {
        return;
    };
    let mut c = sys.controller(port);
    c.aim = position;
    c.fire |= button;
    sys.set_controller(port, c);
}

fn turn_dial(c: &mut Controller, steps: f32) {
    c.dial = (c.dial + steps).rem_euclid(16.0);
}

#[cfg(test)]
mod tests {
    use super::*;
    use emu_atari2600::controller::BALL_WRAP;

    fn pad(buttons: &[V]) -> PadState {
        let mut pad = PadState::default();
        for &button in buttons {
            pad.feed(button, 1.0);
        }
        pad
    }

    #[test]
    fn joysticks_and_switches() {
        let mut sys = Atari2600System::new();
        assert_eq!(player_count(&sys), 2);
        assert!(!uses_mouse(&sys));
        apply(&mut sys, 0, &pad(&[V::Up, V::A]));
        apply(&mut sys, 1, &pad(&[V::Left, V::Start]));
        assert!(sys.controller(0).up && sys.controller(0).fire);
        assert!(sys.controller(1).left && !sys.controller(1).fire);
        assert!(sys.switches().reset && !sys.switches().select);
        apply(&mut sys, 0, &pad(&[V::Select]));
        apply(&mut sys, 1, &pad(&[]));
        assert!(!sys.switches().reset && sys.switches().select);
    }

    #[test]
    fn two_players_share_a_pair_of_paddles() {
        let mut sys = Atari2600System::new();
        sys.choose_controller(0, Some(ControllerKind::Paddles));
        assert_eq!(player_count(&sys), 3);
        for _ in 0..100 {
            apply(&mut sys, 0, &pad(&[V::Left, V::A]));
            apply(&mut sys, 1, &pad(&[V::Right]));
        }
        assert_eq!(sys.controller(0).paddles, [1.0, 0.0]);
        assert_eq!(sys.controller(0).paddle_buttons, [true, false]);
        // The third player has the joystick in the other port
        apply(&mut sys, 2, &pad(&[V::Down]));
        assert!(sys.controller(1).down);
    }

    #[test]
    fn four_players_with_two_quadtaris() {
        let mut sys = Atari2600System::new();
        for port in 0..2 {
            sys.choose_controller(port, Some(ControllerKind::QuadTari));
        }
        assert_eq!(player_count(&sys), 4);
        for (player, button) in [V::Up, V::Down, V::Left, V::Right].into_iter().enumerate() {
            apply(&mut sys, player, &pad(&[button]));
        }
        assert!(sys.controller(0).up && !sys.controller(0).down);
        assert!(sys.controller(1).left && !sys.controller(1).right);
    }

    #[test]
    fn mouse_turns_the_first_paddle() {
        let mut sys = Atari2600System::new();
        sys.choose_controller(1, Some(ControllerKind::Paddles));
        assert!(uses_mouse(&sys));
        apply_mouse(&mut sys, [-150.0, 0.0], true);
        let c = sys.controller(1);
        assert!((c.paddles[0] - 0.75).abs() < 0.01 && c.paddle_buttons[0]);
        apply(&mut sys, 1, &pad(&[]));
        assert!(!sys.controller(1).paddle_buttons[0]);
    }

    #[test]
    fn mouse_and_stick_roll_the_ball() {
        let mut sys = Atari2600System::new();
        sys.choose_controller(0, Some(ControllerKind::TrakBall));
        assert!(uses_mouse(&sys));
        apply(&mut sys, 0, &pad(&[V::Right, V::Up]));
        assert_eq!(sys.controller(0).ball, [BALL_SPEED, BALL_WRAP - BALL_SPEED]);
        apply(&mut sys, 0, &pad(&[]));
        apply_mouse(&mut sys, [-10.0, 20.0], true);
        let c = sys.controller(0);
        assert_eq!(c.ball, [BALL_SPEED - 4.0, 8.0 - BALL_SPEED]);
        assert!(c.fire);
    }

    #[test]
    fn pointer_aims_the_light_gun() {
        let mut sys = Atari2600System::new();
        sys.choose_controller(0, Some(ControllerKind::LightGun));
        // The gun points at the pointer, so the mouse is not captured
        assert!(!uses_mouse(&sys));
        apply_pointer(&mut sys, Some([0.25, 0.5]), true);
        assert_eq!(sys.controller(0).aim, Some([0.25, 0.5]));
        assert!(sys.controller(0).fire);
        apply(&mut sys, 0, &pad(&[]));
        apply_pointer(&mut sys, None, false);
        assert_eq!(sys.controller(0).aim, None);
        assert!(!sys.controller(0).fire);
    }

    #[test]
    fn one_player_has_joystick_and_keypad() {
        let mut sys = Atari2600System::new();
        sys.choose_controller(1, Some(ControllerKind::Keypad));
        apply(&mut sys, 1, &pad(&[]));
        apply(
            &mut sys,
            0,
            &pad(&[V::Num1, V::NumStar, V::Num0, V::NumPound]),
        );
        assert_eq!(sys.controller(1).keys, 0b1110_0000_0001);
    }
}

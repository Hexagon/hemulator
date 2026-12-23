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

/// Port and paddle of each player
fn players(sys: &Atari2600System) -> impl Iterator<Item = (usize, usize)> + '_ {
    (0..2).flat_map(|port| {
        let count = match sys.controller_kind(port) {
            ControllerKind::Paddles => 2,
            _ => 1,
        };
        (0..count).map(move |paddle| (port, paddle))
    })
}

pub fn player_count(sys: &Atari2600System) -> usize {
    players(sys).count()
}

/// Whether the mouse can turn something
pub fn uses_mouse(sys: &Atari2600System) -> bool {
    (0..2).any(|port| is_turned(sys.controller_kind(port)))
}

fn is_turned(kind: ControllerKind) -> bool {
    matches!(kind, ControllerKind::Paddles | ControllerKind::Driving)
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
        _ => {}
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

/// Turn the first paddle or driving controller with the mouse. Called after
/// [`apply`], as the button adds to that of the controller.
pub fn apply_mouse(sys: &mut Atari2600System, motion: f32, button: bool) {
    let Some(port) = (0..2).find(|&port| is_turned(sys.controller_kind(port))) else {
        return;
    };
    let mut c = sys.controller(port);
    if sys.controller_kind(port) == ControllerKind::Paddles {
        c.paddles[0] = (c.paddles[0] - motion * PADDLE_MOUSE_SPEED).clamp(0.0, 1.0);
        c.paddle_buttons[0] |= button;
    } else {
        turn_dial(&mut c, motion * DIAL_MOUSE_SPEED);
        c.fire |= button;
    }
    sys.set_controller(port, c);
}

fn turn_dial(c: &mut Controller, steps: f32) {
    c.dial = (c.dial + steps).rem_euclid(16.0);
}

#[cfg(test)]
mod tests {
    use super::*;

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
    fn mouse_turns_the_first_paddle() {
        let mut sys = Atari2600System::new();
        sys.choose_controller(1, Some(ControllerKind::Paddles));
        assert!(uses_mouse(&sys));
        apply_mouse(&mut sys, -150.0, true);
        let c = sys.controller(1);
        assert!((c.paddles[0] - 0.75).abs() < 0.01 && c.paddle_buttons[0]);
        apply(&mut sys, 1, &pad(&[]));
        assert!(!sys.controller(1).paddle_buttons[0]);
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

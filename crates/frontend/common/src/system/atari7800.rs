use super::{AnySystem, Machine};
use crate::input::{PadState, VirtualButton as V};
use crate::loader;
use crate::rom_detect::SystemType;
use emu_atari7800::controller::ControllerKind;
use emu_atari7800::Atari7800System;
use std::error::Error;
use std::path::Path;

fn players(sys: &Atari7800System) -> impl Iterator<Item = (usize, usize)> + '_ {
    (0..2).flat_map(|port| {
        let count = if sys.controller_kind(port) == ControllerKind::Paddles {
            2
        } else {
            1
        };
        (0..count).map(move |paddle| (port, paddle))
    })
}

impl Machine for Atari7800System {
    fn system_type(&self) -> SystemType {
        SystemType::Atari7800
    }

    fn resolution(&self) -> (usize, usize) {
        self.display_size()
    }

    fn cpu_mhz(&self) -> f64 {
        1.79 // Atari 7800 6502C
    }

    fn controller_ports(&self) -> usize {
        players(self).count()
    }

    fn set_pad(&mut self, port: usize, pad: &PadState, _connected: bool) {
        use emu_atari7800::controller::{Controller, Switches};
        let player = port;
        let Some((port, paddle)) = players(self).nth(player) else {
            return;
        };
        let old = self.controller(port);
        let mut c = Controller {
            up: pad.pressed(V::Up),
            down: pad.pressed(V::Down),
            left: pad.pressed(V::Left),
            right: pad.pressed(V::Right),
            buttons: [pad.pressed(V::A), pad.pressed(V::B)],
            keys: pad.atari_keypad(),
            ..old
        };
        let turn = (pad.value(V::Right).max(pad.value(V::StickRight))
            - pad.value(V::Left).max(pad.value(V::StickLeft)))
        .clamp(-1.0, 1.0);
        match self.controller_kind(port) {
            ControllerKind::Paddles => {
                c.paddles[paddle] = (c.paddles[paddle] - turn / 45.0).clamp(0.0, 1.0);
                c.paddle_buttons[paddle] = pad.pressed(V::A);
            }
            kind if kind.rolls() => {
                let vertical = (pad.value(V::Down).max(pad.value(V::StickDown))
                    - pad.value(V::Up).max(pad.value(V::StickUp)))
                .clamp(-1.0, 1.0);
                let motion = if kind == ControllerKind::Driving {
                    [turn * 0.5, 0.0]
                } else {
                    [turn * 4.0, vertical * 4.0]
                };
                self.roll_controller(port, motion, false);
            }
            _ => {}
        }
        self.set_controller(port, c);
        // The first player has the switches on the console
        if player == 0 {
            self.set_switches(Switches {
                reset: pad.pressed(V::Start),
                select: pad.pressed(V::Select),
                pause: pad.pressed(V::X),
                ..self.switches()
            });
        }
    }

    fn mount_file(
        &mut self,
        mount_point_id: &str,
        data: &[u8],
        path: &Path,
    ) -> Result<(), Box<dyn Error>> {
        if mount_point_id.eq_ignore_ascii_case("cartridge") && loader::is_european(path) {
            return Ok(self.mount_european_cartridge(data)?);
        }
        AnySystem::mount(self, mount_point_id, data)
    }

    common_parts!();
}

#[cfg(test)]
mod tests {
    use super::*;

    fn pad(buttons: &[V]) -> PadState {
        let mut p = PadState::default();
        for &button in buttons {
            p.feed(button, 1.0);
        }
        p
    }

    #[test]
    fn four_paddles_and_mouse() {
        let mut sys = Atari7800System::new();
        sys.set_machine_option("controllers1", "Paddles").unwrap();
        sys.set_machine_option("controllers2", "Paddles").unwrap();
        assert_eq!(sys.controller_ports(), 4);
        for player in 0..4 {
            sys.set_pad(
                player,
                &pad(&[if player % 2 == 0 { V::Left } else { V::Right }, V::A]),
                true,
            );
        }
        for port in 0..2 {
            let c = sys.controller(port);
            assert!(c.paddles[0] > 0.5 && c.paddles[1] < 0.5);
            assert_eq!(c.paddle_buttons, [true; 2]);
        }
        sys.set_machine_option("controllers1", "Joystick").unwrap();
        let before = sys.controller(1).paddles[0];
        sys.roll([-60.0, 0.0], true);
        assert!((sys.controller(1).paddles[0] - before - 0.25).abs() < 0.001);
        assert!(sys.controller(1).paddle_buttons[0]);
    }

    #[test]
    fn both_keypads_receive_independent_input() {
        let mut sys = Atari7800System::new();
        for (port, id) in ["controllers1", "controllers2"].into_iter().enumerate() {
            sys.set_machine_option(id, "Keypad").unwrap();
            sys.set_pad(
                port,
                &pad(&[if port == 0 { V::Num1 } else { V::NumPound }]),
                true,
            );
        }
        assert_eq!(sys.controller(0).keys, 1);
        assert_eq!(sys.controller(1).keys, 1 << 11);
    }
}

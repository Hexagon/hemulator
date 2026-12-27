use super::Machine;
use crate::input::{PadState, VirtualButton as V};
use crate::rom_detect::SystemType;
use emu_atari5200::Atari5200System;

impl Machine for Atari5200System {
    fn system_type(&self) -> SystemType {
        SystemType::Atari5200
    }

    fn resolution(&self) -> (usize, usize) {
        (336, 240) // With overscan
    }

    fn cpu_mhz(&self) -> f64 {
        1.79 // Atari 5200 6502C
    }

    fn controller_ports(&self) -> usize {
        4
    }

    fn set_pad(&mut self, port: usize, pad: &PadState, _connected: bool) {
        use emu_atari5200::controller::{Controller, Key, KEYPAD};
        let (x, y) = pad.stick();
        let full = |b: V| pad.pressed(b) as i8 as f32;
        let mut c = Controller::default();
        c.set_stick(
            x + full(V::Right) - full(V::Left),
            -y + full(V::Down) - full(V::Up),
        );
        c.fire = pad.pressed(V::A);
        c.top_fire = pad.pressed(V::B);
        c.set_key(Key::Start, pad.pressed(V::Start));
        c.set_key(Key::Pause, pad.pressed(V::Select));
        c.set_key(Key::Reset, pad.pressed(V::Y));
        let keypad = pad.keypad_u16();
        for (bit, key) in KEYPAD.into_iter().enumerate() {
            c.set_key(key, keypad >> bit & 1 != 0);
        }
        self.set_controller(port, c);
    }

    common_parts!();
}

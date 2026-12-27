use super::Machine;
use crate::input::{PadState, VirtualButton as V};
use crate::rom_detect::SystemType;
use emu_chip8::Chip8System;

impl Machine for Chip8System {
    fn system_type(&self) -> SystemType {
        SystemType::Chip8
    }

    fn resolution(&self) -> (usize, usize) {
        (64, 32)
    }

    fn cpu_mhz(&self) -> f64 {
        0.0007 // CHIP-8 runs at ~700 instructions/sec
    }

    fn controller_ports(&self) -> usize {
        1
    }

    fn set_pad(&mut self, _port: usize, pad: &PadState, _connected: bool) {
        let keys = self.gamepad_keys();
        let map = [
            (V::Up, keys.up),
            (V::Down, keys.down),
            (V::Left, keys.left),
            (V::Right, keys.right),
            (V::A, keys.a),
            (V::B, keys.b),
        ];
        let pressed = map
            .iter()
            .filter(|(button, _)| pad.pressed(*button))
            .filter_map(|(_, key)| *key)
            .fold(pad.hex_keypad_u16(), |all, key| all | 1 << key);
        self.set_controller(pressed);
    }

    common_parts!();
}

use super::{pressed_bits, Machine};
use crate::input::{PadState, VirtualButton as V};
use crate::rom_detect::SystemType;
use emu_gb::GbSystem;

impl Machine for GbSystem {
    fn system_type(&self) -> SystemType {
        SystemType::GameBoy
    }

    fn resolution(&self) -> (usize, usize) {
        (160, 144)
    }

    fn cpu_mhz(&self) -> f64 {
        4.19 // Game Boy CPU
    }

    fn controller_ports(&self) -> usize {
        1
    }

    fn set_pad(&mut self, port: usize, pad: &PadState, _connected: bool) {
        use emu_gb::buttons as gb;
        if port == 0 {
            let map = [
                (V::Right, gb::RIGHT),
                (V::Left, gb::LEFT),
                (V::Up, gb::UP),
                (V::Down, gb::DOWN),
                (V::A, gb::A),
                (V::B, gb::B),
                (V::Select, gb::SELECT),
                (V::Start, gb::START),
            ];
            let pressed = pressed_bits(pad, &map);
            self.set_buttons(pressed);
            // The stick tilts cartridges with a sensor.
            let (x, y) = pad.stick();
            self.set_tilt([x, -y]);
        }
    }

    fn rumble(&self, port: usize) -> [u16; 2] {
        [if port == 0 && self.has_rumbled() {
            0xC000
        } else {
            0
        }; 2]
    }

    common_parts!();
}

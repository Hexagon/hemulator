use super::{pressed_bits, Machine};
use crate::input::{PadState, VirtualButton as V};
use crate::rom_detect::SystemType;
use emu_starling::{StarlingSystem, HEIGHT, WIDTH};

impl Machine for StarlingSystem {
    fn system_type(&self) -> SystemType {
        SystemType::Starling
    }

    fn resolution(&self) -> (usize, usize) {
        (WIDTH as usize, HEIGHT as usize)
    }

    fn cpu_mhz(&self) -> f64 {
        Self::CPU_MHZ
    }

    fn controller_ports(&self) -> usize {
        2
    }

    fn set_pad(&mut self, port: usize, pad: &PadState, _connected: bool) {
        use emu_starling::buttons as own;
        let map = [
            (V::Up, own::UP),
            (V::Down, own::DOWN),
            (V::Left, own::LEFT),
            (V::Right, own::RIGHT),
            (V::A, own::A),
            (V::B, own::B),
            (V::X, own::X),
            (V::Y, own::Y),
            (V::L, own::L),
            (V::R, own::R),
            (V::Start, own::START),
            (V::Select, own::SELECT),
        ];
        self.set_buttons(port, pressed_bits(pad, &map));
    }

    common_parts!();
}

use super::{pressed_bits, Machine};
use crate::input::{PadState, VirtualButton as V};
use crate::rom_detect::SystemType;
use emu_megadrive::MegaDriveSystem;

impl Machine for MegaDriveSystem {
    fn system_type(&self) -> SystemType {
        SystemType::MegaDrive
    }

    fn resolution(&self) -> (usize, usize) {
        (320, 224)
    }

    fn cpu_mhz(&self) -> f64 {
        7.67 // M68000
    }

    fn controller_ports(&self) -> usize {
        self.pad_count()
    }

    fn set_pad(&mut self, port: usize, pad: &PadState, _connected: bool) {
        use emu_megadrive::buttons as md;
        let map = [
            (V::Up, md::UP),
            (V::Down, md::DOWN),
            (V::Left, md::LEFT),
            (V::Right, md::RIGHT),
            (V::A, md::A),
            (V::B, md::B),
            (V::Select, md::C),
            (V::X, md::X),
            (V::Y, md::Y),
            (V::Z, md::Z),
            (V::Start, md::START),
            (V::L, md::MODE),
        ];
        let pressed = pressed_bits(pad, &map);
        self.set_buttons(port, pressed);
    }

    common_parts!();
}

use super::Machine;
use crate::input::PadState;
use crate::rom_detect::SystemType;
use emu_colecovision::ColecoVisionSystem;

impl Machine for ColecoVisionSystem {
    fn system_type(&self) -> SystemType {
        SystemType::ColecoVision
    }

    fn resolution(&self) -> (usize, usize) {
        (256, 192)
    }

    fn cpu_mhz(&self) -> f64 {
        3.58 // ColecoVision Z80A
    }

    fn controller_ports(&self) -> usize {
        2
    }

    fn set_pad(&mut self, port: usize, pad: &PadState, _connected: bool) {
        self.set_controller(port as u8 + 1, pad.standard_u8());
        self.set_keypad(port as u8 + 1, pad.keypad_u16());
    }

    common_parts!();
}

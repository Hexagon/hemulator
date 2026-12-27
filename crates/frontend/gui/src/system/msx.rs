use super::Machine;
use crate::input::PadState;
use crate::rom_detect::SystemType;
use emu_msx::{Model, MsxSystem};

impl Machine for MsxSystem {
    fn system_type(&self) -> SystemType {
        match self.model() {
            Model::Msx => SystemType::MSX,
            Model::Msx2 => SystemType::MSX2,
        }
    }

    fn resolution(&self) -> (usize, usize) {
        self.resolution()
    }

    fn cpu_mhz(&self) -> f64 {
        3.58 // MSX Z80A
    }

    fn controller_ports(&self) -> usize {
        2
    }

    fn set_pad(&mut self, port: usize, pad: &PadState, _connected: bool) {
        // The bits are A, B and the directions, as the system has them
        self.set_controller(port, pad.standard_u8() & 0xF3);
    }

    fn has_keyboard(&self) -> bool {
        true
    }

    common_parts!();
}

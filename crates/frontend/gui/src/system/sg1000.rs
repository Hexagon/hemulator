use super::Machine;
use crate::input::{PadState, VirtualButton};
use crate::rom_detect::SystemType;
use emu_sg1000::{Model, Sg1000System};

impl Machine for Sg1000System {
    fn system_type(&self) -> SystemType {
        match self.model() {
            Model::Sg1000 => SystemType::SG1000,
            Model::Sc3000 => SystemType::SC3000,
        }
    }

    fn resolution(&self) -> (usize, usize) {
        (256, 192)
    }

    fn cpu_mhz(&self) -> f64 {
        3.58 // SG-1000 Z80A
    }

    fn controller_ports(&self) -> usize {
        2
    }

    fn set_pad(&mut self, port: usize, pad: &PadState, _connected: bool) {
        // The bits are A, B and the directions, as the system has them
        self.set_controller(port, pad.standard_u8() & 0xF3);
        // The SC-3000 has the button on its keyboard
        if port == 0 && self.model() == Model::Sg1000 {
            self.set_pause_button(pad.pressed(VirtualButton::Start));
        }
    }

    fn has_keyboard(&self) -> bool {
        self.model() == Model::Sc3000
    }

    common_parts!();
}

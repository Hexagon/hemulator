use super::Machine;
use crate::input::PadState;
use crate::rom_detect::SystemType;
use emu_snes::SnesSystem;

impl Machine for SnesSystem {
    fn system_type(&self) -> SystemType {
        SystemType::SNES
    }

    fn resolution(&self) -> (usize, usize) {
        (256, 224)
    }

    fn cpu_mhz(&self) -> f64 {
        3.58 // SNES 65C816
    }

    fn controller_ports(&self) -> usize {
        2
    }

    fn set_pad(&mut self, port: usize, pad: &PadState, _connected: bool) {
        self.set_controller(port, pad.snes_u16());
    }

    common_parts!();
}

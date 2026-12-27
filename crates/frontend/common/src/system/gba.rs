use super::Machine;
use crate::input::PadState;
use crate::rom_detect::SystemType;
use hemu_gba::GbaSystem;

impl Machine for GbaSystem {
    fn system_type(&self) -> SystemType {
        SystemType::GBA
    }

    fn resolution(&self) -> (usize, usize) {
        (240, 160)
    }

    fn cpu_mhz(&self) -> f64 {
        16.78 // GBA ARM7TDMI
    }

    fn controller_ports(&self) -> usize {
        1
    }

    fn set_pad(&mut self, port: usize, pad: &PadState, _connected: bool) {
        if port == 0 {
            self.set_controller(pad.gba_u16());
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

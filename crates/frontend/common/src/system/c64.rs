use super::Machine;
use crate::c64;
use crate::input::PadState;
use crate::rom_detect::SystemType;
use emu_c64::C64System;

impl Machine for C64System {
    fn system_type(&self) -> SystemType {
        SystemType::C64
    }

    fn resolution(&self) -> (usize, usize) {
        self.resolution()
    }

    fn cpu_mhz(&self) -> f64 {
        0.985 // MOS 6510
    }

    fn controller_ports(&self) -> usize {
        c64::player_count(self)
    }

    fn set_pad(&mut self, _port: usize, _pad: &PadState, _connected: bool) {
        // The control ports belong to the keyboard: see `apply_c64_input`
    }

    fn has_keyboard(&self) -> bool {
        true
    }

    common_parts!();
}

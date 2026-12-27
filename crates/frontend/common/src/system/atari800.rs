use super::Machine;
use crate::input::PadState;
use crate::rom_detect::SystemType;
use emu_atari800::Atari800System;

impl Machine for Atari800System {
    fn system_type(&self) -> SystemType {
        SystemType::Atari800
    }

    fn resolution(&self) -> (usize, usize) {
        (336, 240) // With overscan
    }

    fn cpu_mhz(&self) -> f64 {
        1.79 // Atari 800 6502C
    }

    fn controller_ports(&self) -> usize {
        self.controller_ports()
    }

    fn set_pad(&mut self, port: usize, pad: &PadState, _connected: bool) {
        self.set_controller(port, pad.standard_u8());
    }

    fn has_keyboard(&self) -> bool {
        true
    }

    common_parts!();
}

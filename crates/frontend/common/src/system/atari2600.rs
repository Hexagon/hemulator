use super::Machine;
use crate::atari2600_input;
use crate::input::PadState;
use crate::rom_detect::SystemType;
use emu_atari2600::Atari2600System;

impl Machine for Atari2600System {
    fn system_type(&self) -> SystemType {
        SystemType::Atari2600
    }

    fn resolution(&self) -> (usize, usize) {
        self.display_size()
    }

    fn cpu_mhz(&self) -> f64 {
        1.19 // Atari 2600 6507
    }

    fn controller_ports(&self) -> usize {
        atari2600_input::player_count(self)
    }

    fn set_pad(&mut self, port: usize, pad: &PadState, _connected: bool) {
        atari2600_input::apply(self, port, pad);
    }

    common_parts!();
}

use super::{AnySystem, Machine};
use crate::input::{PadState, VirtualButton as V};
use crate::loader;
use crate::rom_detect::SystemType;
use emu_atari7800::Atari7800System;
use std::error::Error;
use std::path::Path;

impl Machine for Atari7800System {
    fn system_type(&self) -> SystemType {
        SystemType::Atari7800
    }

    fn resolution(&self) -> (usize, usize) {
        self.display_size()
    }

    fn cpu_mhz(&self) -> f64 {
        1.79 // Atari 7800 6502C
    }

    fn controller_ports(&self) -> usize {
        2
    }

    fn set_pad(&mut self, port: usize, pad: &PadState, _connected: bool) {
        use emu_atari7800::controller::{Controller, Switches};
        self.set_controller(
            port,
            Controller {
                up: pad.pressed(V::Up),
                down: pad.pressed(V::Down),
                left: pad.pressed(V::Left),
                right: pad.pressed(V::Right),
                buttons: [pad.pressed(V::A), pad.pressed(V::B)],
            },
        );
        // The first player has the switches on the console
        if port == 0 {
            self.set_switches(Switches {
                reset: pad.pressed(V::Start),
                select: pad.pressed(V::Select),
                pause: pad.pressed(V::X),
                ..self.switches()
            });
        }
    }

    fn mount_file(
        &mut self,
        mount_point_id: &str,
        data: &[u8],
        path: &Path,
    ) -> Result<(), Box<dyn Error>> {
        if mount_point_id.eq_ignore_ascii_case("cartridge") && loader::is_european(path) {
            return Ok(self.mount_european_cartridge(data)?);
        }
        AnySystem::mount(self, mount_point_id, data)
    }

    common_parts!();
}

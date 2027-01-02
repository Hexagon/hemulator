use super::{AnySystem, Machine};
use crate::archive;
use crate::input::PadState;
use crate::rom_detect::SystemType;
use emu_pc64::{Pc64System, DISC_MOUNT};
use std::error::Error;
use std::path::Path;

impl Machine for Pc64System {
    fn system_type(&self) -> SystemType {
        SystemType::PC64
    }

    fn resolution(&self) -> (usize, usize) {
        (640, 480)
    }

    /// That of the host, which is not known
    fn cpu_mhz(&self) -> f64 {
        0.0
    }

    fn controller_ports(&self) -> usize {
        1
    }

    /// There is no port for a game controller yet.
    fn set_pad(&mut self, _port: usize, _pad: &PadState, _connected: bool) {}

    fn mount_file(
        &mut self,
        mount_point_id: &str,
        data: &[u8],
        path: &Path,
    ) -> Result<(), Box<dyn Error>> {
        if mount_point_id == DISC_MOUNT {
            self.insert_disc(Some(archive::open_disc(path, data)?));
            return Ok(());
        }
        AnySystem::mount(self, mount_point_id, data)
    }

    fn has_keyboard(&self) -> bool {
        true
    }

    fn is_off(&self) -> bool {
        self.is_off()
    }

    common_parts!();
}

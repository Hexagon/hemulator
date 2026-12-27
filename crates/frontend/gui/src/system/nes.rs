use super::{AnySystem, Machine};
use crate::input::PadState;
use crate::loader;
use crate::rom_detect::SystemType;
use emu_nes::NesSystem;
use std::error::Error;
use std::path::Path;

impl Machine for NesSystem {
    fn system_type(&self) -> SystemType {
        SystemType::NES
    }

    fn resolution(&self) -> (usize, usize) {
        (256, 240)
    }

    fn cpu_mhz(&self) -> f64 {
        1.79 // NTSC NES CPU
    }

    fn controller_ports(&self) -> usize {
        2
    }

    fn set_pad(&mut self, port: usize, pad: &PadState, _connected: bool) {
        self.set_controller(port, pad.standard_u8());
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

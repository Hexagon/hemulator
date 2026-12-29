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
        self.resolution()
    }

    fn cpu_mhz(&self) -> f64 {
        1.79 // NTSC NES CPU
    }

    fn controller_ports(&self) -> usize {
        self.pad_count()
    }

    fn set_pad(&mut self, port: usize, pad: &PadState, _connected: bool) {
        self.set_controller(port, pad.standard_u8());
        if port == 0 {
            // The keys are in the order 0 to 9, * and #, and 0 is spot 10.
            let keys = pad.keypad_u16();
            self.set_mat(keys >> 1 & 0x1FF | (keys & 1) << 9 | keys & 0xC00);
        }
    }

    fn mount_file(
        &mut self,
        mount_point_id: &str,
        data: &[u8],
        path: &Path,
    ) -> Result<(), Box<dyn Error>> {
        if !mount_point_id.eq_ignore_ascii_case("cartridge") {
            return AnySystem::mount(self, mount_point_id, data);
        }
        if loader::is_european(path) {
            self.mount_european_cartridge(data)?;
        } else {
            AnySystem::mount(self, mount_point_id, data)?;
        }
        let name = path.file_stem().unwrap_or_default();
        self.set_game_name(&name.to_string_lossy());
        Ok(())
    }

    common_parts!();
}

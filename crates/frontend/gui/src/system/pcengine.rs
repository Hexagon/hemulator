use super::{pressed_bits, AnySystem, Machine};
use crate::archive;
use crate::input::{PadState, VirtualButton as V};
use crate::rom_detect::SystemType;
use emu_pcengine::PcEngineSystem;
use std::error::Error;
use std::path::Path;

impl Machine for PcEngineSystem {
    fn system_type(&self) -> SystemType {
        SystemType::PcEngine
    }

    fn resolution(&self) -> (usize, usize) {
        (256, 224) // Most games
    }

    fn cpu_mhz(&self) -> f64 {
        7.16 // HuC6280
    }

    fn controller_ports(&self) -> usize {
        emu_pcengine::PADS
    }

    fn set_pad(&mut self, port: usize, pad: &PadState, _connected: bool) {
        use emu_pcengine::buttons as pce;
        let map = [
            (V::Up, pce::UP),
            (V::Down, pce::DOWN),
            (V::Left, pce::LEFT),
            (V::Right, pce::RIGHT),
            (V::A, pce::I),
            (V::B, pce::II),
            (V::Select, pce::SELECT),
            (V::Start, pce::RUN),
            (V::Y, pce::III),
            (V::X, pce::IV),
            (V::L, pce::V),
            (V::R, pce::VI),
        ];
        let pressed = pressed_bits(pad, &map);
        self.set_buttons(port, pressed);
    }

    fn mount_file(
        &mut self,
        mount_point_id: &str,
        data: &[u8],
        path: &Path,
    ) -> Result<(), Box<dyn Error>> {
        if mount_point_id == "disc" {
            self.insert_disc(archive::open_disc(path, data)?);
            return Ok(());
        }
        let is_supergrafx = path
            .extension()
            .is_some_and(|extension| extension.eq_ignore_ascii_case("sgx"));
        if mount_point_id == "Cartridge" && is_supergrafx {
            return Ok(self.mount_supergrafx_card(data)?);
        }
        AnySystem::mount(self, mount_point_id, data)
    }

    common_parts!();
}

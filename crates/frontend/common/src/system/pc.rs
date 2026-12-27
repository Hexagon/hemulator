use super::{AnySystem, Machine};
use crate::archive;
use crate::input::{PadState, VirtualButton as V};
use crate::rom_detect::SystemType;
use emu_pc::PcSystem;
use std::error::Error;
use std::path::Path;

impl Machine for PcSystem {
    fn system_type(&self) -> SystemType {
        SystemType::PC
    }

    fn resolution(&self) -> (usize, usize) {
        (320, 200)
    }

    fn cpu_mhz(&self) -> f64 {
        self.cpu_speed_mhz()
    }

    fn controller_ports(&self) -> usize {
        2
    }

    fn set_pad(&mut self, port: usize, pad: &PadState, connected: bool) {
        let (x, y) = pad.stick();
        let full = |b: V| pad.pressed(b) as i8 as f32;
        let joystick = emu_pc::Joystick {
            x: x + full(V::Right) - full(V::Left),
            y: -y + full(V::Down) - full(V::Up),
            buttons: [V::A, V::B, V::X, V::Y].map(|b| pad.pressed(b)),
        };
        self.set_joystick(port, connected.then_some(joystick));
    }

    fn mount_file(
        &mut self,
        mount_point_id: &str,
        data: &[u8],
        path: &Path,
    ) -> Result<(), Box<dyn Error>> {
        if mount_point_id == "CDROM" {
            self.insert_disc(archive::open_disc(path, data)?);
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

    fn update_post_screen(&mut self) {
        self.update_post_screen();
    }

    common_parts!();
}

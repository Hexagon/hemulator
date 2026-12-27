use super::{pressed_bits, AnySystem, Machine};
use crate::archive;
use crate::input::{PadState, VirtualButton as V};
use crate::rom_detect::SystemType;
use emu_saturn::SaturnSystem;
use std::error::Error;
use std::path::Path;

impl Machine for SaturnSystem {
    fn system_type(&self) -> SystemType {
        SystemType::Saturn
    }

    fn resolution(&self) -> (usize, usize) {
        (320, 224) // Most games
    }

    fn cpu_mhz(&self) -> f64 {
        28.64 // SH-2
    }

    fn controller_ports(&self) -> usize {
        2
    }

    fn set_pad(&mut self, port: usize, pad: &PadState, connected: bool) {
        use emu_saturn::smpc::{button, PadKind};
        // The 3D Control Pad once the stick is used: older games do not
        // know it
        let (x, y) = pad.stick();
        let analog = x.abs().max(y.abs()) > 0.5;
        let is_analog = self
            .pad_mut(port)
            .is_some_and(|pad| pad.kind == PadKind::Analog);
        // Port 2 gets a controller once a gamepad is assigned to it
        self.set_pad_kind(
            port,
            (port == 0 || connected).then_some(if analog || is_analog {
                PadKind::Analog
            } else {
                PadKind::Digital
            }),
        );
        let map = [
            (V::Up, button::UP),
            (V::Down, button::DOWN),
            (V::Left, button::LEFT),
            (V::Right, button::RIGHT),
            (V::Start, button::START),
            (V::A, button::A),
            (V::B, button::B),
            (V::Select, button::C),
            (V::X, button::X),
            (V::Y, button::Y),
            (V::Z, button::Z),
            (V::L, button::L),
            (V::R, button::R),
        ];
        if let Some(p) = self.pad_mut(port) {
            p.buttons = pressed_bits(pad, &map);
            let axis = |v: f32| ((v.clamp(-1.0, 1.0) + 1.0) * 127.5).round() as u8;
            p.stick = [axis(x), axis(-y)];
            p.triggers = [V::R, V::L].map(|v| (pad.value(v) * 255.0) as u8);
        }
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
        AnySystem::mount(self, mount_point_id, data)
    }

    common_parts!();
}

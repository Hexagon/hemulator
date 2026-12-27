use super::{pressed_bits, AnySystem, Machine};
use crate::archive;
use crate::input::{PadState, VirtualButton as V};
use crate::rom_detect::SystemType;
use emu_ps1::Ps1System;
use std::error::Error;
use std::path::Path;

impl Machine for Ps1System {
    fn system_type(&self) -> SystemType {
        SystemType::PS1
    }

    fn resolution(&self) -> (usize, usize) {
        (320, 240)
    }

    fn cpu_mhz(&self) -> f64 {
        33.87 // PS1 R3000A
    }

    fn controller_ports(&self) -> usize {
        2
    }

    fn set_pad(&mut self, port: usize, pad: &PadState, connected: bool) {
        use emu_ps1::pad::{buttons as pb, PadInput, PadKind};
        // Port 2 gets a controller once a gamepad is assigned to it.
        if port == 1 {
            self.set_pad_kind(1, connected.then_some(PadKind::DualShock));
        }
        let map = [
            (V::Select, pb::SELECT),
            (V::L3, pb::L3),
            (V::R3, pb::R3),
            (V::Start, pb::START),
            (V::Up, pb::UP),
            (V::Right, pb::RIGHT),
            (V::Down, pb::DOWN),
            (V::Left, pb::LEFT),
            (V::L2, pb::L2),
            (V::R2, pb::R2),
            (V::L, pb::L1),
            (V::R, pb::R1),
            (V::X, pb::TRIANGLE),
            (V::A, pb::CIRCLE),
            (V::B, pb::CROSS),
            (V::Y, pb::SQUARE),
        ];
        let buttons = pressed_bits(pad, &map);
        // -1..1 (up positive) to 00h..FFh (up = 00h)
        let axis = |v: f32| ((v.clamp(-1.0, 1.0) + 1.0) * 127.5).round() as u8;
        let (lx, ly) = pad.stick();
        let (rx, ry) = pad.right_stick();
        self.set_pad_input(
            port,
            PadInput {
                buttons,
                left_x: axis(lx),
                left_y: axis(-ly),
                right_x: axis(rx),
                right_y: axis(-ry),
            },
        );
        if let Some(p) = self.pad_mut(port) {
            p.set_analog_button(pad.pressed(V::Analog));
        }
    }

    fn mount_file(
        &mut self,
        mount_point_id: &str,
        data: &[u8],
        path: &Path,
    ) -> Result<(), Box<dyn Error>> {
        if mount_point_id == "disc" && !data.starts_with(b"PS-X EXE") {
            self.insert_disc(archive::open_disc(path, data)?);
            return Ok(());
        }
        AnySystem::mount(self, mount_point_id, data)
    }

    fn rumble(&self, port: usize) -> [u16; 2] {
        let (small, large) = self.pad(port).map_or((false, 0), |pad| pad.rumble);
        [u16::from(large) * 0x101, if small { 0xFFFF } else { 0 }]
    }

    common_parts!();
}

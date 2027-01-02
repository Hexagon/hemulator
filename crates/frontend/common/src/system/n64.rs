use super::Machine;
use crate::input::{PadState, VirtualButton as V};
use crate::rom_detect::SystemType;
use crate::settings::Settings;
use emu_n64::N64System;

/// Create an N64 system. The RDP is emulated in software and renders into
/// RDRAM, so no GL context is needed.
pub fn create(settings: &Settings) -> N64System {
    let mut system = N64System::new();

    // Apply system-specific settings from config.json "extra" field
    // Example: "n64_frame_cycles": 100000 in config.json
    if let Some(cycles_value) = settings.extra.get("n64_frame_cycles") {
        if let Some(cycles) = cycles_value.as_u64() {
            system.set_frame_cycles(cycles as u32);
        }
    }
    system
}

impl Machine for N64System {
    fn system_type(&self) -> SystemType {
        SystemType::N64
    }

    fn resolution(&self) -> (usize, usize) {
        (320, 240)
    }

    fn cpu_mhz(&self) -> f64 {
        93.75 // N64 R4300i
    }

    fn controller_ports(&self) -> usize {
        4
    }

    fn set_pad(&mut self, port: usize, pad: &PadState, connected: bool) {
        let mut st = emu_n64::ControllerState::default();
        let b = &mut st.buttons;
        b.a = pad.pressed(V::A);
        b.b = pad.pressed(V::B);
        b.z = pad.pressed(V::Z);
        b.start = pad.pressed(V::Start);
        b.d_up = pad.pressed(V::Up);
        b.d_down = pad.pressed(V::Down);
        b.d_left = pad.pressed(V::Left);
        b.d_right = pad.pressed(V::Right);
        b.l = pad.pressed(V::L);
        b.r = pad.pressed(V::R);
        b.c_up = pad.pressed(V::CUp);
        b.c_down = pad.pressed(V::CDown);
        b.c_left = pad.pressed(V::CLeft);
        b.c_right = pad.pressed(V::CRight);
        (st.stick_x, st.stick_y) = pad.n64_stick();
        self.set_controller_connected(port, connected);
        match port {
            0 => self.set_controller1(st),
            1 => self.set_controller2(st),
            2 => self.set_controller3(st),
            3 => self.set_controller4(st),
            _ => {}
        }
    }

    fn set_picture_noise(&mut self, on: bool) {
        self.set_noise(on);
    }

    fn rumble(&self, port: usize) -> [u16; 2] {
        [if self.is_rumbling(port) { 0xC000 } else { 0 }; 2]
    }

    common_parts!();
}

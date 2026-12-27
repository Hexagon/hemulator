use super::{AnySystem, Machine};
use crate::input::PadState;
use crate::loader;
use crate::rom_detect::SystemType;
use emu_sms::SmsSystem;
use std::error::Error;
use std::path::Path;

impl Machine for SmsSystem {
    fn system_type(&self) -> SystemType {
        if self.is_game_gear() {
            SystemType::GameGear
        } else {
            SystemType::SMS
        }
    }

    fn resolution(&self) -> (usize, usize) {
        if self.is_game_gear() {
            (160, 144)
        } else {
            (256, 192)
        }
    }

    fn cpu_mhz(&self) -> f64 {
        3.58 // SMS Z80A
    }

    fn controller_ports(&self) -> usize {
        2
    }

    fn set_pad(&mut self, port: usize, pad: &PadState, _connected: bool) {
        let state = pad.standard_u8();
        // SMS has 2 controller ports
        // Remap from NES-format (active-high) to SMS port $DC format (active-low)
        // NES bits: A(0) B(1) Select(2) Start(3) Up(4) Down(5) Left(6) Right(7)
        // SMS bits: Up(0) Down(1) Left(2) Right(3) B1(4) B2(5) [6-7 unused for port 1]
        let mut sms_state: u8 = 0xFF; // All released (active-low)
        if state & 0x10 != 0 {
            sms_state &= !0x01;
        } // Up
        if state & 0x20 != 0 {
            sms_state &= !0x02;
        } // Down
        if state & 0x40 != 0 {
            sms_state &= !0x04;
        } // Left
        if state & 0x80 != 0 {
            sms_state &= !0x08;
        } // Right
        if state & 0x02 != 0 {
            sms_state &= !0x10;
        } // B -> Button 1 (fire)
        if state & 0x01 != 0 {
            sms_state &= !0x20;
        } // A -> Button 2
        if port == 0 {
            // START on the Game Gear, PAUSE on the Master System
            let start = state & 0x08 != 0;
            self.set_gg_start_button(start);
            self.set_pause_button(start);
        }
        if port == 0 {
            self.set_controller_1(sms_state);
        } else if port == 1 {
            self.set_controller_2(sms_state);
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

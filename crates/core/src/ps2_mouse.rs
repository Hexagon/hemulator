//! PS/2 mouse for the auxiliary port of the 8042 ([`crate::kbc_8042`])
//!
//! A mouse with three buttons and a wheel. It answers commands, and in stream
//! mode it sends a packet when it is moved or a button changes:
//!
//! | byte | bit 7 | bit 6 | bit 5 | bit 4 | bit 3 | bit 2 | bit 1 | bit 0 |
//! |------|-------|-------|-------|-------|-------|-------|-------|-------|
//! | 0    | y overflow | x overflow | y sign | x sign | 1 | middle | right | left |
//! | 1    | x movement ||||||||
//! | 2    | y movement, positive away from the user ||||||||
//! | 3    | wheel, only after its driver has asked for it ||||||||
//!
//! The driver asks for the wheel by setting the sample rates 200, 100 and 80.
//! The mouse then identifies itself as 3 instead of 0.
//!
//! Host movement adds up between packets, which are sent as fast as the
//! controller takes them: the sample rate is stored but not used, and so are the
//! resolution and the scaling.
//!
//! # References
//! - IBM PS/2 Hardware Interface Technical Reference, "Mouse"
//! - Synaptics PS/2 TouchPad Interfacing Guide (510-000005), section 3
//! - Microsoft, "Extending the IntelliMouse protocol"

use crate::kbc_8042::Ps2AuxDevice;
use serde::{Deserialize, Serialize};
use std::collections::VecDeque;

const ACKNOWLEDGE: u8 = 0xFA;
const RESEND: u8 = 0xFE;
const ERROR: u8 = 0xFC;
const SELF_TEST_PASSED: u8 = 0xAA;

/// Most movement that waits to be sent, so that a program that stops for a
/// while does not get all of it later
const MAX_WAITING: i32 = 4096;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Ps2Mouse {
    /// Movement not sent yet, y positive away from the user
    movement: (i32, i32),
    wheel: i32,
    /// Bits 0 to 2: left, right, middle; now, and as sent last
    buttons: u8,
    sent_buttons: u8,
    is_streaming: bool,
    /// Packets only when the host asks (EBh)
    is_remote: bool,
    /// Sends back what it gets
    is_wrapping: bool,
    has_wheel: bool,
    /// Twice the movement (E7h)
    scaling: bool,
    resolution: u8,
    /// The last three sample rates
    rates: [u8; 3],
    /// Command that waits for its parameter
    command: Option<u8>,
    out: VecDeque<u8>,
    last: Vec<u8>,
}

impl Default for Ps2Mouse {
    fn default() -> Self {
        Self::new()
    }
}

impl Ps2Mouse {
    pub fn new() -> Self {
        let mut mouse = Self {
            movement: (0, 0),
            wheel: 0,
            buttons: 0,
            sent_buttons: 0,
            is_streaming: false,
            is_remote: false,
            is_wrapping: false,
            has_wheel: false,
            scaling: false,
            resolution: 2,
            rates: [100; 3],
            command: None,
            out: VecDeque::new(),
            last: Vec::new(),
        };
        mouse.set_defaults();
        mouse
    }

    fn set_defaults(&mut self) {
        self.is_streaming = false;
        self.is_remote = false;
        self.scaling = false;
        self.resolution = 2;
        self.rates = [100; 3];
        self.forget_movement();
    }

    fn forget_movement(&mut self) {
        self.movement = (0, 0);
        self.wheel = 0;
        self.sent_buttons = self.buttons;
    }

    fn id(&self) -> u8 {
        if self.has_wheel {
            3
        } else {
            0
        }
    }

    fn answer(&mut self, bytes: &[u8]) {
        self.out.extend(bytes);
        self.last = bytes.to_vec();
    }

    fn packet(&mut self) -> Vec<u8> {
        let (x, y) = self.movement;
        let (dx, dy) = (x.clamp(-255, 255), y.clamp(-255, 255));
        self.movement = (x - dx, y - dy);
        self.sent_buttons = self.buttons;
        let signs = ((dx < 0) as u8) << 4 | ((dy < 0) as u8) << 5;
        let mut packet = vec![0x08 | signs | self.buttons, dx as u8, dy as u8];
        if self.has_wheel {
            let dz = self.wheel.clamp(-8, 7);
            self.wheel -= dz;
            packet.push(dz as u8);
        }
        packet
    }

    fn parameter(&mut self, command: u8, v: u8) {
        match (command, v) {
            (0xE8, 0..=3) => self.resolution = v,
            (0xF3, 10 | 20 | 40 | 60 | 80 | 100 | 200) => {
                self.rates = [self.rates[1], self.rates[2], v];
                self.has_wheel |= self.rates == [200, 100, 80];
            }
            _ => {
                // Another try is allowed
                self.command = Some(command);
                return self.answer(&[RESEND]);
            }
        }
        self.answer(&[ACKNOWLEDGE]);
    }
}

impl Ps2AuxDevice for Ps2Mouse {
    fn save_state(&self) -> serde_json::Value {
        serde_json::to_value(self).unwrap_or_default()
    }

    fn load_state(&mut self, state: &serde_json::Value) -> Result<(), serde_json::Error> {
        *self = Self::deserialize(state)?;
        Ok(())
    }

    fn write(&mut self, byte: u8) {
        self.out.clear();
        if self.is_wrapping && !matches!(byte, 0xEC | 0xFF) {
            return self.answer(&[byte]);
        }
        if let Some(command) = self.command.take() {
            if byte < 0xE6 {
                return self.parameter(command, byte);
            }
        }
        match byte {
            0xE6 | 0xE7 => self.scaling = byte == 0xE7,
            0xE8 | 0xF3 => self.command = Some(byte),
            0xE9 => {
                let mode = (self.is_remote as u8) << 6
                    | (self.is_streaming as u8) << 5
                    | (self.scaling as u8) << 4;
                // The bits of the buttons are the other way around than in packets.
                let buttons = self.buttons >> 1 & 1 | self.buttons >> 1 & 2 | self.buttons << 2 & 4;
                let status = [ACKNOWLEDGE, mode | buttons, self.resolution, self.rates[2]];
                return self.answer(&status);
            }
            0xEA => {
                self.is_remote = false;
                self.forget_movement();
            }
            0xEB => {
                let mut data = vec![ACKNOWLEDGE];
                data.extend(self.packet());
                return self.answer(&data);
            }
            0xEC => self.is_wrapping = false,
            0xEE => self.is_wrapping = true,
            0xF0 => {
                self.is_remote = true;
                self.forget_movement();
            }
            0xF2 => return self.answer(&[ACKNOWLEDGE, self.id()]),
            0xF4 => {
                self.is_streaming = true;
                self.forget_movement();
            }
            0xF5 => self.is_streaming = false,
            0xF6 => self.set_defaults(),
            0xFE => {
                self.out.extend(&self.last);
                return;
            }
            0xFF => {
                self.reset();
                return self.answer(&[ACKNOWLEDGE, SELF_TEST_PASSED, 0]);
            }
            _ => return self.answer(&[ERROR]),
        }
        self.answer(&[ACKNOWLEDGE]);
    }

    fn read(&mut self) -> Option<u8> {
        let has_news =
            self.movement != (0, 0) || self.wheel != 0 || self.buttons != self.sent_buttons;
        let may_send = self.is_streaming && !self.is_remote && !self.is_wrapping;
        if self.out.is_empty() && has_news && may_send && self.command.is_none() {
            let packet = self.packet();
            self.answer(&packet);
        }
        self.out.pop_front()
    }

    fn reset(&mut self) {
        self.set_defaults();
        self.is_wrapping = false;
        self.has_wheel = false;
        self.command = None;
        self.out.clear();
    }

    fn motion(&mut self, dx: i32, dy: i32) {
        let add = |sum: i32, n: i32| sum.saturating_add(n).clamp(-MAX_WAITING, MAX_WAITING);
        self.movement = (add(self.movement.0, dx), add(self.movement.1, -dy));
    }

    fn buttons(&mut self, left: bool, right: bool, middle: bool) {
        self.buttons = left as u8 | (right as u8) << 1 | (middle as u8) << 2;
    }

    fn wheel(&mut self, steps: i32) {
        self.wheel = self.wheel.saturating_add(steps).clamp(-64, 64);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn send(mouse: &mut Ps2Mouse, bytes: &[u8]) -> Vec<u8> {
        let mut answers = Vec::new();
        for byte in bytes {
            mouse.write(*byte);
            answers.extend(std::iter::from_fn(|| mouse.read()));
        }
        answers
    }

    fn packets(mouse: &mut Ps2Mouse) -> Vec<u8> {
        std::iter::from_fn(|| mouse.read()).collect()
    }

    #[test]
    fn it_answers_a_reset_and_sends_nothing_until_enabled() {
        let mut mouse = Ps2Mouse::new();
        mouse.motion(5, 5);
        assert_eq!(packets(&mut mouse), [0u8; 0]);
        assert_eq!(send(&mut mouse, &[0xFF]), [0xFA, 0xAA, 0x00]);
        assert_eq!(send(&mut mouse, &[0xF2]), [0xFA, 0x00]);
        assert_eq!(send(&mut mouse, &[0xF4]), [0xFA]);
        // Towards the user is negative
        mouse.motion(5, 3);
        mouse.buttons(true, false, false);
        assert_eq!(packets(&mut mouse), [0x29, 5, 0xFD]);
        mouse.buttons(false, true, true);
        assert_eq!(packets(&mut mouse), [0x0E, 0, 0]);
        assert_eq!(packets(&mut mouse), [0u8; 0]);
        send(&mut mouse, &[0xF5]);
        mouse.motion(1, 0);
        assert_eq!(packets(&mut mouse), [0u8; 0]);
    }

    #[test]
    fn long_movements_take_several_packets() {
        let mut mouse = Ps2Mouse::new();
        send(&mut mouse, &[0xF4]);
        mouse.motion(-300, -260);
        assert_eq!(packets(&mut mouse), [0x18, 0x01, 0xFF, 0x18, 0xD3, 5]);
    }

    #[test]
    fn the_wheel_is_there_after_three_sample_rates() {
        let mut mouse = Ps2Mouse::new();
        let knock = [0xF3, 200, 0xF3, 100, 0xF3, 80];
        assert_eq!(send(&mut mouse, &knock), [0xFA; 6]);
        assert_eq!(send(&mut mouse, &[0xF2, 0xF4]), [0xFA, 3, 0xFA]);
        mouse.wheel(-1);
        assert_eq!(packets(&mut mouse), [0x08, 0, 0, 0xFF]);
        send(&mut mouse, &[0xFF]);
        assert_eq!(send(&mut mouse, &[0xF2]), [0xFA, 0]);
    }

    #[test]
    fn status_remote_mode_and_wrong_commands() {
        let mut mouse = Ps2Mouse::new();
        send(&mut mouse, &[0xE8, 3, 0xF3, 60, 0xE7, 0xF0]);
        mouse.buttons(true, false, false);
        assert_eq!(send(&mut mouse, &[0xE9]), [0xFA, 0x54, 3, 60]);
        mouse.motion(2, 0);
        assert_eq!(packets(&mut mouse), [0u8; 0]);
        assert_eq!(send(&mut mouse, &[0xEB]), [0xFA, 0x09, 2, 0]);
        assert_eq!(send(&mut mouse, &[0xFE]), [0xFA, 0x09, 2, 0]);
        assert_eq!(send(&mut mouse, &[0xE8, 9]), [0xFA, 0xFE]);
        assert_eq!(send(&mut mouse, &[1, 0xE1]), [0xFA, 0xFC]);
        assert_eq!(send(&mut mouse, &[0xEE, 0x12, 0xEC]), [0xFA, 0x12, 0xFA]);
    }
}

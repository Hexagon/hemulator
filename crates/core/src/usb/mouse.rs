//! A USB mouse with three buttons and a wheel
//!
//! It is a device of the human interface class (HID) that also works with the simple
//! protocol for a BIOS, which has no wheel. A driver learns the form of the reports from
//! the report descriptor.
//!
//! References: Device Class Definition for Human Interface Devices, version 1.11,
//! chapters 4 to 7 and appendix B.2 and E.10; HID Usage Tables 1.12, chapters 4 and 12.

use super::{Class, Peripheral, Request};
use serde::{Deserialize, Serialize};

pub type UsbMouse = Peripheral<Mouse>;

const LOW_SPEED_PACKET: u8 = 8;
/// Time between two questions of the host, in milliseconds
const INTERVAL: u8 = 10;

/// Buttons 1 to 3, movement in X and Y, and the wheel, each as one byte
const REPORT: [u8; 52] = [
    0x05, 0x01, // Usage page: generic desktop
    0x09, 0x02, // Usage: mouse
    0xA1, 0x01, // Collection: application
    0x09, 0x01, //   Usage: pointer
    0xA1, 0x00, //   Collection: physical
    0x05, 0x09, //     Usage page: buttons
    0x19, 0x01, //     From button 1
    0x29, 0x03, //     to button 3
    0x15, 0x00, //     Values from 0
    0x25, 0x01, //     to 1
    0x95, 0x03, //     Three
    0x75, 0x01, //     of one bit
    0x81, 0x02, //     Input: absolute
    0x95, 0x01, //     One
    0x75, 0x05, //     of five bits
    0x81, 0x03, //     Input: constant
    0x05, 0x01, //     Usage page: generic desktop
    0x09, 0x30, //     Usage: X
    0x09, 0x31, //     Usage: Y
    0x09, 0x38, //     Usage: wheel
    0x15, 0x81, //     Values from -127
    0x25, 0x7F, //     to 127
    0x75, 0x08, //     Eight bits
    0x95, 0x03, //     three times
    0x81, 0x06, //     Input: relative
    0xC0, 0xC0, // End of the collections
];

const HID: [u8; 9] = [9, 0x21, 0x10, 0x01, 0, 1, 0x22, REPORT.len() as u8, 0];

const GET_REPORT: u8 = 1;
const GET_IDLE: u8 = 2;
const GET_PROTOCOL: u8 = 3;
const SET_IDLE: u8 = 10;
const SET_PROTOCOL: u8 = 11;

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct Mouse {
    buttons: u8,
    /// What the host has been told
    sent_buttons: u8,
    /// Movement and wheel steps that the host has not been told of
    x: i32,
    y: i32,
    wheel: i32,
    /// The simple protocol
    is_boot: bool,
    /// The host has set how often it wants to hear that nothing has changed. It is
    /// kept, but reports only come with changes.
    idle: u8,
}

/// The most movement that the mouse remembers, so that the pointer does not jump when a
/// host starts to ask
const MOST: i32 = 1024;

fn add(before: i32, more: i32) -> i32 {
    before.saturating_add(more).clamp(-MOST, MOST)
}

impl Mouse {
    /// The mouse has moved, `dy` positive towards the user.
    pub fn motion(&mut self, dx: i32, dy: i32) {
        self.x = add(self.x, dx);
        self.y = add(self.y, dy);
    }

    pub fn buttons(&mut self, left: bool, right: bool, middle: bool) {
        self.buttons = left as u8 | (right as u8) << 1 | (middle as u8) << 2;
    }

    /// Steps of the wheel, positive towards the user
    pub fn wheel(&mut self, steps: i32) {
        self.wheel = add(self.wheel, steps);
    }

    /// The state now. What does not fit in one report stays for the next.
    fn report(&mut self) -> Vec<u8> {
        let part = |left: &mut i32| {
            let now = (*left).clamp(-127, 127);
            *left -= now;
            now as i8 as u8
        };
        let (x, y) = (part(&mut self.x), part(&mut self.y));
        // Away from the user is positive here.
        let wheel = part(&mut self.wheel).wrapping_neg();
        self.sent_buttons = self.buttons;
        let mut report = vec![self.buttons, x, y];
        if !self.is_boot {
            report.push(wheel);
        }
        report
    }
}

impl Class for Mouse {
    const LOW_SPEED: bool = true;

    fn device(&self) -> [u8; 18] {
        // The vendor is one that the USB-IF has set aside for prototypes, so no driver
        // takes it for a real product.
        [
            18,
            1,
            0x10,
            0x01,
            0,
            0,
            0,
            LOW_SPEED_PACKET,
            0xFF,
            0xFF,
            0x01,
            0x00,
            0x00,
            0x01,
            1,
            2,
            0,
            1,
        ]
    }

    fn configuration(&self) -> Vec<u8> {
        let size = 9 + 9 + HID.len() as u8 + 7;
        let mut all = vec![
            // One interface, powered by the bus, 100 mA
            9, 2, size, 0, 1, 1, 0, 0x80, 50, //
            // One endpoint, HID with the protocol for a BIOS, a mouse
            9, 4, 0, 0, 1, 3, 1, 2, 0,
        ];
        all.extend(HID);
        // Endpoint 1 to the host, interrupt
        all.extend([7, 5, 0x81, 3, LOW_SPEED_PACKET, 0, INTERVAL]);
        all
    }

    fn texts(&self) -> &[&str] {
        &["Hemulator", "USB mouse"]
    }

    fn reset(&mut self) {
        // The buttons that are down stay down.
        *self = Self {
            buttons: self.buttons,
            ..Self::default()
        };
    }

    fn request(&mut self, request: Request) -> Option<Vec<u8>> {
        if request.index != 0 {
            return None;
        }
        Some(match (request.kind, request.request) {
            // Get descriptor of the interface
            (0x81, 6) => match request.value >> 8 {
                0x21 => HID.to_vec(),
                0x22 => REPORT.to_vec(),
                _ => return None,
            },
            // Input report
            (0xA1, GET_REPORT) if request.value == 0x100 => self.report(),
            (0xA1, GET_IDLE) => vec![self.idle],
            (0xA1, GET_PROTOCOL) => vec![!self.is_boot as u8],
            (0x21, SET_IDLE) => {
                self.idle = (request.value >> 8) as u8;
                vec![]
            }
            (0x21, SET_PROTOCOL) => {
                self.is_boot = request.value == 0;
                vec![]
            }
            _ => return None,
        })
    }

    fn interrupt(&mut self) -> Option<Vec<u8>> {
        let has_wheel = !self.is_boot && self.wheel != 0;
        let is_new = self.buttons != self.sent_buttons || self.x != 0 || self.y != 0 || has_wheel;
        is_new.then(|| self.report())
    }
}

#[cfg(test)]
mod tests {
    use super::super::tests::control;
    use super::super::{Answer, UsbDevice};
    use super::*;

    fn next(mouse: &mut UsbMouse) -> Option<Vec<u8>> {
        match mouse.input(1, 8).0 {
            Answer::Data(data) => {
                mouse.input_done(1);
                Some(data)
            }
            Answer::Nak => None,
            Answer::Stall => panic!(),
        }
    }

    #[test]
    fn it_tells_what_has_changed() {
        let mut mouse = UsbMouse::new(Mouse::default());
        mouse.reset();
        control(&mut mouse, [0, 9, 1, 0, 0, 0, 0, 0]).unwrap();
        let descriptor = control(&mut mouse, [0x81, 6, 0, 0x22, 0, 0, 52, 0]);
        assert_eq!(descriptor.unwrap(), REPORT);
        assert_eq!(next(&mut mouse), None);
        mouse.class.motion(300, -5);
        mouse.class.buttons(true, false, true);
        mouse.class.wheel(1);
        // One that the host did not get comes again, of the same kind.
        assert_eq!(mouse.input(1, 8), mouse.input(1, 8));
        let expected = [[5, 127, 251, 255], [5, 127, 0, 0], [5, 46, 0, 0]];
        for report in expected {
            assert_eq!(next(&mut mouse), Some(report.to_vec()));
        }
        assert_eq!(next(&mut mouse), None);
        mouse.class.buttons(false, false, false);
        assert_eq!(next(&mut mouse), Some(vec![0; 4]));

        // The protocol for a BIOS has no wheel.
        control(&mut mouse, [0x21, 11, 0, 0, 0, 0, 0, 0]).unwrap();
        mouse.class.wheel(1);
        assert_eq!(next(&mut mouse), None);
        mouse.class.motion(0, 1);
        assert_eq!(next(&mut mouse), Some(vec![0, 0, 1]));
    }
}

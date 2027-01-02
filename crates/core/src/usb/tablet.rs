//! A USB pointer that tells where it is, with three buttons and a wheel
//!
//! A mouse tells how far it has moved, and the guest makes its own pointer of that. This
//! device tells the place on the screen, so the guest's pointer is where the host's is,
//! and the window does not have to catch the mouse. Today's systems take it for a mouse
//! with absolute places. It has no protocol for a BIOS, which knows no such places.
//!
//! References: Device Class Definition for Human Interface Devices, version 1.11; HID
//! Usage Tables 1.12, chapters 4 and 12.

use super::{hid, Class, Peripheral, Request};
use serde::{Deserialize, Serialize};

pub type UsbTablet = Peripheral<Tablet>;

/// Its number in the device descriptor
const PRODUCT: u8 = 3;

/// The place at the right and at the bottom edge. Left and top are 0.
pub const EDGE: u16 = 0x7FFF;

/// Buttons 1 to 3 in a byte, X and Y in two bytes each, and the wheel in one
const REPORT: &[u8] = &[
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
    0x26, 0xFF, 0x7F, //     Values from 0 to 32767
    0x75, 0x10, //     Sixteen bits
    0x95, 0x02, //     two times
    0x81, 0x02, //     Input: absolute
    0x09, 0x38, //     Usage: wheel
    0x15, 0x81, //     Values from -127
    0x25, 0x7F, //     to 127
    0x75, 0x08, //     Eight bits
    0x95, 0x01, //     once
    0x81, 0x06, //     Input: relative
    0xC0, 0xC0, // End of the collections
];

/// The most wheel steps that it remembers for a host that does not ask
const MOST: i32 = 127;

/// What the host is told of, apart from the wheel
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
struct State {
    buttons: u8,
    x: u16,
    y: u16,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct Tablet {
    now: State,
    sent: State,
    /// Steps that the host has not been told of
    wheel: i32,
    idle: u8,
}

impl Tablet {
    /// The pointer is here, each from 0 to [`EDGE`].
    pub fn place(&mut self, x: u16, y: u16) {
        (self.now.x, self.now.y) = (x.min(EDGE), y.min(EDGE));
    }

    pub fn buttons(&mut self, left: bool, right: bool, middle: bool) {
        self.now.buttons = left as u8 | (right as u8) << 1 | (middle as u8) << 2;
    }

    /// Steps of the wheel, positive towards the user
    pub fn wheel(&mut self, steps: i32) {
        self.wheel = self.wheel.saturating_add(steps).clamp(-MOST, MOST);
    }

    fn report(&mut self) -> Vec<u8> {
        self.sent = self.now;
        let State { buttons, x, y } = self.now;
        let ([x0, x1], [y0, y1]) = (x.to_le_bytes(), y.to_le_bytes());
        // Away from the user is positive here.
        let wheel = -std::mem::take(&mut self.wheel) as i8 as u8;
        vec![buttons, x0, x1, y0, y1, wheel]
    }
}

impl Class for Tablet {
    const LOW_SPEED: bool = true;

    fn device(&self) -> [u8; 18] {
        hid::device(PRODUCT)
    }

    fn configuration(&self) -> Vec<u8> {
        hid::configuration(None, REPORT)
    }

    fn texts(&self) -> &[&str] {
        &["Hemulator", "USB tablet"]
    }

    fn reset(&mut self) {
        // The pointer stays where it is, and the host is told when it first asks.
        *self = Self {
            now: self.now,
            ..Self::default()
        };
    }

    fn request(&mut self, request: Request) -> Option<Vec<u8>> {
        if hid::asks_for_report(request) {
            return Some(self.report());
        }
        let configuration = self.configuration();
        hid::request(request, &configuration, REPORT, &mut self.idle, None)
    }

    fn interrupt(&mut self) -> Option<Vec<u8>> {
        (self.now != self.sent || self.wheel != 0).then(|| self.report())
    }
}

#[cfg(test)]
mod tests {
    use super::super::tests::{control, next};
    use super::super::UsbDevice;
    use super::*;

    #[test]
    fn it_tells_where_the_pointer_is() {
        let mut tablet = UsbTablet::new(Tablet::default());
        tablet.reset();
        control(&mut tablet, [0, 9, 1, 0, 0, 0, 0, 0]).unwrap();
        let descriptor = control(&mut tablet, [0x81, 6, 0, 0x22, 0, 0, 0xFF, 0]);
        assert_eq!(descriptor.as_deref(), Some(REPORT));
        // No protocol for a BIOS
        assert_eq!(control(&mut tablet, [0x21, 11, 0, 0, 0, 0, 0, 0]), None);
        assert_eq!(next(&mut tablet), None);

        tablet.class.place(0x1234, 0xFFFF);
        tablet.class.buttons(false, true, false);
        tablet.class.wheel(-2);
        assert_eq!(next(&mut tablet), Some(vec![2, 0x34, 0x12, 0xFF, 0x7F, 2]));
        assert_eq!(next(&mut tablet), None);
        // The same place again is nothing new.
        tablet.class.place(0x1234, EDGE);
        assert_eq!(next(&mut tablet), None);

        // A host that starts anew is told where it is.
        control(&mut tablet, [0, 9, 1, 0, 0, 0, 0, 0]).unwrap();
        assert_eq!(next(&mut tablet), Some(vec![2, 0x34, 0x12, 0xFF, 0x7F, 0]));
    }
}

//! A USB keyboard with its three lamps
//!
//! Keys are numbers of the keyboard page of the HID usage tables, which are also the
//! physical key numbers of SDL. The reports have the form that a BIOS knows, so there is
//! no difference between the two protocols: a byte for the eight keys such as Shift, and
//! up to six other keys.
//!
//! References: Device Class Definition for Human Interface Devices, version 1.11,
//! appendix B.1, C and E.6; HID Usage Tables 1.12, chapters 8, 10 and 11.

use super::hid::{self, Boot};
use super::{Class, Peripheral, Request};
use serde::{Deserialize, Serialize};
use std::collections::VecDeque;

pub type UsbKeyboard = Peripheral<Keyboard>;

/// Its number in the device descriptor
const PRODUCT: u8 = 2;

/// The keys from A. Lower numbers are errors.
const FIRST: u8 = 0x04;
/// The last key in the list of six. A101 to F24 and the keys of other countries
const LAST: u8 = 0xA4;
/// Left Ctrl, and after it Shift, Alt and the system key, then the same to the right
const LEFT_CTRL: u8 = 0xE0;
const RIGHT_SYSTEM: u8 = 0xE7;
/// In place of all keys when there are more than six
const TOO_MANY: u8 = 0x01;

const REPORT: &[u8] = &[
    0x05, 0x01, // Usage page: generic desktop
    0x09, 0x06, // Usage: keyboard
    0xA1, 0x01, // Collection: application
    0x05, 0x07, //   Usage page: keyboard
    0x19, 0xE0, //   From the left Ctrl key
    0x29, 0xE7, //   to the right system key
    0x15, 0x00, //   Values from 0
    0x25, 0x01, //   to 1
    0x75, 0x01, //   One bit
    0x95, 0x08, //   eight times
    0x81, 0x02, //   Input: absolute
    0x95, 0x01, //   One
    0x75, 0x08, //   of eight bits
    0x81, 0x03, //   Input: constant
    0x05, 0x08, //   Usage page: lamps
    0x19, 0x01, //   From Num Lock
    0x29, 0x03, //   to Scroll Lock
    0x95, 0x03, //   Three
    0x75, 0x01, //   of one bit
    0x91, 0x02, //   Output: absolute
    0x95, 0x01, //   One
    0x75, 0x05, //   of five bits
    0x91, 0x03, //   Output: constant
    0x05, 0x07, //   Usage page: keyboard
    0x19, 0x00, //   From no key
    0x29, 0xA4, //   to the last
    0x26, 0xA4, 0x00, //   Values to the last
    0x95, 0x06, //   Six
    0x75, 0x08, //   of eight bits
    0x81, 0x00, //   Input: a list
    0xC0, // End of the collection
];

/// Changes that wait for the host to ask. Above this the oldest count as told.
const MOST: usize = 256;

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct Keyboard {
    /// The keys that are down, apart from `waiting`, in the order that they went down
    down: Vec<u8>,
    /// Keys that went down or up since. The host is told one at a time, so that it also
    /// learns of a key that was down for a shorter time than between its questions.
    waiting: VecDeque<(u8, bool)>,
    sent: [u8; 8],
    /// Num Lock, Caps Lock and Scroll Lock from bit 0
    lamps: u8,
    idle: u8,
    /// The protocol for a BIOS. It makes no difference, but a host can ask for it.
    is_boot: bool,
}

impl Keyboard {
    /// A key of the keyboard page goes down or up. Numbers that are no keys are ignored.
    pub fn key(&mut self, key: u8, is_down: bool) {
        if !matches!(key, FIRST..=LAST | LEFT_CTRL..=RIGHT_SYSTEM) {
            return;
        }
        if self.waiting.len() == MOST {
            self.take_change();
        }
        self.waiting.push_back((key, is_down));
    }

    /// The lamps that the host has lit: Num Lock, Caps Lock and Scroll Lock
    pub fn lamps(&self) -> [bool; 3] {
        [0, 1, 2].map(|lamp| self.lamps & 1 << lamp != 0)
    }

    /// Returns false if there is none.
    fn take_change(&mut self) -> bool {
        let Some((key, is_down)) = self.waiting.pop_front() else {
            return false;
        };
        if !is_down {
            self.down.retain(|&other| other != key);
        } else if !self.down.contains(&key) {
            self.down.push(key);
        }
        true
    }

    fn report(&self) -> [u8; 8] {
        let mut report = [0; 8];
        let mut count = 0;
        for &key in &self.down {
            if key >= LEFT_CTRL {
                report[0] |= 1 << (key - LEFT_CTRL);
                continue;
            }
            if let Some(place) = report.get_mut(2 + count) {
                *place = key;
            }
            count += 1;
        }
        if count > 6 {
            report[2..].fill(TOO_MANY);
        }
        report
    }
}

impl Class for Keyboard {
    const LOW_SPEED: bool = true;

    fn device(&self) -> [u8; 18] {
        hid::device(PRODUCT)
    }

    fn configuration(&self) -> Vec<u8> {
        hid::configuration(Some(Boot::Keyboard), REPORT)
    }

    fn texts(&self) -> &[&str] {
        &["Hemulator", "USB keyboard"]
    }

    fn reset(&mut self) {
        // What was typed before is not for the one that asks now, but keys that are
        // down stay down.
        while self.take_change() {}
        *self = Self {
            down: std::mem::take(&mut self.down),
            ..Self::default()
        };
    }

    fn request(&mut self, request: Request) -> Option<Vec<u8>> {
        if hid::asks_for_report(request) {
            return Some(self.report().to_vec());
        }
        if hid::sends_report(request) {
            return Some(vec![]);
        }
        let configuration = self.configuration();
        hid::request(
            request,
            &configuration,
            REPORT,
            &mut self.idle,
            Some(&mut self.is_boot),
        )
    }

    fn received(&mut self, data: &[u8]) {
        // The lamps are the only data that a request has.
        self.lamps = data[0] & 7;
    }

    fn interrupt(&mut self) -> Option<Vec<u8>> {
        while self.report() == self.sent {
            if !self.take_change() {
                return None;
            }
        }
        self.sent = self.report();
        Some(self.sent.to_vec())
    }
}

#[cfg(test)]
mod tests {
    use super::super::tests::{control, next};
    use super::super::{Answer, UsbDevice};
    use super::*;

    const A: u8 = 0x04;
    const LEFT_SHIFT: u8 = 0xE1;

    fn keyboard() -> UsbKeyboard {
        let mut keyboard = UsbKeyboard::new(Keyboard::default());
        keyboard.reset();
        control(&mut keyboard, [0, 9, 1, 0, 0, 0, 0, 0]).unwrap();
        keyboard
    }

    #[test]
    fn every_key_is_told_in_order() {
        let mut keyboard = keyboard();
        let descriptor = control(&mut keyboard, [0x81, 6, 0, 0x22, 0, 0, 0xFF, 0]);
        assert_eq!(descriptor.as_deref(), Some(REPORT));
        assert_eq!(next(&mut keyboard), None);
        // Shift+A faster than the host asks, and numbers that are no keys
        for (key, is_down) in [
            (LEFT_SHIFT, true),
            (A, true),
            (A, true),
            (0, true),
            (0xFF, true),
            (A, false),
            (LEFT_SHIFT, false),
        ] {
            keyboard.class.key(key, is_down);
        }
        for (shift, key) in [(2, 0), (2, A), (2, 0), (0, 0)] {
            let report = vec![shift, 0, key, 0, 0, 0, 0, 0];
            assert_eq!(next(&mut keyboard), Some(report));
        }
        assert_eq!(next(&mut keyboard), None);
    }

    #[test]
    fn more_than_six_keys_are_too_many() {
        let mut keyboard = keyboard();
        for key in A..A + 7 {
            keyboard.class.key(key, true);
        }
        let last = std::iter::from_fn(|| next(&mut keyboard)).last();
        assert_eq!(last, Some(vec![0, 0, 1, 1, 1, 1, 1, 1]));
        keyboard.class.key(A, false);
        assert_eq!(next(&mut keyboard), Some(vec![0, 0, 5, 6, 7, 8, 9, 10]));
    }

    /// Nothing is stuck after a long time without a host, and a host that starts anew
    /// hears of the keys that are down now.
    #[test]
    fn a_host_that_does_not_ask_misses_keys_but_not_the_state() {
        let mut keyboard = keyboard();
        keyboard.class.key(A + 1, true);
        for _ in 0..MOST {
            keyboard.class.key(A, true);
            keyboard.class.key(A, false);
        }
        assert_eq!(keyboard.class.waiting.len(), MOST);
        let last = std::iter::from_fn(|| next(&mut keyboard)).last();
        assert_eq!(last, Some(vec![0, 0, A + 1, 0, 0, 0, 0, 0]));

        keyboard.class.key(A, true);
        control(&mut keyboard, [0, 9, 1, 0, 0, 0, 0, 0]).unwrap();
        assert_eq!(next(&mut keyboard), Some(vec![0, 0, A + 1, A, 0, 0, 0, 0]));
        assert_eq!(next(&mut keyboard), None);
    }

    #[test]
    fn the_host_lights_the_lamps() {
        let mut keyboard = keyboard();
        keyboard.setup(0, [0x21, 9, 0, 2, 0, 0, 1, 0]);
        assert_eq!(keyboard.output(0, &[2], true), Answer::Data(vec![]));
        assert_eq!(keyboard.input(0, 8), (Answer::Data(vec![]), true));
        keyboard.input_done(0);
        assert_eq!(keyboard.class.lamps(), [false, true, false]);
        // Data that no request asked for
        keyboard.output(0, &[7], true);
        assert_eq!(keyboard.class.lamps(), [false, true, false]);
    }
}

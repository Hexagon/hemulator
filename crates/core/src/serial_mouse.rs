//! Microsoft compatible serial mouse
//!
//! A two button Microsoft mouse, optionally with the Logitech three button
//! extension, for any UART implementing the far end through
//! [`SerialDevice`]. The host talks to it at 1200 baud, 7 data bits, no
//! parity, one stop bit.
//!
//! # Protocol
//! - The mouse is powered from the DTR and RTS lines. While either is low it
//!   sends nothing and forgets pending movement.
//! - Raising RTS while DTR is high resets the mouse, which answers with its
//!   identification: `M` (Microsoft) or `M3` (Logitech three button).
//! - Every movement or button change is reported as a three byte packet:
//!
//!   | byte | bit 6 | bit 5 | bit 4 | bits 3-2 | bits 1-0 |
//!   |------|-------|-------|-------|----------|----------|
//!   | 0    | 1     | left  | right | dy 7-6   | dx 7-6   |
//!   | 1    | 0     | dx 5-0                              ||||
//!   | 2    | 0     | dy 5-0                              ||||
//!
//!   dx and dy are signed 8-bit counts, dy positive towards the user.
//! - The Logitech extension appends a fourth byte `0x20` while the middle
//!   button is held, and a single `0x00` when it is released.
//!
//! Host movement accumulates between packets. A packet carries at most
//! ±127 counts per axis; the rest stays for the next packet.
//!
//! # References
//! - Microsoft Mouse Programmer's Reference, 2nd ed., "Serial Mouse
//!   Communications"
//! - Logitech "Mouse Systems / Microsoft / Logitech serial protocols" notes
//!   (three button extension)

use crate::uart_8250::SerialDevice;
use serde::{Deserialize, Serialize};
use std::collections::VecDeque;

/// Mouse variant
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum SerialMouseModel {
    /// Two buttons, identifies as `M`
    Microsoft,
    /// Three buttons, identifies as `M3`
    Logitech,
}

/// Microsoft serial mouse
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SerialMouse {
    model: SerialMouseModel,
    dtr: bool,
    rts: bool,
    dx: i32,
    dy: i32,
    left: bool,
    right: bool,
    middle: bool,
    /// Button state last reported to the host
    sent_left: bool,
    sent_right: bool,
    sent_middle: bool,
    out: VecDeque<u8>,
}

impl SerialMouse {
    pub fn new(model: SerialMouseModel) -> Self {
        Self {
            model,
            dtr: false,
            rts: false,
            dx: 0,
            dy: 0,
            left: false,
            right: false,
            middle: false,
            sent_left: false,
            sent_right: false,
            sent_middle: false,
            out: VecDeque::new(),
        }
    }

    pub fn model(&self) -> SerialMouseModel {
        self.model
    }

    /// Whether the host powers the mouse (DTR and RTS high)
    pub fn powered(&self) -> bool {
        self.dtr && self.rts
    }

    /// Host mouse movement in mouse counts (dy positive = down)
    pub fn motion(&mut self, dx: i32, dy: i32) {
        if !self.powered() {
            return;
        }
        // Bound the backlog so a long stall does not replay forever.
        self.dx = (self.dx + dx).clamp(-4096, 4096);
        self.dy = (self.dy + dy).clamp(-4096, 4096);
    }

    /// Host button state
    pub fn buttons(&mut self, left: bool, right: bool, middle: bool) {
        self.left = left;
        self.right = right;
        self.middle = middle && self.model == SerialMouseModel::Logitech;
    }

    fn clear_motion(&mut self) {
        self.dx = 0;
        self.dy = 0;
        self.out.clear();
        self.sent_left = false;
        self.sent_right = false;
        self.sent_middle = false;
    }

    fn make_packet(&mut self) -> bool {
        let buttons_changed = self.left != self.sent_left
            || self.right != self.sent_right
            || self.middle != self.sent_middle;
        if self.dx == 0 && self.dy == 0 && !buttons_changed {
            return false;
        }
        let dx = self.dx.clamp(-127, 127);
        let dy = self.dy.clamp(-127, 127);
        self.dx -= dx;
        self.dy -= dy;
        let (ux, uy) = (dx as u8, dy as u8);
        self.out.push_back(
            0x40 | (u8::from(self.left) << 5)
                | (u8::from(self.right) << 4)
                | ((uy >> 6) & 3) << 2
                | ((ux >> 6) & 3),
        );
        self.out.push_back(ux & 0x3F);
        self.out.push_back(uy & 0x3F);
        if self.model == SerialMouseModel::Logitech && (self.middle || self.sent_middle) {
            self.out.push_back(if self.middle { 0x20 } else { 0x00 });
        }
        self.sent_left = self.left;
        self.sent_right = self.right;
        self.sent_middle = self.middle;
        true
    }
}

impl SerialDevice for SerialMouse {
    fn modem_control(&mut self, dtr: bool, rts: bool) {
        let was_powered = self.powered();
        let rts_rise = rts && !self.rts;
        self.dtr = dtr;
        self.rts = rts;
        if !self.powered() {
            self.clear_motion();
        } else if rts_rise || !was_powered {
            self.clear_motion();
            self.out.push_back(b'M');
            if self.model == SerialMouseModel::Logitech {
                self.out.push_back(b'3');
            }
        }
    }

    fn receive(&mut self, _byte: u8) {
        // The mouse has no receiver.
    }

    fn poll(&mut self) -> Option<u8> {
        if !self.powered() {
            return None;
        }
        if self.out.is_empty() {
            self.make_packet();
        }
        self.out.pop_front()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn drain(m: &mut SerialMouse) -> Vec<u8> {
        std::iter::from_fn(|| m.poll()).collect()
    }

    fn powered(model: SerialMouseModel) -> SerialMouse {
        let mut m = SerialMouse::new(model);
        m.modem_control(true, true);
        m
    }

    #[test]
    fn identifies_on_power_up_and_rts_toggle() {
        let mut m = SerialMouse::new(SerialMouseModel::Microsoft);
        assert_eq!(m.poll(), None);
        m.modem_control(true, false);
        assert_eq!(m.poll(), None);
        m.modem_control(true, true);
        assert_eq!(drain(&mut m), vec![b'M']);
        m.modem_control(true, false);
        m.modem_control(true, true);
        assert_eq!(drain(&mut m), vec![b'M']);

        let mut l = powered(SerialMouseModel::Logitech);
        assert_eq!(drain(&mut l), vec![b'M', b'3']);
    }

    #[test]
    fn unpowered_mouse_is_silent() {
        let mut m = SerialMouse::new(SerialMouseModel::Microsoft);
        m.motion(10, 10);
        m.buttons(true, false, false);
        assert_eq!(m.poll(), None);
        m.modem_control(false, true);
        assert_eq!(m.poll(), None);
    }

    #[test]
    fn packet_encoding() {
        let mut m = powered(SerialMouseModel::Microsoft);
        drain(&mut m);
        m.motion(-1, 65);
        m.buttons(true, false, false);
        // dx = 0xFF, dy = 0x41
        assert_eq!(drain(&mut m), vec![0x40 | 0x20 | (1 << 2) | 3, 0x3F, 0x01]);
        m.buttons(false, true, false);
        assert_eq!(drain(&mut m), vec![0x50, 0, 0]);
        // Nothing new: no packet
        assert_eq!(m.poll(), None);
    }

    #[test]
    fn large_motion_is_split() {
        let mut m = powered(SerialMouseModel::Microsoft);
        drain(&mut m);
        m.motion(300, -10);
        let bytes = drain(&mut m);
        assert_eq!(bytes.len(), 9);
        let decode = |p: &[u8]| {
            let dx = (((p[0] & 3) << 6) | p[1]) as i8 as i32;
            let dy = ((((p[0] >> 2) & 3) << 6) | p[2]) as i8 as i32;
            (dx, dy)
        };
        let total = bytes
            .chunks(3)
            .map(decode)
            .fold((0, 0), |a, d| (a.0 + d.0, a.1 + d.1));
        assert_eq!(total, (300, -10));
        assert!(bytes.chunks(3).all(|p| p[0] & 0x40 != 0));
    }

    #[test]
    fn logitech_middle_button() {
        let mut m = powered(SerialMouseModel::Logitech);
        drain(&mut m);
        m.buttons(false, false, true);
        assert_eq!(drain(&mut m), vec![0x40, 0, 0, 0x20]);
        m.motion(1, 0);
        assert_eq!(drain(&mut m), vec![0x40, 1, 0, 0x20]);
        m.buttons(false, false, false);
        assert_eq!(drain(&mut m), vec![0x40, 0, 0, 0x00]);
        m.motion(1, 0);
        assert_eq!(drain(&mut m), vec![0x40, 1, 0]);

        // Microsoft mouse ignores the middle button
        let mut ms = powered(SerialMouseModel::Microsoft);
        drain(&mut ms);
        ms.buttons(false, false, true);
        assert_eq!(ms.poll(), None);
    }

    #[test]
    fn works_through_uart() {
        use crate::uart_8250::{Uart8250, UartModel};
        let mut uart = Uart8250::new(UartModel::Ns16550A);
        let mut mouse = SerialMouse::new(SerialMouseModel::Microsoft);
        // 1200 baud, 7N1, DTR+RTS
        uart.write(3, 0x80);
        uart.write(0, 96);
        uart.write(1, 0);
        uart.write(3, 0x02);
        uart.write(4, 0x03);
        let mut got = Vec::new();
        let mut moved = false;
        for _ in 0..200 {
            if let Some((dtr, rts)) = uart.take_control_change() {
                mouse.modem_control(dtr, rts);
            }
            if uart.wire_idle() {
                if let Some(b) = mouse.poll() {
                    uart.receive(b);
                }
            }
            uart.advance(1_000_000);
            while uart.read(5) & 1 != 0 {
                got.push(uart.read(0));
            }
            if got.len() == 1 && !moved {
                mouse.motion(5, 0);
                moved = true;
            }
        }
        assert_eq!(got, vec![b'M', 0x40, 5, 0]);
    }
}

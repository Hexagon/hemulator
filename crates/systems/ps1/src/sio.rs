//! SIO0: the serial port shared by both controller and memory card slots
//! (JOY_DATA/JOY_STAT/JOY_MODE/JOY_CTRL/JOY_BAUD at 1F801040h).
//!
//! The console selects a slot with JOY_CTRL (/JOYn output plus the slot
//! bit), then exchanges bytes. The first byte addresses a device: 01h a
//! controller, 81h a memory card. Each byte takes 8 bit times at the
//! programmed baud rate; a device that wants more bytes pulls /ACK shortly
//! after, which raises IRQ7 when JOY_CTRL bit 12 is set.
//!
//! References:
//! - psx-spx Controller and Memory Card I/O Ports:
//!   <https://psx-spx.consoledev.net/controllersandmemorycards/>

use crate::memcard::MemoryCard;
use crate::pad::Pad;

/// Delay from the end of a byte to /ACK (CPU cycles).
const PAD_ACK_DELAY: u32 = 338;
const CARD_ACK_DELAY: u32 = 170;
/// How long /ACK stays low.
const ACK_LOW_CYCLES: u32 = 100;

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
enum Target {
    /// Nothing addressed yet in this packet.
    None,
    Pad,
    Card,
    /// Addressed device absent or packet over.
    Ignore,
}

/// One slot (controller port plus the memory card slot above it).
#[derive(Debug, Clone, Default, serde::Serialize, serde::Deserialize)]
pub struct Slot {
    pub pad: Option<Pad>,
    pub card: Option<MemoryCard>,
}

/// The SIO0 controller.
#[derive(serde::Serialize, serde::Deserialize)]
pub struct Sio0 {
    pub slots: [Slot; 2],
    mode: u16,
    ctrl: u16,
    baud: u16,
    rx: Option<u8>,
    rx_overrun: bool,
    /// Byte waiting to be sent while another is in the shifter.
    tx_pending: Option<u8>,
    /// Byte in the shifter and remaining cycles.
    shifting: Option<u8>,
    shift_timer: u32,
    /// Pending /ACK pulse (cycles until /ACK goes low).
    ack_timer: Option<u32>,
    ack_low: u32,
    irq: bool,
    target: Target,
}

impl Default for Sio0 {
    fn default() -> Self {
        Self::new()
    }
}

impl Sio0 {
    pub fn new() -> Self {
        Self {
            slots: Default::default(),
            mode: 0,
            ctrl: 0,
            baud: 0,
            rx: None,
            rx_overrun: false,
            tx_pending: None,
            shifting: None,
            shift_timer: 0,
            ack_timer: None,
            ack_low: 0,
            irq: false,
            target: Target::None,
        }
    }

    /// Reset the port registers; devices stay plugged in.
    pub fn reset(&mut self) {
        let slots = std::mem::take(&mut self.slots);
        *self = Self::new();
        self.slots = slots;
        self.deselect_all();
    }

    fn deselect_all(&mut self) {
        for s in &mut self.slots {
            if let Some(p) = &mut s.pad {
                p.deselect();
            }
            if let Some(c) = &mut s.card {
                c.deselect();
            }
        }
        self.target = Target::None;
    }

    fn selected(&self) -> bool {
        self.ctrl & 0x0002 != 0
    }

    fn slot(&self) -> usize {
        ((self.ctrl >> 13) & 1) as usize
    }

    /// Cycles to shift one byte: reload value × factor × 8 bits.
    fn byte_cycles(&self) -> u32 {
        let factor = match self.mode & 3 {
            2 => 16,
            3 => 64,
            _ => 1,
        };
        (self.baud.max(1) as u32 * factor * 8).max(8)
    }

    pub fn stat(&self) -> u32 {
        let mut s = 0u32;
        if self.tx_pending.is_none() {
            s |= 1; // TX ready 1 (buffer empty)
        }
        if self.rx.is_some() {
            s |= 2;
        }
        if self.shifting.is_none() && self.tx_pending.is_none() {
            s |= 4; // TX ready 2 (transfer finished)
        }
        if self.rx_overrun {
            s |= 1 << 4;
        }
        if self.ack_low > 0 {
            s |= 1 << 7;
        }
        if self.irq {
            s |= 1 << 9;
        }
        // TODO: Baud rate timer (bits 11-31) is not modelled.
        s
    }

    pub fn read_data(&mut self) -> u8 {
        self.rx.take().unwrap_or(0xFF)
    }

    pub fn write_data(&mut self, val: u8) {
        if self.shifting.is_none() && self.ctrl & 1 != 0 {
            self.start_shift(val);
        } else {
            self.tx_pending = Some(val);
        }
    }

    fn start_shift(&mut self, val: u8) {
        self.shifting = Some(val);
        self.shift_timer = self.byte_cycles();
    }

    pub fn mode(&self) -> u16 {
        self.mode
    }
    pub fn ctrl(&self) -> u16 {
        self.ctrl
    }
    pub fn baud(&self) -> u16 {
        self.baud
    }
    pub fn write_mode(&mut self, val: u16) {
        self.mode = val;
    }
    pub fn write_baud(&mut self, val: u16) {
        self.baud = val;
    }

    pub fn write_ctrl(&mut self, val: u16) {
        if val & 0x40 != 0 {
            // Reset: clear most registers.
            let slots = std::mem::take(&mut self.slots);
            *self = Self::new();
            self.slots = slots;
            self.deselect_all();
            return;
        }
        if val & 0x10 != 0 {
            // Acknowledge: clear IRQ and error flags.
            self.irq = false;
            self.rx_overrun = false;
        }
        let was_selected = self.selected();
        let old_slot = self.slot();
        self.ctrl = val & !0x50;
        if (was_selected && !self.selected()) || old_slot != self.slot() {
            self.deselect_all();
        }
        if self.shifting.is_none() && self.ctrl & 1 != 0 {
            if let Some(b) = self.tx_pending.take() {
                self.start_shift(b);
            }
        }
    }

    /// Exchange the byte that just finished shifting with the device.
    fn exchange(&mut self, tx: u8) -> (u8, Option<u32>) {
        if !self.selected() {
            return (0xFF, None);
        }
        let slot = self.slot();
        if self.target == Target::None {
            self.target = match tx {
                0x01 if self.slots[slot].pad.is_some() => Target::Pad,
                0x81 if self.slots[slot].card.is_some() => Target::Card,
                _ => Target::Ignore,
            };
        }
        let s = &mut self.slots[slot];
        let (reply, ack, delay) = match self.target {
            Target::Pad => {
                let (r, a) = s.pad.as_mut().unwrap().exchange(tx);
                (r, a, PAD_ACK_DELAY)
            }
            Target::Card => {
                let (r, a) = s.card.as_mut().unwrap().exchange(tx);
                (r, a, CARD_ACK_DELAY)
            }
            _ => (0xFF, false, 0),
        };
        if !ack {
            self.target = Target::Ignore;
        }
        (reply, ack.then_some(delay))
    }

    /// Advance by `cycles`. Returns true when IRQ7 should be raised.
    pub fn advance(&mut self, cycles: u32) -> bool {
        let mut raise = false;
        let mut left = cycles;
        while left > 0 {
            let mut step = left;
            if self.shifting.is_some() {
                step = step.min(self.shift_timer);
            }
            if let Some(t) = self.ack_timer {
                step = step.min(t);
            }
            if self.ack_low > 0 {
                step = step.min(self.ack_low);
            }
            let step = step.max(1);
            left = left.saturating_sub(step);

            if self.ack_low > 0 {
                self.ack_low -= step.min(self.ack_low);
            }
            if let Some(t) = self.ack_timer {
                if t <= step {
                    self.ack_timer = None;
                    self.ack_low = ACK_LOW_CYCLES;
                    if self.ctrl & 0x1000 != 0 && !self.irq {
                        self.irq = true;
                        raise = true;
                    }
                } else {
                    self.ack_timer = Some(t - step);
                }
            }
            if let Some(tx) = self.shifting {
                if self.shift_timer <= step {
                    self.shifting = None;
                    let (reply, ack) = self.exchange(tx);
                    if self.rx.is_some() {
                        self.rx_overrun = true;
                    }
                    self.rx = Some(reply);
                    self.ack_timer = ack;
                    // TODO: RX interrupt modes (JOY_CTRL bits 8-11) and the TX
                    // interrupt are not raised; the BIOS and games use /ACK.
                    if self.ctrl & 1 != 0 {
                        if let Some(b) = self.tx_pending.take() {
                            self.start_shift(b);
                        }
                    }
                } else {
                    self.shift_timer -= step;
                }
            }
        }
        raise
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::pad::{buttons, PadKind};

    fn port() -> Sio0 {
        let mut s = Sio0::new();
        s.slots[0].pad = Some(Pad::new(PadKind::Digital));
        s.slots[0].card = Some(MemoryCard::formatted());
        s.write_mode(0x0D);
        s.write_baud(0x88);
        s.write_ctrl(0x1003); // TX enable, /JOY1, ACK IRQ
        s
    }

    /// Send one byte, wait for the transfer and /ACK, return (reply, acked).
    fn xfer(s: &mut Sio0, b: u8) -> (u8, bool) {
        s.write_data(b);
        assert_eq!(s.stat() & 4, 0);
        let mut acked = false;
        for _ in 0..30 {
            acked |= s.advance(100);
        }
        if acked {
            s.write_ctrl(s.ctrl() | 0x10);
        }
        (s.read_data(), acked)
    }

    #[test]
    fn byte_timing() {
        let mut s = port();
        s.write_data(0x01);
        s.advance(0x88 * 8 - 1);
        assert_eq!(s.stat() & 2, 0);
        s.advance(1);
        assert_eq!(s.stat() & 6, 6);
    }

    #[test]
    fn pad_read_through_port() {
        let mut s = port();
        s.slots[0].pad.as_mut().unwrap().input.buttons = buttons::CIRCLE;
        let r: Vec<_> = [0x01, 0x42, 0, 0, 0]
            .iter()
            .map(|&b| xfer(&mut s, b))
            .collect();
        assert_eq!(
            r,
            [
                (0xFF, true),
                (0x41, true),
                (0x5A, true),
                (0xFF, true),
                (0xDF, false)
            ]
        );
        s.write_ctrl(0);
    }

    #[test]
    fn empty_slot_and_card() {
        let mut s = port();
        s.write_ctrl(0x3003); // slot 2: nothing plugged in
        assert_eq!(xfer(&mut s, 0x01), (0xFF, false));
        s.write_ctrl(0);
        s.write_ctrl(0x1003);
        assert_eq!(xfer(&mut s, 0x81), (0xFF, true));
        assert_eq!(xfer(&mut s, b'S'), (0x08, true));
        assert_eq!(xfer(&mut s, 0), (0x5A, true));
    }
}

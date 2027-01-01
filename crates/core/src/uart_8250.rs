//! National Semiconductor 8250 / 16450 / 16550A UART
//!
//! The asynchronous serial controller of the IBM PC family (COM ports).
//! Characters are clocked in and out at the programmed baud rate, so the
//! guest sees realistic timing (transmitter empty, receiver ready, overrun).
//!
//! # Features
//! - All registers: RBR/THR, IER, IIR/FCR, LCR (with DLAB divisor latch),
//!   MCR, LSR, MSR and the scratch register
//! - Interrupt sources with the documented priorities: receiver line status,
//!   received data available (FIFO trigger level), character timeout
//!   (16550A), transmitter holding register empty and modem status
//! - THRE interrupt latch semantics (cleared by an IIR read that reports it
//!   or by writing THR, raised again when THR empties or ETBEI is enabled)
//! - 16550A FIFOs (16 bytes each way), FIFO reset, trigger levels 1/4/8/14
//! - Line errors: overrun, break; error bits clear on LSR read
//! - Modem control outputs (DTR, RTS, OUT1, OUT2) and modem status inputs
//!   (CTS, DSR, RI, DCD) with delta bits and trailing edge RI
//! - Local loopback (MCR bit 4): transmitted characters return to the
//!   receiver and the control outputs drive the status inputs
//! - Character timing from the divisor and the frame format (start, 5-8
//!   data, parity, 1/1.5/2 stop bits) with a 1.8432 MHz reference clock
//!
//! The chip's INTR output is [`Uart8250::interrupt`]. On the IBM PC the
//! line reaches the interrupt controller only while OUT2 is set
//! ([`Uart8250::out2`]); that gating is board logic and left to the caller.
//!
//! Devices on the other end of the cable implement [`SerialDevice`].
//!
//! # Not implemented
//! - Parity and framing errors (the emulated wire never corrupts data)
//! - 16550 DMA mode signalling (TXRDY/RXRDY pins)
//!
//! # References
//! - National Semiconductor PC16550D UART with FIFOs datasheet (1995)
//! - National Semiconductor INS8250-B / NS16450 datasheets
//! - IBM PC/AT Technical Reference, "Serial/Parallel Adapter"

use serde::{Deserialize, Serialize};
use std::collections::VecDeque;

/// UART variant
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum UartModel {
    /// Original 8250 (no scratch register on the very first parts, no FIFO)
    Ns8250,
    /// 16450: 8250 compatible, faster, scratch register
    Ns16450,
    /// 16550A: adds working 16-byte FIFOs
    Ns16550A,
}

/// A device connected to a serial port
pub trait SerialDevice {
    /// The host changed DTR/RTS (called on every change)
    fn modem_control(&mut self, dtr: bool, rts: bool);
    /// A character transmitted by the host
    fn receive(&mut self, byte: u8);
    /// Next character the device wants to send to the host, if any. Called
    /// when the UART's receive wire is idle.
    fn poll(&mut self) -> Option<u8>;
    /// Modem status lines driven by the device: (CTS, DSR, RI, DCD)
    fn modem_status(&self) -> (bool, bool, bool, bool) {
        (false, false, false, false)
    }
    /// Let time pass, for devices that do something by themselves
    fn advance(&mut self, _ns: u64) {}
}

// TODO: parity/framing error injection and DMA mode signalling (TXRDY/RXRDY)
const FIFO_SIZE: usize = 16;
/// Reference clock: 1.8432 MHz / 16 = 115200 for divisor 1
const BAUD_BASE: u64 = 115_200;

// IER bits
const IER_RDA: u8 = 0x01;
const IER_THRE: u8 = 0x02;
const IER_RLS: u8 = 0x04;
const IER_MS: u8 = 0x08;

// LSR bits
const LSR_DR: u8 = 0x01;
const LSR_OE: u8 = 0x02;
const LSR_BI: u8 = 0x10;
const LSR_THRE: u8 = 0x20;
const LSR_TEMT: u8 = 0x40;
const LSR_FIFO_ERR: u8 = 0x80;

// MCR bits
const MCR_DTR: u8 = 0x01;
const MCR_RTS: u8 = 0x02;
const MCR_OUT1: u8 = 0x04;
const MCR_OUT2: u8 = 0x08;
const MCR_LOOP: u8 = 0x10;

/// 8250 family UART
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Uart8250 {
    model: UartModel,
    /// Received characters (one entry without FIFO)
    rx: VecDeque<u8>,
    /// Characters waiting in THR / transmit FIFO
    tx: VecDeque<u8>,
    /// Character in the transmit shift register and time left (ns)
    tx_shift: Option<(u8, u64)>,
    /// Transmitted characters for the attached device
    tx_out: VecDeque<u8>,
    /// Characters on the receive wire and time left for the current one
    wire: VecDeque<u8>,
    wire_ns: u64,
    ier: u8,
    lcr: u8,
    mcr: u8,
    /// LSR error bits (OE, BI) pending until read
    lsr_errors: u8,
    /// MSR delta bits
    msr_delta: u8,
    /// Modem status inputs from the device
    cts: bool,
    dsr: bool,
    ri: bool,
    dcd: bool,
    scratch: u8,
    divisor: u16,
    fifo_enabled: bool,
    /// Receive FIFO trigger level in bytes
    trigger: usize,
    /// THRE interrupt latch
    thre_pending: bool,
    /// Time since the last receive FIFO activity (character timeout)
    rx_idle_ns: u64,
    /// Last DTR/RTS reported to the device
    last_control: (bool, bool),
}

impl Uart8250 {
    /// Create a UART in its reset state
    pub fn new(model: UartModel) -> Self {
        Self {
            model,
            rx: VecDeque::new(),
            tx: VecDeque::new(),
            tx_shift: None,
            tx_out: VecDeque::new(),
            wire: VecDeque::new(),
            wire_ns: 0,
            ier: 0,
            lcr: 0,
            mcr: 0,
            lsr_errors: 0,
            msr_delta: 0,
            cts: false,
            dsr: false,
            ri: false,
            dcd: false,
            scratch: 0,
            divisor: 12, // 9600 baud
            fifo_enabled: false,
            trigger: 1,
            thre_pending: false,
            rx_idle_ns: 0,
            last_control: (false, false),
        }
    }

    /// Master reset (registers to their power-on values, queues emptied)
    pub fn reset(&mut self) {
        *self = Self::new(self.model);
    }

    /// The UART variant
    pub fn model(&self) -> UartModel {
        self.model
    }

    fn dlab(&self) -> bool {
        self.lcr & 0x80 != 0
    }

    fn loopback(&self) -> bool {
        self.mcr & MCR_LOOP != 0
    }

    fn rx_capacity(&self) -> usize {
        if self.fifo_enabled {
            FIFO_SIZE
        } else {
            1
        }
    }

    fn tx_capacity(&self) -> usize {
        self.rx_capacity()
    }

    /// Baud rate from the divisor latch (divisor 0 behaves as 65536)
    pub fn baud_rate(&self) -> u32 {
        let d = if self.divisor == 0 {
            65536
        } else {
            self.divisor as u64
        };
        (BAUD_BASE / d).max(1) as u32
    }

    /// Bits per character on the wire including start, parity and stop bits
    fn frame_bits(&self) -> u64 {
        let data = 5 + (self.lcr & 3) as u64;
        let parity = if self.lcr & 0x08 != 0 { 1 } else { 0 };
        // Two stop bits (1.5 with 5 data bits; rounded up here)
        let stop = if self.lcr & 0x04 != 0 { 2 } else { 1 };
        1 + data + parity + stop
    }

    /// Duration of one character in nanoseconds
    pub fn char_time_ns(&self) -> u64 {
        let d = if self.divisor == 0 {
            65536
        } else {
            self.divisor as u64
        };
        // bit time = divisor * 16 / 1.8432 MHz
        self.frame_bits() * d * 1_000_000_000 / BAUD_BASE
    }

    /// Mask of the data bits of the current word length
    fn data_mask(&self) -> u8 {
        (0xFFu16 >> (3 - (self.lcr & 3))) as u8
    }

    // --------------------------------------------------------------
    // Device side
    // --------------------------------------------------------------

    /// Queue a character on the receive wire; it arrives after one
    /// character time
    pub fn receive(&mut self, byte: u8) {
        if !self.loopback() {
            self.wire.push_back(byte);
        }
    }

    /// Whether the receive wire is idle (nothing being clocked in)
    pub fn wire_idle(&self) -> bool {
        self.wire.is_empty()
    }

    /// Time until the character on the receive wire is complete, if there is one
    pub fn ns_until_received(&self) -> Option<u64> {
        match self.wire_ns {
            _ if self.wire.is_empty() => None,
            0 => Some(self.char_time_ns()),
            left => Some(left),
        }
    }

    /// Signal a break condition on the receive line
    pub fn receive_break(&mut self) {
        self.deliver(0);
        self.lsr_errors |= LSR_BI;
    }

    /// Take the next character transmitted by the host
    pub fn take_transmitted(&mut self) -> Option<u8> {
        self.tx_out.pop_front()
    }

    /// Set the modem status inputs (CTS, DSR, RI, DCD) driven by the device
    pub fn set_modem_inputs(&mut self, cts: bool, dsr: bool, ri: bool, dcd: bool) {
        if self.loopback() {
            // Inputs are disconnected in loopback; remember for later
            self.cts = cts;
            self.dsr = dsr;
            self.ri = ri;
            self.dcd = dcd;
            return;
        }
        let old = self.msr_lines();
        self.cts = cts;
        self.dsr = dsr;
        self.ri = ri;
        self.dcd = dcd;
        self.update_deltas(old);
    }

    /// DTR output
    pub fn dtr(&self) -> bool {
        self.mcr & MCR_DTR != 0 && !self.loopback()
    }

    /// RTS output
    pub fn rts(&self) -> bool {
        self.mcr & MCR_RTS != 0 && !self.loopback()
    }

    /// OUT2 output (gates the interrupt to the PC's interrupt controller)
    pub fn out2(&self) -> bool {
        self.mcr & MCR_OUT2 != 0 && !self.loopback()
    }

    /// DTR/RTS if they changed since the last call (for device callbacks)
    pub fn take_control_change(&mut self) -> Option<(bool, bool)> {
        let now = (self.dtr(), self.rts());
        if now != self.last_control {
            self.last_control = now;
            Some(now)
        } else {
            None
        }
    }

    // --------------------------------------------------------------
    // Timing
    // --------------------------------------------------------------

    /// Advance the UART by `ns` nanoseconds
    pub fn advance(&mut self, mut ns: u64) {
        let char_ns = self.char_time_ns();
        // Transmitter
        let mut t = ns;
        loop {
            if self.tx_shift.is_none() {
                if let Some(b) = self.tx.pop_front() {
                    self.tx_shift = Some((b, char_ns));
                    if self.tx.is_empty() {
                        self.thre_pending = true;
                    }
                } else {
                    break;
                }
            }
            let Some((b, left)) = self.tx_shift else {
                break;
            };
            if t < left {
                self.tx_shift = Some((b, left - t));
                break;
            }
            t -= left;
            self.tx_shift = None;
            let byte = b & self.data_mask();
            if self.loopback() {
                self.deliver(byte);
            } else {
                self.tx_out.push_back(byte);
            }
        }
        // Receiver wire
        while !self.wire.is_empty() && ns > 0 {
            if self.wire_ns == 0 {
                self.wire_ns = char_ns;
            }
            if ns < self.wire_ns {
                self.wire_ns -= ns;
                ns = 0;
                break;
            }
            ns -= self.wire_ns;
            self.wire_ns = 0;
            if let Some(b) = self.wire.pop_front() {
                self.deliver(b);
            }
        }
        if !self.rx.is_empty() {
            self.rx_idle_ns = self.rx_idle_ns.saturating_add(ns);
        }
    }

    /// A character completed on the receive side
    fn deliver(&mut self, byte: u8) {
        let byte = byte & self.data_mask();
        if self.rx.len() >= self.rx_capacity() {
            // Overrun: without FIFO the new character overwrites RBR; with
            // FIFO the shift register character is lost
            self.lsr_errors |= LSR_OE;
            if !self.fifo_enabled {
                self.rx.clear();
                self.rx.push_back(byte);
            }
        } else {
            self.rx.push_back(byte);
        }
        self.rx_idle_ns = 0;
    }

    // --------------------------------------------------------------
    // Registers
    // --------------------------------------------------------------

    fn msr_lines(&self) -> u8 {
        let (cts, dsr, ri, dcd) = if self.loopback() {
            (
                self.mcr & MCR_RTS != 0,
                self.mcr & MCR_DTR != 0,
                self.mcr & MCR_OUT1 != 0,
                self.mcr & MCR_OUT2 != 0,
            )
        } else {
            (self.cts, self.dsr, self.ri, self.dcd)
        };
        (cts as u8) << 4 | (dsr as u8) << 5 | (ri as u8) << 6 | (dcd as u8) << 7
    }

    fn update_deltas(&mut self, old: u8) {
        let new = self.msr_lines();
        let changed = old ^ new;
        if changed & 0x10 != 0 {
            self.msr_delta |= 0x01; // DCTS
        }
        if changed & 0x20 != 0 {
            self.msr_delta |= 0x02; // DDSR
        }
        if old & 0x40 != 0 && new & 0x40 == 0 {
            self.msr_delta |= 0x04; // TERI: trailing edge of RI
        }
        if changed & 0x80 != 0 {
            self.msr_delta |= 0x08; // DDCD
        }
    }

    fn lsr(&self) -> u8 {
        let mut v = self.lsr_errors;
        if !self.rx.is_empty() {
            v |= LSR_DR;
        }
        if self.tx.is_empty() {
            v |= LSR_THRE;
            if self.tx_shift.is_none() {
                v |= LSR_TEMT;
            }
        }
        if self.fifo_enabled && self.lsr_errors & LSR_BI != 0 {
            v |= LSR_FIFO_ERR;
        }
        v
    }

    /// Receive interrupt condition: data at trigger level or timed out
    fn rx_ready(&self) -> (bool, bool) {
        if self.rx.is_empty() {
            return (false, false);
        }
        if !self.fifo_enabled {
            return (true, false);
        }
        if self.rx.len() >= self.trigger {
            return (true, false);
        }
        // Character timeout: no FIFO activity for four character times
        (false, self.rx_idle_ns >= 4 * self.char_time_ns())
    }

    /// Interrupt identification (without side effects)
    fn iir(&self) -> u8 {
        let fifo_bits = if self.fifo_enabled { 0xC0 } else { 0x00 };
        let (rda, timeout) = self.rx_ready();
        let id = if self.ier & IER_RLS != 0 && self.lsr_errors & (LSR_OE | LSR_BI) != 0 {
            0x06
        } else if self.ier & IER_RDA != 0 && rda {
            0x04
        } else if self.ier & IER_RDA != 0 && timeout {
            0x0C
        } else if self.ier & IER_THRE != 0 && self.thre_pending {
            0x02
        } else if self.ier & IER_MS != 0 && self.msr_delta != 0 {
            0x00
        } else {
            0x01
        };
        fifo_bits | id
    }

    /// INTR output of the chip
    pub fn interrupt(&self) -> bool {
        self.iir() & 0x01 == 0
    }

    /// Read register `offset` (0-7)
    pub fn read(&mut self, offset: u8) -> u8 {
        match offset & 7 {
            0 if self.dlab() => self.divisor as u8,
            0 => {
                let v = self.rx.pop_front().unwrap_or(0);
                self.rx_idle_ns = 0;
                v
            }
            1 if self.dlab() => (self.divisor >> 8) as u8,
            1 => self.ier,
            2 => {
                let v = self.iir();
                if v & 0x0F == 0x02 {
                    // Reading IIR when THRE is the source clears it
                    self.thre_pending = false;
                }
                v
            }
            3 => self.lcr,
            4 => self.mcr,
            5 => {
                let v = self.lsr();
                self.lsr_errors = 0;
                v
            }
            6 => {
                let v = self.msr_lines() | self.msr_delta;
                self.msr_delta = 0;
                v
            }
            _ => {
                if self.model == UartModel::Ns8250 {
                    0xFF
                } else {
                    self.scratch
                }
            }
        }
    }

    /// Write register `offset` (0-7)
    pub fn write(&mut self, offset: u8, value: u8) {
        match offset & 7 {
            0 if self.dlab() => self.divisor = (self.divisor & 0xFF00) | value as u16,
            0 => {
                if self.tx.len() < self.tx_capacity() {
                    self.tx.push_back(value);
                } else {
                    // Writing a full FIFO/THR overwrites the last entry
                    self.tx.pop_back();
                    self.tx.push_back(value);
                }
                self.thre_pending = false;
            }
            1 if self.dlab() => {
                self.divisor = (self.divisor & 0x00FF) | (value as u16) << 8;
            }
            1 => {
                let enabling_thre = value & IER_THRE != 0 && self.ier & IER_THRE == 0;
                self.ier = value & 0x0F;
                if enabling_thre && self.tx.is_empty() {
                    self.thre_pending = true;
                }
            }
            2 => {
                if self.model != UartModel::Ns16550A {
                    return;
                }
                let enable = value & 0x01 != 0;
                if enable != self.fifo_enabled {
                    // Changing the FIFO mode clears both FIFOs
                    self.rx.clear();
                    self.tx.clear();
                }
                self.fifo_enabled = enable;
                if value & 0x02 != 0 {
                    self.rx.clear();
                    self.lsr_errors &= !LSR_OE;
                }
                if value & 0x04 != 0 {
                    self.tx.clear();
                    self.thre_pending = true;
                }
                self.trigger = [1, 4, 8, 14][(value >> 6) as usize];
            }
            3 => self.lcr = value,
            4 => {
                let old = self.msr_lines();
                self.mcr = value & 0x1F;
                self.update_deltas(old);
            }
            5 | 6 => {} // LSR/MSR are read-only (factory test)
            _ => self.scratch = value,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn uart_1200_7n1() -> Uart8250 {
        let mut u = Uart8250::new(UartModel::Ns16550A);
        u.write(3, 0x80);
        u.write(0, 96); // 115200 / 96 = 1200 baud
        u.write(1, 0);
        u.write(3, 0x02); // 7 data bits, no parity, 1 stop
        u
    }

    #[test]
    fn divisor_and_char_time() {
        let u = uart_1200_7n1();
        assert_eq!(u.baud_rate(), 1200);
        // 9 bits at 1200 baud = 7.5 ms
        assert_eq!(u.char_time_ns(), 7_500_000);
    }

    #[test]
    fn receive_timing_and_data_ready() {
        let mut u = uart_1200_7n1();
        u.receive(0x4D);
        assert_eq!(u.read(5) & LSR_DR, 0);
        u.advance(7_000_000);
        assert_eq!(u.read(5) & LSR_DR, 0);
        u.advance(600_000);
        assert_eq!(u.read(5) & LSR_DR, LSR_DR);
        assert_eq!(u.read(0), 0x4D);
        assert_eq!(u.read(5) & LSR_DR, 0);
    }

    #[test]
    fn word_length_masks_data() {
        let mut u = uart_1200_7n1();
        u.receive(0xCD);
        u.advance(10_000_000);
        assert_eq!(u.read(0), 0x4D);
    }

    #[test]
    fn overrun_without_fifo() {
        let mut u = uart_1200_7n1();
        u.receive(1);
        u.receive(2);
        u.advance(20_000_000);
        let lsr = u.read(5);
        assert_eq!(lsr & (LSR_DR | LSR_OE), LSR_DR | LSR_OE);
        assert_eq!(u.read(0), 2);
        // Error bit cleared by the LSR read
        assert_eq!(u.read(5) & LSR_OE, 0);
    }

    #[test]
    fn interrupt_priorities_and_iir() {
        let mut u = uart_1200_7n1();
        assert!(!u.interrupt());
        u.write(1, IER_RDA | IER_THRE | IER_RLS | IER_MS);
        // THR empty when ETBEI is enabled -> THRE interrupt
        assert_eq!(u.read(2) & 0x0F, 0x02);
        // That read cleared the THRE latch
        assert_eq!(u.read(2) & 0x0F, 0x01);
        u.receive(0x41);
        u.advance(10_000_000);
        assert_eq!(u.read(2) & 0x0F, 0x04);
        // Modem status change has the lowest priority
        u.set_modem_inputs(true, false, false, false);
        assert_eq!(u.read(2) & 0x0F, 0x04);
        let _ = u.read(0);
        assert_eq!(u.read(2) & 0x0F, 0x00);
        assert_eq!(u.read(6) & 0x11, 0x11); // CTS + DCTS
        assert_eq!(u.read(2) & 0x0F, 0x01);
        // Line status (overrun) is the highest priority
        u.receive(1);
        u.receive(2);
        u.advance(20_000_000);
        assert_eq!(u.read(2) & 0x0F, 0x06);
    }

    #[test]
    fn transmit_timing_and_thre() {
        let mut u = uart_1200_7n1();
        u.write(1, IER_THRE);
        let _ = u.read(2);
        u.write(0, b'A');
        // THR moves to the shift register on the next tick
        u.advance(1);
        assert_eq!(u.read(5) & (LSR_THRE | LSR_TEMT), LSR_THRE);
        assert!(u.interrupt());
        assert_eq!(u.take_transmitted(), None);
        u.advance(7_500_000);
        assert_eq!(u.read(5) & LSR_TEMT, LSR_TEMT);
        assert_eq!(u.take_transmitted(), Some(b'A'));
    }

    #[test]
    fn loopback_returns_data_and_lines() {
        let mut u = uart_1200_7n1();
        u.write(4, MCR_LOOP | MCR_RTS | MCR_OUT2);
        // RTS -> CTS, OUT2 -> DCD
        let msr = u.read(6);
        assert_eq!(msr & 0xF0, 0x90);
        u.write(0, 0x55);
        u.advance(20_000_000);
        assert_eq!(u.read(0), 0x55);
        assert_eq!(u.take_transmitted(), None);
        assert!(!u.rts());
        assert!(!u.out2());
    }

    #[test]
    fn fifo_trigger_and_timeout() {
        let mut u = uart_1200_7n1();
        u.write(2, 0x41); // FIFO on, trigger 4
        u.write(1, IER_RDA);
        assert_eq!(u.read(2) & 0xC0, 0xC0);
        for b in 0..3 {
            u.receive(b);
        }
        u.advance(3 * 7_500_000);
        assert!(!u.interrupt(), "below trigger level");
        u.advance(4 * 7_500_000);
        assert_eq!(u.read(2) & 0x0F, 0x0C, "character timeout");
        u.receive(3);
        u.advance(7_500_000);
        assert_eq!(u.read(2) & 0x0F, 0x04);
        assert_eq!((0..4).map(|_| u.read(0)).collect::<Vec<_>>(), [0, 1, 2, 3]);
        // FIFO reset
        u.receive(9);
        u.advance(7_500_000);
        u.write(2, 0x43);
        assert_eq!(u.read(5) & LSR_DR, 0);
    }

    #[test]
    fn delta_bits_and_trailing_edge_ri() {
        let mut u = uart_1200_7n1();
        u.set_modem_inputs(false, false, true, false);
        assert_eq!(u.read(6) & 0x0F, 0x00);
        u.set_modem_inputs(false, false, false, false);
        assert_eq!(u.read(6) & 0x0F, 0x04);
        u.set_modem_inputs(false, true, false, true);
        assert_eq!(u.read(6), 0xA0 | 0x0A);
    }

    #[test]
    fn control_change_notification_and_scratch() {
        let mut u = Uart8250::new(UartModel::Ns8250);
        assert_eq!(u.take_control_change(), None);
        u.write(4, MCR_DTR | MCR_RTS);
        assert_eq!(u.take_control_change(), Some((true, true)));
        assert_eq!(u.take_control_change(), None);
        u.write(7, 0x5A);
        assert_eq!(u.read(7), 0xFF, "8250 has no scratch register");
        let mut v = Uart8250::new(UartModel::Ns16450);
        v.write(7, 0x5A);
        assert_eq!(v.read(7), 0x5A);
        v.write(2, 0x01);
        assert_eq!(v.read(2) & 0xC0, 0, "no FIFO on the 16450");
    }
}

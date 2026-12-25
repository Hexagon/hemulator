//! MOS 6520 Peripheral Interface Adapter (PIA), the same as Motorola's 6820 and
//! 6821
//!
//! Two I/O ports, each with two interrupt or handshake lines. It is used in the
//! Atari 400/800/XL/XE, the Apple I, the Commodore PET, the Dragon 32 and the TRS-80
//! Color Computer, and in many arcade boards. This is a complete, system
//! independent model:
//!
//! - access the registers with [`Mos6520::read`] and [`Mos6520::write`];
//! - feed the pins with [`Mos6520::set_port_a`], [`Mos6520::set_ca1`] and so
//!   on, and look at the outputs with [`Mos6520::port_a`], [`Mos6520::ca2`] and
//!   so on;
//! - call [`Mos6520::tick`] once per clock cycle, for the pulse output of CA2
//!   and CB2;
//! - sample the interrupt lines with [`Mos6520::irq_a`] and [`Mos6520::irq_b`].
//!
//! # Registers (RS1, RS0)
//!
//! | Address | Register |
//! |---------|----------|
//! | 0       | Port A, or its data direction if CRA bit 2 is clear |
//! | 1       | CRA |
//! | 2       | Port B, or its data direction if CRB bit 2 is clear |
//! | 3       | CRB |
//!
//! # References
//!
//! - MOS Technology MCS6520 data sheet, Motorola MC6821 data sheet

use serde::{Deserialize, Serialize};

/// Bits of the control registers
const IRQ1_ENABLE: u8 = 0x01;
const C1_RISING: u8 = 0x02;
const PORT_ACCESS: u8 = 0x04;
/// With C2 as an input: interrupt enable. As an output: level, or pulse mode.
const C2_LOW_BIT: u8 = 0x08;
/// With C2 as an input: rising edge. As an output: the level is set directly.
const C2_MIDDLE_BIT: u8 = 0x10;
const C2_OUTPUT: u8 = 0x20;
const IRQ2_FLAG: u8 = 0x40;
const IRQ1_FLAG: u8 = 0x80;

/// One half of the chip
#[derive(Debug, Clone, Serialize, Deserialize)]
struct Port {
    output: u8,
    direction: u8,
    control: u8,
    /// Levels applied to the pins from outside
    input: u8,
    c1: bool,
    c2_in: bool,
    /// Level of C2 as a handshake or pulse output
    c2_strobe: bool,
    /// Port A and B notice a level of their own output C2 differently
    is_a: bool,
    /// C2 has moved as an output, which becomes a flag when it is an input again
    c2_moved: bool,
}

impl Port {
    fn new(is_a: bool) -> Self {
        Self {
            is_a,
            c2_moved: false,
            output: 0,
            direction: 0,
            control: 0,
            input: 0xFF,
            c1: true,
            c2_in: true,
            c2_strobe: true,
        }
    }

    fn reset(&mut self) {
        self.output = 0;
        self.direction = 0;
        self.control = 0;
        self.c2_strobe = true;
        self.c2_moved = false;
    }

    fn write_control(&mut self, val: u8) {
        let was_low = self.control & C2_OUTPUT != 0 && !self.c2();
        self.control = (self.control & 0xC0) | (val & 0x3F);
        if val & C2_OUTPUT != 0 {
            // An output cannot request interrupts
            self.control &= !IRQ2_FLAG;
        }
        if val & (C2_OUTPUT | C2_MIDDLE_BIT) != C2_OUTPUT {
            self.c2_strobe = true;
        }
        self.follow_c2(was_low);
    }

    /// The edge detector of C2 also sees the output. Port A remembers that it was
    /// low, for an input that waits for a rising edge. Port B remembers that it
    /// went from low to high, for any input. Pulse mode clears both.
    fn follow_c2(&mut self, was_low: bool) {
        if self.control & C2_OUTPUT == 0 {
            if self.c2_moved && (!self.is_a || self.control & C2_MIDDLE_BIT != 0) {
                self.control |= IRQ2_FLAG;
            }
            self.c2_moved = false;
        } else if self.control & (C2_MIDDLE_BIT | C2_LOW_BIT) == C2_LOW_BIT {
            self.c2_moved = false;
        } else if self.is_a {
            self.c2_moved |= !self.c2();
        } else {
            self.c2_moved = self.c2() && (was_low || self.c2_moved);
        }
    }

    fn set_c1(&mut self, level: bool) {
        if level != self.c1 && level == (self.control & C1_RISING != 0) {
            self.control |= IRQ1_FLAG;
            // End of a handshake
            self.c2_strobe = true;
        }
        self.c1 = level;
    }

    fn set_c2(&mut self, level: bool) {
        if level != self.c2_in
            && self.control & C2_OUTPUT == 0
            && level == (self.control & C2_MIDDLE_BIT != 0)
        {
            self.control |= IRQ2_FLAG;
        }
        self.c2_in = level;
    }

    fn c2(&self) -> bool {
        match self.control & (C2_OUTPUT | C2_MIDDLE_BIT) {
            C2_OUTPUT => self.c2_strobe,
            bits if bits & C2_OUTPUT != 0 => self.control & C2_LOW_BIT != 0,
            _ => self.c2_in,
        }
    }

    /// The access that starts a handshake or pulse
    fn strobe(&mut self) {
        if self.control & (C2_OUTPUT | C2_MIDDLE_BIT) == C2_OUTPUT {
            self.c2_strobe = false;
        }
    }

    fn end_pulse(&mut self) {
        if self.control & C2_LOW_BIT != 0 {
            self.c2_strobe = true;
        }
    }

    fn irq(&self) -> bool {
        (self.control & IRQ1_FLAG != 0 && self.control & IRQ1_ENABLE != 0)
            || (self.control & (IRQ2_FLAG | C2_LOW_BIT) == IRQ2_FLAG | C2_LOW_BIT
                && self.control & C2_OUTPUT == 0)
    }
}

/// PIA chip state
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Mos6520 {
    a: Port,
    b: Port,
    /// Cycles until a pulse on CA2 or CB2 ends
    pulse: u8,
}

impl Default for Mos6520 {
    fn default() -> Self {
        Self::new()
    }
}

impl Mos6520 {
    pub fn new() -> Self {
        Self {
            a: Port::new(true),
            b: Port::new(false),
            pulse: 0,
        }
    }

    /// Low level on the reset pin
    pub fn reset(&mut self) {
        self.a.reset();
        self.b.reset();
        self.pulse = 0;
    }

    /// Run one clock cycle.
    #[inline]
    pub fn tick(&mut self) {
        if self.pulse > 0 {
            self.pulse -= 1;
            if self.pulse == 0 {
                self.a.end_pulse();
                self.b.end_pulse();
            }
        }
    }

    /// Read a register without side effects.
    pub fn peek(&self, address: u8) -> u8 {
        match address & 3 {
            0 if self.a.control & PORT_ACCESS != 0 => self.port_a(),
            0 => self.a.direction,
            1 => self.a.control,
            2 if self.b.control & PORT_ACCESS != 0 => self.port_b(),
            2 => self.b.direction,
            _ => self.b.control,
        }
    }

    /// Read a register. Reading a port acknowledges its interrupts.
    pub fn read(&mut self, address: u8) -> u8 {
        let val = self.peek(address);
        match address & 3 {
            0 if self.a.control & PORT_ACCESS != 0 => {
                self.a.control &= !(IRQ1_FLAG | IRQ2_FLAG);
                self.a.strobe();
                self.pulse = 2;
            }
            2 if self.b.control & PORT_ACCESS != 0 => {
                self.b.control &= !(IRQ1_FLAG | IRQ2_FLAG);
            }
            _ => {}
        }
        val
    }

    pub fn write(&mut self, address: u8, val: u8) {
        match address & 3 {
            0 if self.a.control & PORT_ACCESS != 0 => self.a.output = val,
            0 => self.a.direction = val,
            1 => self.a.write_control(val),
            2 if self.b.control & PORT_ACCESS != 0 => {
                self.b.output = val;
                self.b.strobe();
                self.pulse = 2;
            }
            2 => self.b.direction = val,
            _ => self.b.write_control(val),
        }
    }

    /// Set the levels that the outside applies to port A.
    pub fn set_port_a(&mut self, val: u8) {
        self.a.input = val;
    }

    pub fn set_port_b(&mut self, val: u8) {
        self.b.input = val;
    }

    /// Levels on the pins of port A. It has pull-up resistors, and what is
    /// connected can pull an output low.
    pub fn port_a(&self) -> u8 {
        (self.a.output | !self.a.direction) & self.a.input
    }

    /// Levels on the pins of port B, whose outputs are stronger
    pub fn port_b(&self) -> u8 {
        (self.b.output & self.b.direction) | (self.b.input & !self.b.direction)
    }

    pub fn set_ca1(&mut self, level: bool) {
        self.a.set_c1(level);
    }

    pub fn set_ca2(&mut self, level: bool) {
        self.a.set_c2(level);
    }

    pub fn set_cb1(&mut self, level: bool) {
        self.b.set_c1(level);
    }

    pub fn set_cb2(&mut self, level: bool) {
        self.b.set_c2(level);
    }

    /// Level of CA2, whichever side drives it
    pub fn ca2(&self) -> bool {
        self.a.c2()
    }

    pub fn cb2(&self) -> bool {
        self.b.c2()
    }

    /// IRQA output (true = interrupt requested)
    #[inline]
    pub fn irq_a(&self) -> bool {
        self.a.irq()
    }

    #[inline]
    pub fn irq_b(&self) -> bool {
        self.b.irq()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const PORT_A: u8 = 0;
    const CRA: u8 = 1;
    const PORT_B: u8 = 2;
    const CRB: u8 = 3;

    #[test]
    fn data_direction_and_port_share_an_address() {
        let mut pia = Mos6520::new();
        pia.write(PORT_A, 0xF0);
        assert_eq!(pia.read(PORT_A), 0xF0);
        pia.write(CRA, 0x04);
        pia.write(PORT_A, 0x5A);
        pia.set_port_a(0xFE);
        assert_eq!(pia.read(PORT_A), 0x5E);
        // Outputs of port A can be pulled low, those of port B cannot
        pia.set_port_a(0x0F);
        assert_eq!(pia.read(PORT_A), 0x0F);
        pia.write(PORT_B, 0xF0);
        pia.write(CRB, 0x04);
        pia.write(PORT_B, 0x5A);
        pia.set_port_b(0x0F);
        assert_eq!(pia.read(PORT_B), 0x5F);
        pia.reset();
        assert_eq!(pia.port_b(), 0x0F);
    }

    #[test]
    fn c1_interrupts_on_the_chosen_edge() {
        let mut pia = Mos6520::new();
        pia.write(CRA, 0x05);
        pia.set_ca1(false);
        assert!(pia.irq_a());
        assert_eq!(pia.read(CRA), 0x85);
        pia.read(PORT_A);
        assert!(!pia.irq_a());
        pia.set_ca1(true);
        assert!(!pia.irq_a());
        pia.write(CRB, 0x06);
        pia.set_cb1(false);
        pia.set_cb1(true);
        // The flag is set even if the interrupt is off
        assert_eq!(pia.read(CRB), 0x86);
        assert!(!pia.irq_b());
    }

    #[test]
    fn c2_as_input_and_output() {
        let mut pia = Mos6520::new();
        pia.write(CRB, 0x0C);
        pia.set_cb2(false);
        assert!(pia.irq_b());
        // Becoming an output clears the flag
        pia.write(CRB, 0x34);
        assert!(!pia.cb2() && !pia.irq_b());
        pia.write(CRB, 0x3C);
        assert!(pia.cb2());
        assert_eq!(pia.read(CRB), 0x3C);
    }

    /// Sequences from the Acid800 test suite
    #[test]
    fn c2_notices_its_own_output() {
        let port_b: [([u8; 4], u8); 8] = [
            ([0x34, 0x3C, 0x3C, 0x04], 0x44),
            ([0x34, 0x3C, 0x04, 0x04], 0x44),
            ([0x34, 0x3C, 0x04, 0x24], 0x24),
            ([0x34, 0x24, 0x3C, 0x04], 0x44),
            ([0x34, 0x28, 0x3C, 0x04], 0x04),
            ([0x34, 0x04, 0x3C, 0x04], 0x04),
            ([0x34, 0x3C, 0x34, 0x04], 0x04),
            ([0x3C, 0x34, 0x3C, 0x04], 0x44),
        ];
        let port_a: [([u8; 4], u8); 7] = [
            ([0x3C, 0x3C, 0x3C, 0x14], 0x14),
            ([0x3C, 0x3C, 0x34, 0x14], 0x54),
            ([0x3C, 0x34, 0x3C, 0x14], 0x54),
            ([0x34, 0x34, 0x34, 0x04], 0x04),
            ([0x34, 0x34, 0x2C, 0x14], 0x14),
            ([0x34, 0x34, 0x24, 0x14], 0x54),
            ([0x34, 0x34, 0x14, 0x34], 0x34),
        ];
        for (control, port, tests) in [(CRA, PORT_A, &port_a[..]), (CRB, PORT_B, &port_b)] {
            let mut pia = Mos6520::new();
            for (writes, result) in tests {
                writes.iter().for_each(|&val| pia.write(control, val));
                assert_eq!(pia.read(control), *result, "{writes:X?}");
                pia.write(control, 0x3C);
                pia.read(port);
            }
        }
    }

    #[test]
    fn handshake_and_pulse() {
        let mut pia = Mos6520::new();
        pia.write(CRA, 0x24);
        pia.read(PORT_A);
        for _ in 0..5 {
            pia.tick();
        }
        assert!(!pia.ca2());
        pia.set_ca1(false);
        assert!(pia.ca2());
        pia.write(CRB, 0x2C);
        pia.write(PORT_B, 0);
        pia.tick();
        assert!(!pia.cb2());
        pia.tick();
        assert!(pia.cb2());
    }
}

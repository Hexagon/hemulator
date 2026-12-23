//! MOS 6532 RIOT: 128 bytes of RAM, two I/O ports and an interval timer.
//!
//! The chip is used in the Atari 2600 and 7800, in Commodore disk drives and
//! printers, and in many arcade boards and pinball machines. This is a
//! complete, system independent model:
//!
//! - call [`Mos6532::tick`] once per clock cycle, before the access of that
//!   cycle;
//! - access the RAM with [`Mos6532::read_ram`] and [`Mos6532::write_ram`],
//!   and the registers with [`Mos6532::read`] and [`Mos6532::write`] (address
//!   lines A0-A4);
//! - feed the port pins with [`Mos6532::set_port_a`] and
//!   [`Mos6532::set_port_b`];
//! - sample the interrupt line with [`Mos6532::irq_line`].
//!
//! # Timer
//!
//! Writing the timer selects a prescaler of 1, 8, 64 or 1024 cycles. The first
//! decrement follows on the next cycle, the rest at the prescaler's pace. On
//! the step from 0 to $FF the interrupt flag is set, and from there the timer
//! counts every cycle until the flag is cleared by reading (or writing) the
//! timer. The prescaler keeps running all the time.
//!
//! # References
//!
//! - MOS Technology 6532 data sheet
//! - <https://problemkaputt.de/2k6specs.htm> (chapter "PIA 6532")

use crate::serde_state::big_array;
use serde::{Deserialize, Serialize};

pub const RAM_SIZE: usize = 128;

/// Interrupt flag bits, as read from the flag register
const TIMER_FLAG: u8 = 0x80;
const PA7_FLAG: u8 = 0x40;

const PRESCALERS: [u16; 4] = [1, 8, 64, 1024];

/// MOS 6532 chip
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Mos6532 {
    #[serde(with = "big_array")]
    ram: [u8; RAM_SIZE],

    /// Output registers, data direction (1 = output) and levels applied to
    /// the pins from the outside, for port A and B
    output: [u8; 2],
    direction: [u8; 2],
    input: [u8; 2],

    timer: u8,
    prescaler: u16,
    /// Cycles since the prescaler's last pulse
    elapsed: u16,
    /// The timer passed zero in this very cycle
    just_expired: bool,

    flags: u8,
    timer_irq: bool,
    pa7_irq: bool,
    /// PA7 interrupts on the rising (true) or falling edge
    pa7_rising: bool,
}

impl Default for Mos6532 {
    fn default() -> Self {
        Self::new()
    }
}

impl Mos6532 {
    pub fn new() -> Self {
        Self {
            ram: [0; RAM_SIZE],
            output: [0; 2],
            direction: [0; 2],
            input: [0xFF; 2],
            timer: 0xFF,
            prescaler: 1024,
            elapsed: 0,
            just_expired: false,
            flags: 0,
            timer_irq: false,
            pa7_irq: false,
            pa7_rising: false,
        }
    }

    /// The RES pin: clears the I/O registers. RAM and timer are not affected.
    pub fn reset(&mut self) {
        self.output = [0; 2];
        self.direction = [0; 2];
        self.flags &= !PA7_FLAG;
        self.timer_irq = false;
        self.pa7_irq = false;
        self.pa7_rising = false;
    }

    /// One clock cycle.
    #[inline]
    pub fn tick(&mut self) {
        self.just_expired = false;
        self.elapsed += 1;
        let pulse = self.elapsed >= self.prescaler;
        if pulse {
            self.elapsed = 0;
        }
        if pulse || self.flags & TIMER_FLAG != 0 {
            if self.timer == 0 && self.flags & TIMER_FLAG == 0 {
                self.flags |= TIMER_FLAG;
                self.just_expired = true;
            }
            self.timer = self.timer.wrapping_sub(1);
        }
    }

    pub fn read_ram(&self, addr: u8) -> u8 {
        self.ram[addr as usize % RAM_SIZE]
    }

    pub fn write_ram(&mut self, addr: u8, val: u8) {
        self.ram[addr as usize % RAM_SIZE] = val;
    }

    pub fn ram(&self) -> &[u8; RAM_SIZE] {
        &self.ram
    }

    /// Level of the port A pins. Something outside can pull a pin low that
    /// the chip drives high.
    pub fn port_a(&self) -> u8 {
        self.port_a_output() & self.input[0]
    }

    /// What the chip drives on port A; inputs are pulled up.
    pub fn port_a_output(&self) -> u8 {
        self.output[0] | !self.direction[0]
    }

    /// Port B as the CPU reads it: outputs always read back as written.
    pub fn port_b(&self) -> u8 {
        self.output[1] & self.direction[1] | self.input[1] & !self.direction[1]
    }

    pub fn port_b_output(&self) -> u8 {
        self.output[1] | !self.direction[1]
    }

    /// Apply levels to the port A pins from the outside (1 = high or open).
    pub fn set_port_a(&mut self, pins: u8) {
        self.change_port_a(|chip| chip.input[0] = pins);
    }

    pub fn set_port_b(&mut self, pins: u8) {
        self.input[1] = pins;
    }

    /// Make a change to port A and look for the selected edge on PA7.
    fn change_port_a(&mut self, change: impl FnOnce(&mut Self)) {
        let before = self.port_a() & 0x80 != 0;
        change(self);
        let after = self.port_a() & 0x80 != 0;
        if before != after && after == self.pa7_rising {
            self.flags |= PA7_FLAG;
        }
    }

    /// Read a register without side effects.
    pub fn peek(&self, addr: u8) -> u8 {
        match addr & 0x07 {
            0 => self.port_a(),
            1 => self.direction[0],
            2 => self.port_b(),
            3 => self.direction[1],
            4 | 6 => self.timer,
            _ => self.flags,
        }
    }

    /// Read a register: A2 selects the ports or the timer, A3 the timer
    /// interrupt.
    pub fn read(&mut self, addr: u8) -> u8 {
        let val = self.peek(addr);
        match addr & 0x07 {
            4 | 6 => {
                self.timer_irq = addr & 0x08 != 0;
                if !self.just_expired {
                    self.flags &= !TIMER_FLAG;
                }
            }
            5 | 7 => self.flags &= !PA7_FLAG,
            _ => {}
        }
        val
    }

    pub fn write(&mut self, addr: u8, val: u8) {
        match addr & 0x07 {
            0 => self.change_port_a(|chip| chip.output[0] = val),
            1 => self.change_port_a(|chip| chip.direction[0] = val),
            2 => self.output[1] = val,
            3 => self.direction[1] = val,
            _ if addr & 0x10 != 0 => {
                self.timer = val;
                self.prescaler = PRESCALERS[addr as usize & 3];
                self.elapsed = self.prescaler - 1;
                self.timer_irq = addr & 0x08 != 0;
                self.flags &= !TIMER_FLAG;
            }
            _ => {
                self.pa7_rising = addr & 0x01 != 0;
                self.pa7_irq = addr & 0x02 != 0;
            }
        }
    }

    /// Interrupt request (the IRQ pin is active low; this is true when it is
    /// pulled down).
    pub fn irq_line(&self) -> bool {
        self.timer_irq && self.flags & TIMER_FLAG != 0 || self.pa7_irq && self.flags & PA7_FLAG != 0
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const TIMER: u8 = 0x04;
    const FLAGS: u8 = 0x05;
    const WRITE_T1: u8 = 0x14;
    const WRITE_T8: u8 = 0x15;
    const WRITE_T64: u8 = 0x16;
    const WRITE_T1024: u8 = 0x17;

    fn run(chip: &mut Mos6532, cycles: u32) {
        for _ in 0..cycles {
            chip.tick();
        }
    }

    #[test]
    fn ram_is_128_bytes() {
        let mut chip = Mos6532::new();
        chip.write_ram(0x80, 0x12);
        chip.write_ram(0xFF, 0x34);
        assert_eq!((chip.read_ram(0x00), chip.read_ram(0x7F)), (0x12, 0x34));
    }

    #[test]
    fn timer_counts_with_every_prescaler() {
        for (addr, interval) in [
            (WRITE_T1, 1),
            (WRITE_T8, 8),
            (WRITE_T64, 64),
            (WRITE_T1024, 1024),
        ] {
            let mut chip = Mos6532::new();
            chip.write(addr, 5);
            assert_eq!(chip.peek(TIMER), 5);
            run(&mut chip, 1);
            assert_eq!(chip.peek(TIMER), 4);
            run(&mut chip, interval - 1);
            assert_eq!(chip.peek(TIMER), 4);
            run(&mut chip, 1);
            assert_eq!(chip.peek(TIMER), 3);
            run(&mut chip, 3 * interval);
            assert_eq!((chip.peek(TIMER), chip.peek(FLAGS)), (0, 0));
            run(&mut chip, interval);
            assert_eq!((chip.peek(TIMER), chip.peek(FLAGS)), (0xFF, 0x80));
            // One count per cycle from here
            run(&mut chip, 3);
            assert_eq!(chip.peek(TIMER), 0xFC);
        }
    }

    #[test]
    fn reading_the_timer_clears_the_flag_and_restores_the_prescaler() {
        let mut chip = Mos6532::new();
        chip.write(WRITE_T64, 0);
        run(&mut chip, 1);
        // Too early in the cycle of the underflow
        assert_eq!(chip.read(TIMER), 0xFF);
        assert_eq!(chip.read(FLAGS), 0x80);
        assert_eq!(chip.read(FLAGS), 0x80);
        run(&mut chip, 10);
        assert_eq!(chip.read(TIMER), 0xF5);
        assert_eq!(chip.read(FLAGS), 0);
        run(&mut chip, 53);
        assert_eq!(chip.read(TIMER), 0xF5);
        run(&mut chip, 1);
        assert_eq!(chip.read(TIMER), 0xF4);
    }

    #[test]
    fn ports_follow_the_data_direction() {
        let mut chip = Mos6532::new();
        chip.set_port_a(0x3F);
        chip.set_port_b(0x0B);
        assert_eq!((chip.read(0), chip.read(2)), (0x3F, 0x0B));
        chip.write(1, 0xF0);
        chip.write(0, 0x50);
        // PA6 is driven high but pulled down outside
        assert_eq!(chip.read(0), 0x1F);
        assert_eq!(chip.port_a_output(), 0x5F);
        chip.write(3, 0xFF);
        chip.write(2, 0x34);
        assert_eq!(chip.read(2), 0x34);
    }

    #[test]
    fn pa7_edge_detection() {
        let mut chip = Mos6532::new();
        chip.write(0x06, 0); // falling edge, interrupt on
        chip.set_port_a(0x7F);
        assert!(chip.irq_line());
        assert_eq!(chip.read(FLAGS), 0x40);
        assert!(!chip.irq_line());
        chip.set_port_a(0xFF);
        assert_eq!(chip.read(FLAGS), 0);
        chip.write(0x05, 0); // rising edge, interrupt off
        chip.set_port_a(0x7F);
        assert_eq!(chip.read(FLAGS), 0);
        chip.set_port_a(0xFF);
        assert!(!chip.irq_line());
        assert_eq!(chip.read(FLAGS), 0x40);
    }

    #[test]
    fn timer_interrupt_enable() {
        let mut chip = Mos6532::new();
        chip.write(WRITE_T1 | 0x08, 0);
        assert!(!chip.irq_line());
        run(&mut chip, 2);
        assert!(chip.irq_line());
        chip.read(TIMER);
        assert!(!chip.irq_line());
    }
}

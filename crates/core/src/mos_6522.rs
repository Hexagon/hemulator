//! MOS 6522 Versatile Interface Adapter (VIA)
//!
//! Two I/O ports with handshake lines, two timers and a shift register. It is
//! used in the VIC-20, Commodore's disk drives, the BBC Micro, the Apple II's
//! and early Macintosh's peripherals, the Oric and the Vectrex. This is a
//! complete, system independent model:
//!
//! - call [`Mos6522::tick`] once per clock cycle, before the access of that
//!   cycle;
//! - feed the pins with [`Mos6522::set_port_a`], [`Mos6522::set_port_b`],
//!   [`Mos6522::set_ca1`] and so on, and look at the outputs with
//!   [`Mos6522::port_a`], [`Mos6522::ca2`] and so on;
//! - sample the interrupt line with [`Mos6522::irq_line`].
//!
//! # Timers
//!
//! A counter shows N in the cycle after it was started, reaches $FFFF after
//! N + 1 more cycles and sets its interrupt flag then. Timer 1 reloads itself
//! from its latch in the next cycle in both of its modes, which contradicts the
//! data sheet for the one-shot mode. Timer 2 keeps counting down.
//!
//! # References
//!
//! - MOS Technology and Rockwell 6522 data sheets
//! - Test programs "viavarious" by Groepaz, after those for the CIA by André
//!   Fachat

use serde::{Deserialize, Serialize};

/// Bits of the interrupt registers
const CA2: u8 = 0x01;
const CA1: u8 = 0x02;
const SHIFT: u8 = 0x04;
const CB2: u8 = 0x08;
const CB1: u8 = 0x10;
const TIMER2: u8 = 0x20;
const TIMER1: u8 = 0x40;

/// Bits of the auxiliary control register
const LATCH_A: u8 = 0x01;
const LATCH_B: u8 = 0x02;
const COUNT_PB6: u8 = 0x20;
const FREE_RUN: u8 = 0x40;
const TIMER1_PB7: u8 = 0x80;

/// The shift register has moved all its bits.
const SHIFT_DONE: u8 = 16;

/// How the shift register is clocked
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ShiftClock {
    Off,
    Timer2,
    /// Timer 2, without ever stopping
    FreeRunning,
    Clock,
    External,
}

/// A port with its two registers and the levels applied from outside
#[derive(Debug, Clone, Copy, Serialize, Deserialize)]
struct Port {
    output: u8,
    direction: u8,
    input: u8,
    /// Input at the last active edge of the control line
    latched: u8,
}

impl Port {
    fn new() -> Self {
        Self {
            output: 0,
            direction: 0,
            input: 0xFF,
            latched: 0xFF,
        }
    }

    /// Pins that are not driven are high.
    #[inline]
    fn pins(&self) -> u8 {
        self.output | !self.direction
    }
}

/// MOS 6522 chip
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Mos6522 {
    port_a: Port,
    port_b: Port,

    timer1: u16,
    latch1: u16,
    /// Timer 1 takes the latch in the next cycle.
    reload1: bool,
    /// Timer 1 has been started and has not expired yet.
    armed1: bool,
    /// Level that timer 1 puts on PB7
    pb7: bool,

    timer2: u16,
    latch2: u8,
    started2: bool,
    armed2: bool,
    /// Timer 2 counts clock cycles. A change of the mode takes a cycle.
    counting2: bool,
    /// Timer 2 takes the low byte of its latch again, for the shift register.
    reload2: bool,

    shift: u8,
    /// Edges of the shift clock so far, up to [`SHIFT_DONE`]
    shift_state: u8,
    /// Cycles until the shift register sees an underflow of timer 2
    shift_delay: u8,

    aux_control: u8,
    peripheral_control: u8,
    flags: u8,
    enabled: u8,

    /// Input levels
    ca1_in: bool,
    ca2_in: bool,
    cb1_in: bool,
    cb2_in: bool,
    /// Output levels
    ca2_out: bool,
    cb1_out: bool,
    cb2_out: bool,
    /// Cycles until a handshake pulse ends
    ca2_pulse: u8,
    cb2_pulse: u8,
}

impl Default for Mos6522 {
    fn default() -> Self {
        Self::new()
    }
}

impl Mos6522 {
    pub fn new() -> Self {
        Self {
            port_a: Port::new(),
            port_b: Port::new(),
            timer1: 0xFFFF,
            latch1: 0xFFFF,
            reload1: false,
            armed1: false,
            pb7: true,
            timer2: 0xFFFF,
            latch2: 0xFF,
            started2: false,
            armed2: false,
            counting2: true,
            reload2: false,
            shift: 0,
            shift_state: SHIFT_DONE,
            shift_delay: 0,
            aux_control: 0,
            peripheral_control: 0,
            flags: 0,
            enabled: 0,
            ca1_in: true,
            ca2_in: true,
            cb1_in: true,
            cb2_in: true,
            ca2_out: true,
            cb1_out: true,
            cb2_out: true,
            ca2_pulse: 0,
            cb2_pulse: 0,
        }
    }

    /// The RES pin: clears all registers except for the timers and the shift
    /// register.
    pub fn reset(&mut self) {
        for port in [&mut self.port_a, &mut self.port_b] {
            port.output = 0;
            port.direction = 0;
        }
        self.aux_control = 0;
        self.peripheral_control = 0;
        self.flags = 0;
        self.enabled = 0;
        self.armed1 = false;
        self.armed2 = false;
        self.shift_state = SHIFT_DONE;
        self.pb7 = true;
        self.ca2_out = true;
        self.cb1_out = true;
        self.cb2_out = true;
    }

    // --- Pins ---

    /// Whether the IRQ output is active
    #[inline]
    pub fn irq_line(&self) -> bool {
        self.flags & self.enabled != 0
    }

    /// Levels of the port pins as far as the chip drives them; inputs read as
    /// high.
    #[inline]
    pub fn port_a(&self) -> u8 {
        self.port_a.pins()
    }

    #[inline]
    pub fn port_b(&self) -> u8 {
        let pins = self.port_b.pins();
        if self.aux_control & TIMER1_PB7 != 0 {
            pins & 0x7F | (self.pb7 as u8) << 7
        } else {
            pins
        }
    }

    /// Apply levels from outside to the port pins.
    #[inline]
    pub fn set_port_a(&mut self, val: u8) {
        self.port_a.input = val;
    }

    #[inline]
    pub fn set_port_b(&mut self, val: u8) {
        let fallen = self.port_b.input & !val & 0x40 != 0;
        self.port_b.input = val;
        if fallen && self.aux_control & COUNT_PB6 != 0 {
            self.count_timer2();
        }
    }

    pub fn set_ca1(&mut self, level: bool) {
        if level != self.ca1_in {
            self.ca1_in = level;
            if level == (self.peripheral_control & 0x01 != 0) {
                self.flags |= CA1;
                self.port_a.latched = self.port_a.input;
                if self.ca2_mode() == 4 {
                    self.ca2_out = true;
                }
            }
        }
    }

    pub fn set_ca2(&mut self, level: bool) {
        if level != self.ca2_in {
            self.ca2_in = level;
            let mode = self.ca2_mode();
            if mode < 4 && level == (mode & 2 != 0) {
                self.flags |= CA2;
            }
        }
    }

    pub fn set_cb1(&mut self, level: bool) {
        if level != self.cb1_in {
            self.cb1_in = level;
            if self.shift_clock() == ShiftClock::External {
                self.shift_edge(level);
            }
            if level == (self.peripheral_control & 0x10 != 0) {
                self.flags |= CB1;
                self.port_b.latched = self.port_b.input;
                if self.cb2_mode() == 4 {
                    self.cb2_out = true;
                }
            }
        }
    }

    pub fn set_cb2(&mut self, level: bool) {
        if level != self.cb2_in {
            self.cb2_in = level;
            let mode = self.cb2_mode();
            if mode < 4 && level == (mode & 2 != 0) {
                self.flags |= CB2;
            }
        }
    }

    /// Level of the CA2 output; high if it is an input
    #[inline]
    pub fn ca2(&self) -> bool {
        self.ca2_mode() < 4 || self.ca2_out
    }

    /// Level of the CB1 output, the clock of the shift register
    pub fn cb1(&self) -> bool {
        self.cb1_out
    }

    /// Level of the CB2 output; high if it is an input
    #[inline]
    pub fn cb2(&self) -> bool {
        if self.is_shifting_out() {
            self.shift_out_level()
        } else {
            self.cb2_mode() < 4 || self.cb2_out
        }
    }

    /// Modes: 0-3 input (bit 0 independent, bit 1 rising edge), 4 handshake,
    /// 5 pulse, 6 low, 7 high
    #[inline]
    fn ca2_mode(&self) -> u8 {
        self.peripheral_control >> 1 & 7
    }

    #[inline]
    fn cb2_mode(&self) -> u8 {
        self.peripheral_control >> 5 & 7
    }

    // --- Clock ---

    /// One clock cycle
    #[inline]
    pub fn tick(&mut self) {
        if self.reload1 {
            self.reload1 = false;
            self.timer1 = self.latch1;
        } else {
            self.timer1 = self.timer1.wrapping_sub(1);
            if self.timer1 == 0xFFFF {
                self.expire_timer1();
            }
        }

        if self.started2 {
            self.started2 = false;
        } else if self.counting2 {
            self.count_timer2();
        }
        self.counting2 = self.aux_control & COUNT_PB6 == 0;

        if self.aux_control & 0x1C != 0 {
            self.tick_shift();
        }
        if self.ca2_pulse | self.cb2_pulse != 0 {
            self.end_pulses();
        }
    }

    fn expire_timer1(&mut self) {
        self.reload1 = true;
        let free_run = self.aux_control & FREE_RUN != 0;
        if free_run {
            self.pb7 = !self.pb7;
        } else if self.armed1 {
            self.pb7 = true;
        }
        if free_run || self.armed1 {
            self.flags |= TIMER1;
        }
        self.armed1 = free_run;
    }

    #[inline]
    fn count_timer2(&mut self) {
        if self.reload2 {
            // Only the low byte is loaded, for the shift register
            self.reload2 = false;
            self.timer2 = self.timer2 & 0xFF00 | self.latch2 as u16;
            return;
        }
        self.timer2 = self.timer2.wrapping_sub(1);
        if self.timer2 as u8 == 0xFF {
            if self.timer2 == 0xFFFF && self.armed2 {
                self.armed2 = false;
                self.flags |= TIMER2;
            }
            if self.is_timer2_shifting() {
                self.reload2 = true;
                self.shift_delay = 2;
            }
        }
    }

    fn end_pulses(&mut self) {
        if self.ca2_pulse > 0 {
            self.ca2_pulse -= 1;
            self.ca2_out |= self.ca2_pulse == 0;
        }
        if self.cb2_pulse > 0 {
            self.cb2_pulse -= 1;
            self.cb2_out |= self.cb2_pulse == 0;
        }
    }

    // --- Shift register ---

    fn shift_clock(&self) -> ShiftClock {
        match self.aux_control >> 2 & 7 {
            0 => ShiftClock::Off,
            1 | 5 => ShiftClock::Timer2,
            4 => ShiftClock::FreeRunning,
            2 | 6 => ShiftClock::Clock,
            _ => ShiftClock::External,
        }
    }

    #[inline]
    fn is_timer2_shifting(&self) -> bool {
        matches!(self.aux_control >> 2 & 7, 1 | 4 | 5)
    }

    #[inline]
    fn is_shifting_out(&self) -> bool {
        self.aux_control & 0x10 != 0
    }

    /// The bit that left the register at the last falling clock edge
    fn shift_out_level(&self) -> bool {
        self.shift & 1 != 0
    }

    fn tick_shift(&mut self) {
        match self.shift_clock() {
            ShiftClock::Timer2 | ShiftClock::FreeRunning => {
                if self.shift_delay > 0 {
                    self.shift_delay -= 1;
                    if self.shift_delay == 0 {
                        self.clock_shift();
                    }
                }
            }
            ShiftClock::Clock => {
                if self.shift_delay > 0 {
                    self.shift_delay -= 1;
                } else {
                    self.clock_shift();
                }
            }
            ShiftClock::Off | ShiftClock::External => {}
        }
    }

    /// The chip makes the clock itself: turn CB1.
    fn clock_shift(&mut self) {
        if self.shift_state < SHIFT_DONE || self.shift_clock() == ShiftClock::FreeRunning {
            self.cb1_out = !self.cb1_out;
            self.shift_edge(self.cb1_out);
        }
    }

    /// The register puts out a bit at the falling edge, and takes one at the
    /// rising edge.
    fn shift_edge(&mut self, level: bool) {
        let free_running = self.shift_clock() == ShiftClock::FreeRunning;
        if self.shift_state >= SHIFT_DONE && !free_running {
            return;
        }
        if self.is_shifting_out() {
            if !level {
                self.shift = self.shift.rotate_left(1);
            }
        } else if level {
            self.shift = self.shift << 1 | self.cb2_in as u8;
        }
        self.shift_state += 1;
        if free_running {
            self.shift_state &= SHIFT_DONE - 1;
        } else if self.shift_state >= SHIFT_DONE {
            self.flags |= SHIFT;
        }
    }

    /// Reading or writing the register starts it.
    fn start_shift(&mut self) {
        self.flags &= !SHIFT;
        if self.shift_state < SHIFT_DONE {
            return;
        }
        match self.shift_clock() {
            ShiftClock::Off | ShiftClock::FreeRunning => {}
            clock => {
                self.shift_state = 0;
                if clock == ShiftClock::Clock {
                    self.shift_delay = 1;
                }
            }
        }
    }

    // --- Registers ---

    #[inline]
    fn read_port_a(&self) -> u8 {
        if self.aux_control & LATCH_A != 0 && self.flags & CA1 != 0 {
            self.port_a.latched
        } else {
            // The pins, whoever drives them
            self.port_a.input & self.port_a.pins()
        }
    }

    #[inline]
    fn read_port_b(&self) -> u8 {
        let port = &self.port_b;
        let input = if self.aux_control & LATCH_B != 0 && self.flags & CB1 != 0 {
            port.latched
        } else {
            port.input
        };
        let val = port.output & port.direction | input & !port.direction;
        if self.aux_control & TIMER1_PB7 != 0 {
            val & 0x7F | (self.pb7 as u8) << 7
        } else {
            val
        }
    }

    /// Read without side effects.
    pub fn peek(&self, reg: u8) -> u8 {
        match reg & 0x0F {
            0x0 => self.read_port_b(),
            0x1 | 0xF => self.read_port_a(),
            0x2 => self.port_b.direction,
            0x3 => self.port_a.direction,
            0x4 => self.timer1 as u8,
            0x5 => (self.timer1 >> 8) as u8,
            0x6 => self.latch1 as u8,
            0x7 => (self.latch1 >> 8) as u8,
            0x8 => self.timer2 as u8,
            0x9 => (self.timer2 >> 8) as u8,
            0xA => self.shift,
            0xB => self.aux_control,
            0xC => self.peripheral_control,
            0xD => self.flags | (self.irq_line() as u8) << 7,
            _ => self.enabled | 0x80,
        }
    }

    #[inline]
    pub fn read(&mut self, reg: u8) -> u8 {
        let val = self.peek(reg);
        match reg & 0x0F {
            0x0 => self.clear_port_b_flags(),
            0x1 => self.access_port_a(),
            0x4 => self.flags &= !TIMER1,
            0x8 => self.flags &= !TIMER2,
            0xA => self.start_shift(),
            _ => {}
        }
        val
    }

    fn clear_port_b_flags(&mut self) {
        self.flags &= !CB1;
        // An independent input keeps its flag
        if self.cb2_mode() & 5 != 1 {
            self.flags &= !CB2;
        }
    }

    /// Port A has the handshake for reads as well.
    fn access_port_a(&mut self) {
        self.flags &= !CA1;
        if self.ca2_mode() & 5 != 1 {
            self.flags &= !CA2;
        }
        if matches!(self.ca2_mode(), 4 | 5) {
            self.ca2_out = false;
            if self.ca2_mode() == 5 {
                self.ca2_pulse = 2;
            }
        }
    }

    pub fn write(&mut self, reg: u8, val: u8) {
        match reg & 0x0F {
            0x0 => {
                self.port_b.output = val;
                self.clear_port_b_flags();
                if matches!(self.cb2_mode(), 4 | 5) {
                    self.cb2_out = false;
                    if self.cb2_mode() == 5 {
                        self.cb2_pulse = 2;
                    }
                }
            }
            0x1 => {
                self.port_a.output = val;
                self.access_port_a();
            }
            0xF => self.port_a.output = val,
            0x2 => self.port_b.direction = val,
            0x3 => self.port_a.direction = val,
            0x4 | 0x6 => self.latch1 = self.latch1 & 0xFF00 | val as u16,
            0x5 => {
                self.latch1 = self.latch1 & 0x00FF | (val as u16) << 8;
                self.reload1 = true;
                self.armed1 = true;
                self.pb7 = false;
                self.flags &= !TIMER1;
            }
            0x7 => {
                self.latch1 = self.latch1 & 0x00FF | (val as u16) << 8;
                self.flags &= !TIMER1;
            }
            0x8 => self.latch2 = val,
            0x9 => {
                self.timer2 = (val as u16) << 8 | self.latch2 as u16;
                self.started2 = self.aux_control & COUNT_PB6 == 0;
                self.reload2 = false;
                self.armed2 = true;
                self.flags &= !TIMER2;
            }
            0xA => {
                self.shift = val;
                self.start_shift();
            }
            0xB => self.write_aux_control(val),
            0xC => {
                self.peripheral_control = val;
                if self.ca2_mode() != 4 {
                    self.ca2_out = self.ca2_mode() != 6;
                }
                if self.cb2_mode() != 4 {
                    self.cb2_out = self.cb2_mode() != 6;
                }
            }
            0xD => self.flags &= !val,
            _ => {
                if val & 0x80 != 0 {
                    self.enabled |= val & 0x7F;
                } else {
                    self.enabled &= !val;
                }
            }
        }
    }

    fn write_aux_control(&mut self, val: u8) {
        if val & !self.aux_control & TIMER1_PB7 != 0 {
            self.pb7 = true;
        }
        let old_clock = self.shift_clock();
        self.aux_control = val;
        match self.shift_clock() {
            ShiftClock::Off => {
                self.flags &= !SHIFT;
                self.cb1_out = true;
                self.shift_delay = 0;
            }
            ShiftClock::Clock if old_clock != ShiftClock::Clock => self.shift_delay = 2,
            _ => {}
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn run(via: &mut Mos6522, cycles: usize) {
        for _ in 0..cycles {
            via.tick();
        }
    }

    #[test]
    fn timer1_one_shot() {
        let mut via = Mos6522::new();
        via.write(0xE, 0xC0);
        via.write(4, 3);
        via.write(5, 0);
        let mut values = Vec::new();
        for _ in 0..7 {
            via.tick();
            values.push(via.peek(4));
            assert_eq!(via.irq_line(), values.len() >= 5);
        }
        assert_eq!(values, [3, 2, 1, 0, 0xFF, 3, 2]);
        via.read(4);
        run(&mut via, 20);
        assert!(!via.irq_line());
    }

    #[test]
    fn timer1_square_wave_on_pb7() {
        let mut via = Mos6522::new();
        via.write(0xB, 0xC0);
        assert_eq!(via.port_b() & 0x80, 0x80);
        via.write(4, 8);
        via.write(5, 0);
        let mut last = via.port_b() & 0x80 != 0;
        assert!(!last);
        let mut edges = Vec::new();
        for i in 0..40 {
            via.tick();
            let level = via.port_b() & 0x80 != 0;
            if level != last {
                edges.push(i);
                last = level;
            }
        }
        assert_eq!(edges, [9, 19, 29, 39]);
    }

    #[test]
    fn timer2_counts_pulses() {
        let mut via = Mos6522::new();
        via.write(0xB, 0x20);
        run(&mut via, 2);
        via.write(8, 2);
        via.write(9, 0);
        run(&mut via, 100);
        for left in [1, 0, 0xFF] {
            assert_eq!(via.peek(0xD) & 0x20, 0);
            via.set_port_b(0xBF);
            via.set_port_b(0xFF);
            assert_eq!(via.peek(8), left);
        }
        assert_eq!(via.peek(0xD) & 0x20, 0x20);
    }

    #[test]
    fn handshake() {
        let mut via = Mos6522::new();
        // CA2 handshake, CA1 rising edge
        via.write(0xC, 0x09);
        assert!(via.ca2());
        via.write(1, 0x55);
        assert!(!via.ca2());
        via.set_ca1(false);
        assert_eq!(via.peek(0xD), 0);
        via.set_ca1(true);
        assert!(via.ca2());
        assert_eq!(via.peek(0xD), 0x02);
        via.read(0xF);
        assert_eq!(via.peek(0xD), 0x02);
        via.read(1);
        assert_eq!(via.peek(0xD), 0);
    }

    #[test]
    fn input_latch() {
        let mut via = Mos6522::new();
        via.write(0xB, 0x01);
        via.set_port_a(0x12);
        via.set_ca1(false);
        via.set_port_a(0x34);
        assert_eq!(via.read(1), 0x12);
        assert_eq!(via.read(1), 0x34);
    }

    #[test]
    fn shift_out_with_the_clock() {
        let mut via = Mos6522::new();
        via.write(0xB, 0x18);
        run(&mut via, 10);
        via.write(0xA, 0xA5);
        let mut bits = 0u8;
        let mut clock = via.cb1();
        for _ in 0..30 {
            via.tick();
            if via.cb1() && !clock {
                bits = bits << 1 | via.cb2() as u8;
            }
            clock = via.cb1();
        }
        assert_eq!(bits, 0xA5);
        assert_eq!(via.peek(0xD), 0x04);
    }

    #[test]
    fn shift_in_from_outside() {
        let mut via = Mos6522::new();
        via.write(0xB, 0x0C);
        via.read(0xA);
        for i in 0..8 {
            via.set_cb1(false);
            via.set_cb2(0xC6u8 << i & 0x80 != 0);
            via.set_cb1(true);
        }
        assert_eq!(via.peek(0xA), 0xC6);
        assert_ne!(via.peek(0xD) & 0x04, 0);
    }
}

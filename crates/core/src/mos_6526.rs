//! MOS 6526 / 6526A / 8521 CIA: two I/O ports, two timers, a time of day clock
//! and a serial shift register.
//!
//! The chip is used in the Commodore 64 and 128, in the 1570, 1571 and 1581
//! disk drives and, as the 8520 with a different clock, in the Amiga. This is
//! a complete, system independent model:
//!
//! - call [`Mos6526::tick`] once per clock cycle, before the access of that
//!   cycle;
//! - access the registers with [`Mos6526::read`] and [`Mos6526::write`];
//! - feed the port pins with [`Mos6526::set_port_a`] and
//!   [`Mos6526::set_port_b`], and read the levels the chip drives with
//!   [`Mos6526::port_a`] and [`Mos6526::port_b`];
//! - call [`Mos6526::tod_pulse`] for every mains cycle on the TOD pin;
//! - drive the CNT, SP and FLAG pins with [`Mos6526::set_cnt`],
//!   [`Mos6526::set_sp`] and [`Mos6526::set_flag`];
//! - sample the interrupt line with [`Mos6526::irq_line`].
//!
//! # Timing
//!
//! Everything in the timers passes through short pipelines: counting starts
//! two cycles after the start bit is set, a forced load takes a cycle, and a
//! timer that reaches zero is reloaded in the same cycle. The interrupt line
//! of the original 6526 falls one cycle after the event; the 6526A and 8521
//! are a cycle faster ([`Revision`]).
//!
//! # References
//!
//! - MOS Technology 6526 data sheet
//! - Wolfgang Lorenz, "A Software Model of the CIA6526"
//! - Test programs of the VICE project (`testprogs/CIA`)

use serde::{Deserialize, Serialize};

/// Chip generation
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub enum Revision {
    /// NMOS 6526, interrupts arrive one cycle late
    #[default]
    Mos6526,
    /// 6526A and HMOS-II 8521
    Mos6526A,
}

/// Interrupt sources, as in the interrupt control register
const ICR_TIMER_A: u8 = 0x01;
const ICR_TIMER_B: u8 = 0x02;
const ICR_ALARM: u8 = 0x04;
const ICR_SERIAL: u8 = 0x08;
const ICR_FLAG: u8 = 0x10;
const ICR_IRQ: u8 = 0x80;

/// Control register bits
const CR_START: u8 = 0x01;
const CR_PB_ON: u8 = 0x02;
const CR_TOGGLE: u8 = 0x04;
const CR_ONE_SHOT: u8 = 0x08;
const CR_LOAD: u8 = 0x10;
const CRA_CNT: u8 = 0x20;
const CRA_SERIAL_OUT: u8 = 0x40;
const CRA_50HZ: u8 = 0x80;
const CRB_ALARM: u8 = 0x80;

/// Stages of the counting pipeline: a pulse enters at bit 0 and makes the
/// timer count when it reaches bit 3.
const COUNT_NOW: u8 = 0x08;
const COUNT_NEXT: u8 = 0x04;

/// One of the two interval timers
#[derive(Debug, Clone, Serialize, Deserialize)]
struct Timer {
    counter: u16,
    latch: u16,
    control: u8,
    /// Clock pulses on their way to the counter
    count: u8,
    /// Reload on its way: bit 0 next cycle, bit 1 now
    load: u8,
    /// Control register one cycle ago, for the one shot bit
    one_shot: bool,
    /// Port B output: level in toggle mode, and one cycle pulse
    toggle: bool,
    pulse: bool,
}

impl Timer {
    fn new() -> Self {
        Self {
            counter: 0xFFFF,
            latch: 0xFFFF,
            control: 0,
            count: 0,
            load: 0,
            one_shot: false,
            toggle: false,
            pulse: false,
        }
    }

    /// One cycle. `clock` is true if the timer counts clock cycles. Returns
    /// whether the timer ran out.
    #[inline]
    fn tick(&mut self, clock: bool) -> bool {
        if self.count & COUNT_NOW != 0 {
            self.counter = self.counter.wrapping_sub(1);
        }
        let expired = self.counter == 0 && self.count & COUNT_NEXT != 0;
        self.pulse = expired;
        if expired {
            self.toggle = !self.toggle;
            if self.one_shot || self.control & CR_ONE_SHOT != 0 {
                self.control &= !CR_START;
                self.count = 0;
            }
            self.load |= 2;
        }
        if self.load & 2 != 0 {
            self.counter = self.latch;
            self.count &= !COUNT_NEXT;
        }
        self.load = self.load << 1 & 3;
        self.count = self.count << 1 & 0x0F;
        if clock && self.control & CR_START != 0 {
            self.count |= 1;
        }
        self.one_shot = self.control & CR_ONE_SHOT != 0;
        expired
    }

    fn write_low(&mut self, val: u8) {
        self.latch = self.latch & 0xFF00 | val as u16;
        self.latch_changed();
    }

    fn write_high(&mut self, val: u8) {
        self.latch = self.latch & 0x00FF | (val as u16) << 8;
        self.latch_changed();
        if self.control & CR_START == 0 {
            self.load |= 1;
        }
    }

    /// A write in the cycle of a reload reaches the counter as well.
    fn latch_changed(&mut self) {
        if self.load & 2 != 0 {
            self.counter = self.latch;
        }
    }

    fn write_control(&mut self, val: u8, clock: bool) {
        if val & CR_START != 0 {
            if self.control & CR_START == 0 {
                self.toggle = true;
            }
            if clock {
                self.count |= 0b11;
            } else {
                self.count &= !0b11;
            }
        } else {
            self.count &= !0b11;
        }
        if val & CR_LOAD != 0 {
            self.load |= 1;
        }
        self.control = val & !CR_LOAD;
    }

    /// Level on the port B pin, if the timer drives it
    fn output(&self) -> Option<bool> {
        (self.control & CR_PB_ON != 0).then_some(if self.control & CR_TOGGLE != 0 {
            self.toggle
        } else {
            self.pulse
        })
    }
}

/// Time of day clock: tenths, seconds, minutes and hours in BCD
#[derive(Debug, Clone, Serialize, Deserialize)]
struct TimeOfDay {
    time: [u8; 4],
    alarm: [u8; 4],
    /// Time shown while the registers are latched by a read of the hours
    latch: Option<[u8; 4]>,
    /// Stopped by a write to the hours
    stopped: bool,
    /// Mains cycles within the current tenth
    divider: u8,
    /// Time and alarm were equal
    matched: bool,
}

impl TimeOfDay {
    fn new() -> Self {
        Self {
            time: [0, 0, 0, 1],
            alarm: [0; 4],
            latch: None,
            stopped: true,
            divider: 0,
            matched: false,
        }
    }

    /// Mains cycle on the TOD pin
    fn pulse(&mut self, per_tenth: u8) {
        if self.stopped {
            return;
        }
        // A three stage ring counter that is compared with 5 or 6
        self.divider = if self.divider == per_tenth - 1 {
            self.advance();
            0
        } else {
            (self.divider + 1) % 6
        };
    }

    fn advance(&mut self) {
        /// Count a BCD digit pair. The digits are separate counters of four
        /// and three bits; returns the carry.
        fn count(value: &mut u8) -> bool {
            let (mut low, mut high) = (*value & 0x0F, *value >> 4 & 7);
            let mut carry = false;
            if low == 9 {
                low = 0;
                if high == 5 {
                    high = 0;
                    carry = true;
                } else {
                    high = high + 1 & 7;
                }
            } else {
                low = low + 1 & 0x0F;
            }
            *value = high << 4 | low;
            carry
        }

        let [tenths, seconds, minutes, hours] = &mut self.time;
        if *tenths != 9 {
            *tenths = *tenths + 1 & 0x0F;
            return;
        }
        *tenths = 0;
        if !count(seconds) || !count(minutes) {
            return;
        }
        let (mut low, mut high, mut pm) = (*hours & 0x0F, *hours & 0x10, *hours & 0x80);
        if high != 0 {
            match low {
                1 => {
                    pm ^= 0x80;
                    low = 2;
                }
                2 => {
                    low = 1;
                    high = 0;
                }
                _ => low = low + 1 & 0x0F,
            }
        } else if low == 9 {
            low = 0;
            high = 0x10;
        } else {
            low = low + 1 & 0x0F;
        }
        *hours = pm | high | low;
    }

    fn read(&mut self, reg: usize) -> u8 {
        if reg == 3 && self.latch.is_none() {
            self.latch = Some(self.time);
        }
        let val = self.latch.unwrap_or(self.time)[reg];
        if reg == 0 {
            self.latch = None;
        }
        val
    }

    fn write(&mut self, reg: usize, val: u8, alarm: bool) {
        let mut val = val & [0x0F, 0x7F, 0x7F, 0x9F][reg];
        if alarm {
            self.alarm[reg] = val;
            return;
        }
        match reg {
            0 => {
                if self.stopped {
                    self.divider = 0;
                }
                self.stopped = false;
            }
            3 => {
                self.stopped = true;
                // The AM/PM flag flips when 12 is written
                if val & 0x1F == 0x12 {
                    val ^= 0x80;
                }
            }
            _ => {}
        }
        self.time[reg] = val;
    }

    /// Returns true when the time becomes equal to the alarm.
    fn check_alarm(&mut self) -> bool {
        let matched = self.time == self.alarm;
        let edge = matched && !self.matched;
        self.matched = matched;
        edge
    }
}

/// Serial port
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
struct Serial {
    data: u8,
    shift: u8,
    /// A byte waits in the data register
    loaded: bool,
    /// CNT edges left of the byte being sent
    edges: u8,
    /// Bits received
    received: u8,
    /// Level the chip drives on CNT, and on its way there
    cnt_out: bool,
    cnt_pipe: u8,
    sp_out: bool,
    /// Pins
    cnt_in: bool,
    sp_in: bool,
    /// Interrupt on its way
    irq: u8,
}

/// MOS 6526 chip
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Mos6526 {
    revision: Revision,
    /// Output registers, data direction (1 = output) and levels applied to
    /// the pins from the outside, for port A and B
    output: [u8; 2],
    direction: [u8; 2],
    input: [u8; 2],

    timer_a: Timer,
    timer_b: Timer,
    tod: TimeOfDay,
    serial: Serial,

    /// Interrupt flags, mask and line
    flags: u8,
    mask: u8,
    irq: bool,
    /// Interrupt on its way to the line: bit 0 in the next cycle
    irq_pipe: u8,
    /// Set in the cycle of an interrupt register read
    icr_read: bool,
    flag_pin: bool,
}

impl Mos6526 {
    pub fn new(revision: Revision) -> Self {
        Self {
            revision,
            output: [0; 2],
            direction: [0; 2],
            input: [0xFF; 2],
            timer_a: Timer::new(),
            timer_b: Timer::new(),
            tod: TimeOfDay::new(),
            serial: Serial {
                cnt_out: true,
                cnt_in: true,
                sp_in: true,
                ..Default::default()
            },
            flags: 0,
            mask: 0,
            irq: false,
            irq_pipe: 0,
            icr_read: false,
            flag_pin: true,
        }
    }

    pub fn revision(&self) -> Revision {
        self.revision
    }

    /// The RES pin
    pub fn reset(&mut self) {
        let input = self.input;
        *self = Self::new(self.revision);
        self.input = input;
    }

    /// One clock cycle.
    #[inline]
    pub fn tick(&mut self) {
        self.icr_read = false;
        if self.irq_pipe & 1 != 0 {
            self.irq = true;
        }
        self.irq_pipe >>= 1;

        let expired_a = self.timer_a.tick(self.timer_a.control & CRA_CNT == 0);
        if expired_a {
            self.raise(ICR_TIMER_A);
            self.serial_clock();
            let mode = self.timer_b.control & 0x60;
            if (mode == 0x40 || mode == 0x60 && self.cnt())
                && self.timer_b.control & CR_START != 0
            {
                self.timer_b.count |= 2;
            }
        }
        if self.timer_b.tick(self.timer_b.control & 0x60 == 0) {
            self.raise(ICR_TIMER_B);
        }
        self.serial_tick();
    }

    /// Set an interrupt flag, and the line if the source is enabled.
    fn raise(&mut self, source: u8) {
        self.flags |= source;
        if self.mask & source != 0 {
            self.request();
        }
    }

    fn request(&mut self) {
        match self.revision {
            Revision::Mos6526 => self.irq_pipe |= 1,
            Revision::Mos6526A => self.irq = true,
        }
    }

    /// Whether the chip pulls its interrupt pin low
    #[inline]
    pub fn irq_line(&self) -> bool {
        self.irq
    }

    // --- Ports ---

    /// Levels applied to the port A pins from the outside
    pub fn set_port_a(&mut self, val: u8) {
        self.input[0] = val;
    }

    pub fn set_port_b(&mut self, val: u8) {
        self.input[1] = val;
    }

    /// Levels the chip drives on port A. Inputs are pulled up.
    #[inline]
    pub fn port_a(&self) -> u8 {
        self.output[0] | !self.direction[0]
    }

    /// Levels the chip drives on port B, including the timer outputs
    pub fn port_b(&self) -> u8 {
        let mut val = self.output[1] | !self.direction[1];
        for (timer, bit) in [(&self.timer_a, 6), (&self.timer_b, 7)] {
            if let Some(level) = timer.output() {
                val = val & !(1 << bit) | (level as u8) << bit;
            }
        }
        val
    }

    // --- Serial port and handshake pins ---

    /// Level of the CNT line
    fn cnt(&self) -> bool {
        self.serial.cnt_in && self.serial.cnt_out
    }

    /// Level the chip drives on CNT
    pub fn cnt_out(&self) -> bool {
        self.serial.cnt_out
    }

    /// Level the chip drives on SP
    pub fn sp_out(&self) -> bool {
        self.timer_a.control & CRA_SERIAL_OUT == 0 || self.serial.sp_out
    }

    pub fn set_sp(&mut self, level: bool) {
        self.serial.sp_in = level;
    }

    /// Level applied to CNT from the outside
    pub fn set_cnt(&mut self, level: bool) {
        let before = self.cnt();
        self.serial.cnt_in = level;
        if !before && self.cnt() {
            self.cnt_rising();
        }
    }

    fn cnt_rising(&mut self) {
        let start = |timer: &Timer, mask, mode| {
            timer.control & CR_START != 0 && timer.control & mask == mode
        };
        if start(&self.timer_a, CRA_CNT, CRA_CNT) {
            self.timer_a.count |= 2;
        }
        if start(&self.timer_b, 0x60, 0x20) {
            self.timer_b.count |= 2;
        }
        if self.timer_a.control & CRA_SERIAL_OUT == 0 {
            let serial = &mut self.serial;
            serial.shift = serial.shift << 1 | serial.sp_in as u8;
            serial.received += 1;
            if serial.received == 8 {
                serial.received = 0;
                serial.data = serial.shift;
                serial.irq |= 0b100;
            }
        }
    }

    /// Timer A ran out: half a bit of the byte being sent
    fn serial_clock(&mut self) {
        if self.timer_a.control & CRA_SERIAL_OUT == 0 {
            return;
        }
        let serial = &mut self.serial;
        if serial.edges == 0 && serial.loaded {
            serial.loaded = false;
            serial.shift = serial.data;
            serial.edges = 16;
        }
        if serial.edges > 0 {
            serial.cnt_pipe |= 0b100;
        }
    }

    fn serial_tick(&mut self) {
        if self.serial.cnt_pipe & 1 != 0 && self.serial.edges > 0 {
            let serial = &mut self.serial;
            serial.edges -= 1;
            let before = serial.cnt_out;
            serial.cnt_out = serial.edges & 1 == 0;
            if serial.cnt_out {
                if serial.edges == 0 {
                    serial.irq |= 0b100;
                }
            } else {
                serial.sp_out = serial.shift & 0x80 != 0;
                serial.shift <<= 1;
            }
            if !before && self.cnt() {
                self.cnt_rising();
            }
        }
        self.serial.cnt_pipe >>= 1;
        if self.serial.irq & 1 != 0 {
            self.raise(ICR_SERIAL);
        }
        self.serial.irq >>= 1;
    }

    /// Level of the FLAG pin; a falling edge is an interrupt source.
    pub fn set_flag(&mut self, level: bool) {
        if self.flag_pin && !level {
            self.raise(ICR_FLAG);
        }
        self.flag_pin = level;
    }

    // --- Time of day ---

    /// Pulse on the TOD pin (50 or 60 Hz)
    pub fn tod_pulse(&mut self) {
        let per_tenth = if self.timer_a.control & CRA_50HZ != 0 {
            5
        } else {
            6
        };
        self.tod.pulse(per_tenth);
        self.check_alarm();
    }

    fn check_alarm(&mut self) {
        if self.tod.check_alarm() {
            self.raise(ICR_ALARM);
        }
    }

    // --- Registers ---

    pub fn read(&mut self, reg: u8) -> u8 {
        match reg & 0x0F {
            reg @ 0x08..=0x0B => self.tod.read(reg as usize - 8),
            0x0D => {
                let val = self.peek(0x0D);
                self.flags = 0;
                self.irq = false;
                self.irq_pipe = 0;
                self.icr_read = true;
                val
            }
            reg => self.peek(reg),
        }
    }

    /// Read a register without side effects.
    pub fn peek(&self, reg: u8) -> u8 {
        match reg & 0x0F {
            0x00 => self.port_a() & self.input[0],
            0x01 => {
                // Pins driven by a timer show its output
                self.port_b() & self.input[1]
            }
            reg @ 0x02..=0x03 => self.direction[reg as usize - 2],
            0x04 => self.timer_a.counter as u8,
            0x05 => (self.timer_a.counter >> 8) as u8,
            0x06 => self.timer_b.counter as u8,
            0x07 => (self.timer_b.counter >> 8) as u8,
            reg @ 0x08..=0x0B => self.tod.latch.unwrap_or(self.tod.time)[reg as usize - 8],
            0x0C => self.serial.data,
            0x0D => self.flags | if self.irq { ICR_IRQ } else { 0 },
            0x0E => self.timer_a.control,
            _ => self.timer_b.control,
        }
    }

    pub fn write(&mut self, reg: u8, val: u8) {
        match reg & 0x0F {
            reg @ 0x00..=0x01 => self.output[reg as usize] = val,
            reg @ 0x02..=0x03 => self.direction[reg as usize - 2] = val,
            0x04 => self.timer_a.write_low(val),
            0x05 => self.timer_a.write_high(val),
            0x06 => self.timer_b.write_low(val),
            0x07 => self.timer_b.write_high(val),
            reg @ 0x08..=0x0B => {
                let alarm = self.timer_b.control & CRB_ALARM != 0;
                self.tod.write(reg as usize - 8, val, alarm);
                self.check_alarm();
            }
            0x0C => {
                self.serial.data = val;
                self.serial.loaded = true;
            }
            0x0D => {
                if val & 0x80 != 0 {
                    self.mask |= val & 0x1F;
                } else {
                    self.mask &= !val;
                }
                if self.flags & self.mask != 0 && !self.irq {
                    self.request();
                }
            }
            0x0E => {
                if (val ^ self.timer_a.control) & CRA_SERIAL_OUT != 0 {
                    // Changing the direction aborts the transfer
                    let serial = &mut self.serial;
                    serial.edges = 0;
                    serial.received = 0;
                    serial.loaded = false;
                    serial.cnt_pipe = 0;
                    serial.cnt_out = true;
                }
                self.timer_a.write_control(val, val & CRA_CNT == 0);
            }
            _ => self.timer_b.write_control(val, val & 0x60 == 0),
        }
    }
}

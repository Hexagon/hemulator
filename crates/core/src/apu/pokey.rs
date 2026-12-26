//! Atari POKEY (C012294): sound, timers, keyboard scan, pot scan and serial port.
//!
//! The chip is used in the Atari 400/800/XL/XE computers, the Atari 5200, the
//! Atari 7800 (on some cartridges) and many arcade boards. This is a
//! machine-cycle accurate model of the documented behaviour, independent of
//! the system it is wired into:
//!
//! - call [`Pokey::tick`] once per machine cycle (1.79 MHz), after the CPU's
//!   access of that cycle;
//! - access registers with [`Pokey::read`] and [`Pokey::write`] (the low four
//!   address bits);
//! - feed the inputs with [`Pokey::set_pot`] and [`Pokey::set_keys`];
//! - connect the serial port with [`Pokey::set_serial_input`] and
//!   [`Pokey::take_serial_output`];
//! - sample the interrupt line with [`Pokey::irq_line`] and take audio with
//!   [`Pokey::take_samples`].
//!
//! # Timers
//!
//! A timer that underflows on cycle `U` reloads on `U+3` and fires (audio
//! clock, interrupt) on `U+4`, which gives the well-known periods of `N+4`
//! cycles (8 bit) and `N+7` cycles (16 bit) with the 1.79 MHz clock, and
//! `(N+1) * 28` or `(N+1) * 114` cycles with the slow clocks.
//!
//! # References
//!
//! - Altirra Hardware Reference Manual, chapter 5
//!   (<https://www.virtualdub.org/downloads/Altirra%20Hardware%20Reference%20Manual.pdf>)
//! - POKEY chip specification C012294 (Atari, 1982)

use serde::{Deserialize, Serialize};
use std::collections::VecDeque;

/// Machine clock on NTSC systems in Hz.
pub const NTSC_CLOCK: f64 = 1_789_772.5;

/// AUDCTL bits
mod audctl {
    pub const CLOCK_15KHZ: u8 = 0x01;
    pub const HIGHPASS_2: u8 = 0x02;
    pub const HIGHPASS_1: u8 = 0x04;
    pub const LINK_34: u8 = 0x08;
    pub const LINK_12: u8 = 0x10;
    pub const FAST_3: u8 = 0x20;
    pub const FAST_1: u8 = 0x40;
    pub const POLY9: u8 = 0x80;
}

/// IRQEN/IRQST bits
mod irq {
    pub const TIMER1: u8 = 0x01;
    pub const TIMER2: u8 = 0x02;
    pub const TIMER4: u8 = 0x04;
    pub const SEROUT_DONE: u8 = 0x08;
    pub const SEROUT_READY: u8 = 0x10;
    pub const SERIN_READY: u8 = 0x20;
    pub const KEYBOARD: u8 = 0x40;
    pub const BREAK: u8 = 0x80;
}

/// Pot counter value at which a scan ends.
pub const POT_MAX: u8 = 228;

/// Cycle at which the slow clocks first tick after initialization mode ends.
/// Both are truncated polynomial counters that restart part-way through: 19 and
/// 78 cycles before their next pulse, which takes two more to reach the timers.
const FIRST_TICK_64KHZ: u8 = 21;
const FIRST_TICK_15KHZ: u8 = 80;

/// Cycles from the output clock until the shift register moves
const SEROUT_DELAY: u8 = 2;

/// Upper limit of buffered audio (about a quarter of a second).
const MAX_SAMPLES: usize = 11025;

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
struct Timer {
    count: u8,
    /// Cycles left until the timer fires after an underflow (4..=1), 0 = idle
    delay: u8,
}

/// Key scan state machine (states 0, 1, 3, 2 in the hardware documentation)
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
enum KeyState {
    Up,
    DebounceDown,
    Down,
    DebounceUp,
}

/// Keys seen by the keyboard scan.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct KeyMatrix {
    /// Bit n = the key with scan code n is down
    pub keys: u64,
    pub control: bool,
    pub shift: bool,
    pub brk: bool,
}

/// A byte sent through the serial output
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct SerialByte {
    pub data: u8,
    /// Machine cycles for its ten bits, which tell the baud rate
    pub cycles: u32,
}

/// Level of a serial line without a signal
fn idle() -> bool {
    true
}

/// POKEY chip
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Pokey {
    audf: [u8; 4],
    audc: [u8; 4],
    audctl: u8,
    skctl: u8,
    irqen: u8,
    /// Interrupt status, active low (bit 3 is generated on read)
    irqst: u8,

    timers: [Timer; 4],
    /// Cycles until STIMER reloads the timers, 0 = idle
    stimer: u8,
    /// Cycles until a two-tone resync reloads timers 1 and 2, 0 = idle
    resync: u8,
    /// Cycles until the next tick of the 64 kHz and 15 kHz clocks
    clock64: u8,
    clock15: u8,

    /// Noise flip-flop / square wave divider of each channel
    output: [bool; 4],
    /// High-pass flip-flops of channels 1 and 2
    highpass: [bool; 2],
    poly4: u8,
    poly5: u8,
    poly17: u32,
    /// Last outputs of the noise generators, newest in bit 0. Channel n sees
    /// the noise n cycles late.
    noise4: u8,
    noise5: u8,
    noise17: u8,

    pot_position: [u8; 8],
    pot: [u8; 8],
    pot_count: u8,
    allpot: u8,

    matrix: KeyMatrix,
    key_state: KeyState,
    key_counter: u8,
    key_compare: u8,
    kbcode: u8,
    shift_latch: bool,
    control_latch: bool,
    break_latch: bool,
    /// SKSTAT error latches (bits 5-7), active low
    skstat_errors: u8,

    serout: Option<u8>,
    serout_shift: u16,
    serout_bits: u8,
    serout_clock: bool,
    /// Cycles until the output shift register moves, 0 = idle
    #[serde(default)]
    serout_delay: u8,
    /// Byte in the output shift register, and cycles since its start bit
    #[serde(default)]
    serout_data: u8,
    #[serde(default)]
    serout_cycles: u32,
    #[serde(default)]
    sent: Option<SerialByte>,

    /// Level of the serial input line
    #[serde(default = "idle")]
    serin_level: bool,
    #[serde(default)]
    serin: u8,
    #[serde(default)]
    serin_shift: u16,
    /// Bits until the byte in the shift register is complete, 0 = idle
    #[serde(default)]
    serin_bits: u8,
    /// Asynchronous receive has seen a start bit, so its timers run
    #[serde(default)]
    serin_running: bool,
    #[serde(default)]
    serin_clock: bool,

    /// Level of the console speaker, and cycles in this sample that it was on
    #[serde(default)]
    speaker: bool,
    #[serde(default)]
    speaker_cycles: u32,

    /// Sum of the channel levels, updated when an input changes
    level: u8,
    sample_sum: u32,
    sample_cycles: u32,
    /// Position within the current sample, in output samples per cycle
    sample_phase: f64,
    sample_step: f64,
    dc: f32,
    // Not in states of version 0.0.44 and older
    #[serde(default)]
    samples: VecDeque<i16>,
    #[serde(default)]
    last_sample: i16,
}

impl Default for Pokey {
    fn default() -> Self {
        Self::new(NTSC_CLOCK, 44_100.0)
    }
}

impl Pokey {
    /// Create a chip running at `clock` Hz that produces `sample_rate` audio.
    pub fn new(clock: f64, sample_rate: f64) -> Self {
        Self {
            audf: [0; 4],
            audc: [0; 4],
            audctl: 0,
            skctl: 0,
            irqen: 0,
            irqst: 0xFF,
            timers: Default::default(),
            stimer: 0,
            resync: 0,
            clock64: FIRST_TICK_64KHZ,
            clock15: FIRST_TICK_15KHZ,
            output: [true; 4],
            highpass: [true; 2],
            poly4: 0,
            poly5: 0,
            poly17: 0x1FFFF,
            noise4: 0,
            noise5: 0,
            noise17: 0,
            pot_position: [POT_MAX; 8],
            pot: [POT_MAX; 8],
            pot_count: POT_MAX,
            allpot: 0,
            matrix: KeyMatrix::default(),
            key_state: KeyState::Up,
            key_counter: 0,
            key_compare: 0,
            kbcode: 0xFF,
            shift_latch: false,
            control_latch: false,
            break_latch: false,
            skstat_errors: 0xE0,
            serout: None,
            serout_shift: 0x3FF,
            serout_bits: 0,
            serout_clock: false,
            serout_delay: 0,
            serout_data: 0,
            serout_cycles: 0,
            sent: None,
            serin_level: true,
            serin: 0,
            serin_shift: 0,
            serin_bits: 0,
            serin_running: false,
            serin_clock: false,
            speaker: false,
            speaker_cycles: 0,
            level: 0,
            sample_sum: 0,
            sample_cycles: 0,
            sample_phase: 0.0,
            sample_step: sample_rate / clock,
            dc: 0.0,
            samples: VecDeque::new(),
            last_sample: 0,
        }
    }

    /// Return to the power-on state, keeping the inputs.
    pub fn reset(&mut self) {
        let fresh = Self {
            pot_position: self.pot_position,
            matrix: self.matrix,
            serin_level: self.serin_level,
            sample_step: self.sample_step,
            samples: std::mem::take(&mut self.samples),
            last_sample: self.last_sample,
            dc: self.dc,
            ..Self::default()
        };
        *self = fresh;
    }

    /// Position of a pot input as the count a slow scan reports (0..=228).
    pub fn set_pot(&mut self, index: usize, position: u8) {
        self.pot_position[index & 7] = position.min(POT_MAX);
    }

    /// Set the keys that are down.
    pub fn set_keys(&mut self, matrix: KeyMatrix) {
        self.matrix = matrix;
    }

    /// Set the level of the serial input line: high is a 1 bit, or no signal.
    #[inline]
    pub fn set_serial_input(&mut self, level: bool) {
        self.serin_level = level;
    }

    /// Take the last byte that has left the serial output completely.
    #[inline]
    pub fn take_serial_output(&mut self) -> Option<SerialByte> {
        self.sent.take()
    }

    /// Set the level of a speaker that a program drives directly. It is not
    /// part of the chip, but it is mixed with its sound.
    pub fn set_speaker(&mut self, level: bool) {
        self.speaker = level;
    }

    /// Level of the interrupt output (true = interrupt requested).
    #[inline]
    pub fn irq_line(&self) -> bool {
        !self.irq_status() & (self.irqen | irq::SEROUT_DONE) & self.irqen != 0
    }

    #[inline]
    fn irq_status(&self) -> u8 {
        // "Serial output complete" is not latched: it follows the shift register
        if self.serout_bits == 0 {
            self.irqst & !irq::SEROUT_DONE
        } else {
            self.irqst | irq::SEROUT_DONE
        }
    }

    /// Read a register. Reads have no side effects.
    pub fn read(&self, reg: u8) -> u8 {
        match reg & 0x0F {
            r @ 0x00..=0x07 => self.pot[r as usize],
            0x08 => self.allpot,
            0x09 => self.kbcode,
            // Eight bits of the 9/17-bit noise generator
            0x0A => (self.poly17 >> 8) as u8,
            0x0E => self.irq_status(),
            0x0F => {
                let held = matches!(self.key_state, KeyState::Down | KeyState::DebounceUp);
                0x01 | self.skstat_errors
                    | (self.serin_level as u8) << 4
                    | if self.serin_bits > 0 { 0 } else { 0x02 }
                    | if held { 0 } else { 0x04 }
                    | if self.shift_latch { 0 } else { 0x08 }
            }
            0x0D => self.serin,
            _ => 0xFF,
        }
    }

    /// Write a register.
    pub fn write(&mut self, reg: u8, val: u8) {
        match reg & 0x0F {
            r @ 0x00..=0x07 => {
                let ch = (r >> 1) as usize;
                if r & 1 == 0 {
                    self.audf[ch] = val;
                } else {
                    self.audc[ch] = val;
                    self.update_level();
                }
            }
            0x08 => {
                self.audctl = val;
                // A disabled high-pass filter holds its flip-flop at 1
                if val & audctl::HIGHPASS_1 == 0 {
                    self.highpass[0] = true;
                }
                if val & audctl::HIGHPASS_2 == 0 {
                    self.highpass[1] = true;
                }
                self.update_level();
            }
            0x09 => {
                // STIMER: reload all timers, preempting one that just
                // underflowed, and set the output flip-flops
                self.stimer = 3;
                for t in &mut self.timers {
                    if t.delay == 4 {
                        t.delay = 0;
                    }
                }
                self.output = [true; 4];
                self.update_level();
            }
            // SKRES: clear the SKSTAT error bits
            0x0A => self.skstat_errors = 0xE0,
            0x0B => {
                self.pot_count = 0;
                self.allpot = 0xFF;
                self.pot = [0; 8];
                self.latch_pots();
            }
            0x0D => self.serout = Some(val),
            0x0E => {
                self.irqen = val;
                self.irqst |= !val;
            }
            0x0F => self.write_skctl(val),
            _ => {}
        }
    }

    fn write_skctl(&mut self, val: u8) {
        self.skctl = val;
        if self.init_mode() {
            self.clock64 = FIRST_TICK_64KHZ;
            self.clock15 = FIRST_TICK_15KHZ;
            self.serout = None;
            self.serout_bits = 0;
            self.serout_delay = 0;
            self.serin_bits = 0;
        }
        if val & 0x10 == 0 || self.init_mode() {
            self.serin_running = false;
        }
        if val & 0x70 == 0 {
            self.serout_clock = false;
        }
        if val & 0x02 == 0 {
            self.key_state = KeyState::Up;
            self.key_counter = 0;
        }
    }

    /// Initialization mode: SKCTL bits 0 and 1 clear.
    #[inline]
    fn init_mode(&self) -> bool {
        self.skctl & 0x03 == 0
    }

    /// Advance the chip by one machine cycle.
    pub fn tick(&mut self) {
        let (tick64, tick15) = if self.init_mode() {
            self.poly4 = 0;
            self.poly5 = 0;
            self.shift_poly17(true);
            (false, false)
        } else {
            self.poly4 = (self.poly4 << 1 | !(self.poly4 >> 3 ^ self.poly4 >> 2) & 1) & 0x0F;
            self.poly5 = (self.poly5 << 1 | !(self.poly5 >> 4 ^ self.poly5 >> 2) & 1) & 0x1F;
            self.shift_poly17(false);
            (
                Self::count_down(&mut self.clock64, 28),
                Self::count_down(&mut self.clock15, 114),
            )
        };
        self.noise4 = self.noise4 << 1 | self.poly4 >> 3;
        self.noise5 = self.noise5 << 1 | self.poly5 >> 4;
        self.noise17 = self.noise17 << 1 | (!self.poly17 >> 8 & 1) as u8;

        // Asynchronous receive starts its timers with the start bit
        if !self.serin_level && !self.serin_running && self.skctl & 0x10 != 0 && !self.init_mode() {
            self.serin_running = true;
            self.serin_clock = false;
            self.serin_bits = 0;
        }
        if self.serout_delay > 0 {
            self.serout_delay -= 1;
            if self.serout_delay == 0 {
                self.shift_serial_output();
            }
        }
        self.tick_timers(tick64, tick15);
        self.serout_cycles += 1;

        if self.allpot != 0 {
            let fast = self.skctl & 0x04 != 0;
            if fast || tick15 {
                self.pot_count += 1;
                self.latch_pots();
            }
        }
        if tick15 && self.skctl & 0x02 != 0 {
            self.scan_key();
        }

        self.sample_sum += self.level as u32;
        self.speaker_cycles += self.speaker as u32;
        self.sample_cycles += 1;
        self.sample_phase += self.sample_step;
        if self.sample_phase >= 1.0 {
            self.sample_phase -= 1.0;
            self.finish_sample();
        }
    }

    /// The last cycle was longer than the others by `cycles`: in the Atari 7800
    /// the chip gets the CPU's clock, which some devices slow down.
    pub fn stretch(&mut self, cycles: f64) {
        self.sample_phase += self.sample_step * cycles;
    }

    #[inline]
    fn count_down(counter: &mut u8, period: u8) -> bool {
        *counter -= 1;
        if *counter == 0 {
            *counter = period;
            true
        } else {
            false
        }
    }

    /// The register shifts right, and RANDOM shows bits 8 to 15. In 9-bit mode
    /// the eight bits below are left out of the feedback. Initialization mode
    /// shifts in ones.
    #[inline]
    fn shift_poly17(&mut self, init: bool) {
        let end = if self.audctl & audctl::POLY9 != 0 {
            self.poly17 >> 8
        } else {
            self.poly17
        };
        let bit = if init { 1 } else { (end ^ end >> 5) & 1 };
        self.poly17 = self.poly17 >> 1 | bit << 16;
    }

    #[inline]
    fn tick_timers(&mut self, tick64: bool, tick15: bool) {
        let ctl = self.audctl;
        let slow = if ctl & audctl::CLOCK_15KHZ != 0 {
            tick15
        } else {
            tick64
        };
        let link12 = ctl & audctl::LINK_12 != 0;
        let link34 = ctl & audctl::LINK_34 != 0;

        // Stage 2: reload three cycles after an underflow, fire one later
        let mut fired = 0u8;
        let mut reload = 0u8;
        for (i, t) in self.timers.iter_mut().enumerate() {
            if t.delay > 0 {
                t.delay -= 1;
                match t.delay {
                    1 => reload |= 1 << i,
                    0 => fired |= 1 << i,
                    _ => {}
                }
            }
        }

        // Stage 1: count. The high half of a linked pair counts reloads of
        // the low half.
        let enable = [
            slow || ctl & audctl::FAST_1 != 0,
            if link12 { reload & 1 != 0 } else { slow },
            slow || ctl & audctl::FAST_3 != 0,
            if link34 { reload & 4 != 0 } else { slow },
        ];
        // Asynchronous receive holds timers 3 and 4 while waiting for a start bit
        let async_hold = self.skctl & 0x10 != 0 && !self.serin_running;
        if self.stimer == 0 {
            for (i, t) in self.timers.iter_mut().enumerate() {
                if !enable[i] || (async_hold && i >= 2) {
                    continue;
                }
                if t.count == 0 && t.delay == 0 {
                    t.delay = 4;
                }
                t.count = t.count.wrapping_sub(1);
            }
        }

        // The low half of a linked pair is only reloaded with the high half
        for (low, link) in [(0, link12), (2, link34)] {
            if link {
                reload &= !(1 << low);
                if reload & (2 << low) != 0 {
                    reload |= 1 << low;
                }
            }
        }
        if async_hold {
            reload |= 0x0C;
            self.timers[2].delay = 0;
            self.timers[3].delay = 0;
            fired &= 0x03;
        }
        if self.stimer > 0 {
            self.stimer -= 1;
            if self.stimer == 0 {
                reload = 0x0F;
            }
        }
        if self.resync > 0 {
            self.resync -= 1;
            if self.resync == 0 {
                reload |= 0x03;
                // They do not fire if they have just run out
                self.timers[0].delay = 0;
                self.timers[1].delay = 0;
            }
        }
        if reload != 0 {
            for (i, t) in self.timers.iter_mut().enumerate() {
                if reload & 1 << i != 0 {
                    t.count = self.audf[i];
                }
            }
        }
        if fired != 0 {
            self.fire_timers(fired);
        }
    }

    fn fire_timers(&mut self, fired: u8) {
        for i in 0..4 {
            if fired & 1 << i == 0 {
                continue;
            }
            let audc = self.audc[i];
            if audc & 0x80 != 0 || self.noise5 >> i & 1 != 0 {
                self.output[i] = if audc & 0x20 != 0 {
                    !self.output[i]
                } else if audc & 0x40 != 0 {
                    self.noise4 >> i & 1 != 0
                } else {
                    self.noise17 >> i & 1 != 0
                };
            }
        }
        if fired & 0x04 != 0 && self.audctl & audctl::HIGHPASS_1 != 0 {
            self.highpass[0] = self.output[0];
        }
        if fired & 0x08 != 0 && self.audctl & audctl::HIGHPASS_2 != 0 {
            self.highpass[1] = self.output[1];
        }
        self.update_level();

        for (timer, bit) in [(0, irq::TIMER1), (1, irq::TIMER2), (3, irq::TIMER4)] {
            if fired & 1 << timer != 0 {
                self.irqst &= !(bit & self.irqen);
            }
        }

        // Two-tone mode: timer 2, or timer 1 while a 1 bit is sent, clocks the
        // tone output and restarts both timers
        if self.skctl & 0x08 != 0 {
            let mark = self.serout_shift & 1 != 0 && self.skctl & 0x80 == 0;
            if fired & 0x02 != 0 || (fired & 0x01 != 0 && mark) {
                self.resync = 1;
            }
        }

        // Serial output clock: timer 4 or timer 2 through a divide-by-two
        let serial_timer = match self.skctl >> 4 & 0x07 {
            0 | 1 => None,
            6 | 7 => Some(1),
            _ => Some(3),
        };
        if serial_timer.is_some_and(|t| fired & 1 << t != 0) {
            self.serout_clock = !self.serout_clock;
            if self.serout_clock {
                self.serout_delay = SEROUT_DELAY;
            }
        }
        // Serial input clock: timer 4 the same way. Its first pulse after the
        // start of asynchronous receive is in the middle of the start bit.
        let input_clocked = self.skctl & 0x30 != 0;
        if input_clocked && fired & 0x08 != 0 && !self.init_mode() {
            self.serin_clock = !self.serin_clock;
            if self.serin_clock {
                self.shift_serial_input();
            }
        }
    }

    /// Take one bit from the serial input.
    fn shift_serial_input(&mut self) {
        if self.serin_bits == 0 {
            if self.serin_level {
                self.serin_running = false;
                return;
            }
            // Eight data bits and the stop bit follow
            self.serin_bits = 9;
            return;
        }
        self.serin_shift = self.serin_shift >> 1 | (self.serin_level as u16) << 8;
        self.serin_bits -= 1;
        if self.serin_bits > 0 {
            return;
        }
        self.serin_running = false;
        self.serin = self.serin_shift as u8;
        if !self.serin_level {
            // Framing error: no stop bit
            self.skstat_errors &= !0x80;
        }
        if self.irqen & irq::SERIN_READY != 0 {
            if self.irqst & irq::SERIN_READY == 0 {
                // Overrun: the previous byte was not acknowledged
                self.skstat_errors &= !0x20;
            }
            self.irqst &= !irq::SERIN_READY;
        }
    }

    /// One bit cell of the serial output.
    fn shift_serial_output(&mut self) {
        if self.serout_bits > 0 {
            self.serout_bits -= 1;
            if self.serout_bits > 0 {
                self.serout_shift = self.serout_shift >> 1 | 0x200;
            } else {
                self.sent = Some(SerialByte {
                    data: self.serout_data,
                    cycles: self.serout_cycles,
                });
            }
        }
        if self.serout_bits == 0 {
            if let Some(byte) = self.serout.take() {
                // Start bit, eight data bits (LSB first), stop bit
                self.serout_shift = 0x200 | (byte as u16) << 1;
                self.serout_bits = 10;
                self.serout_data = byte;
                self.serout_cycles = 0;
                self.irqst &= !(irq::SEROUT_READY & self.irqen);
            }
        }
    }

    /// Update the pot registers that are still counting.
    fn latch_pots(&mut self) {
        for i in 0..8 {
            if self.allpot & 1 << i != 0 {
                self.pot[i] = self.pot_count;
                if self.pot_count >= self.pot_position[i] {
                    self.allpot &= !(1 << i);
                }
            }
        }
        if self.pot_count >= POT_MAX {
            self.allpot = 0;
        }
    }

    /// Test one of the 64 key positions (one per 15 kHz tick).
    fn scan_key(&mut self) {
        let code = self.key_counter;
        self.key_counter = (code + 1) & 0x3F;
        match code {
            0x00 => self.control_latch = self.matrix.control,
            0x10 => self.shift_latch = self.matrix.shift,
            0x30 => {
                if self.matrix.brk && !self.break_latch {
                    self.irqst &= !(irq::BREAK & self.irqen);
                }
                self.break_latch = self.matrix.brk;
            }
            _ => {}
        }

        let down = self.matrix.keys >> code & 1 != 0;
        // Without debounce every comparison succeeds
        let same = self.skctl & 0x01 == 0 || code == self.key_compare;
        match self.key_state {
            KeyState::Up if down => {
                self.key_compare = code;
                self.key_state = KeyState::DebounceDown;
            }
            KeyState::DebounceDown if same && down => {
                self.kbcode = code
                    | if self.shift_latch { 0x40 } else { 0 }
                    | if self.control_latch { 0x80 } else { 0 };
                if self.irqen & irq::KEYBOARD != 0 {
                    if self.irqst & irq::KEYBOARD == 0 {
                        // Overrun: the previous key was never acknowledged
                        self.skstat_errors &= !0x40;
                    }
                    self.irqst &= !irq::KEYBOARD;
                }
                self.key_state = KeyState::Down;
            }
            KeyState::DebounceDown if same || down => self.key_state = KeyState::Up,
            KeyState::Down if same && !down => self.key_state = KeyState::DebounceUp,
            KeyState::DebounceUp if same => {
                self.key_state = if down { KeyState::Down } else { KeyState::Up };
            }
            _ => {}
        }
    }

    fn update_level(&mut self) {
        let mut level = 0;
        for i in 0..4 {
            let signal = self.output[i] ^ (i < 2 && self.highpass[i & 1]);
            if signal || self.audc[i] & 0x10 != 0 {
                level += self.audc[i] & 0x0F;
            }
        }
        self.level = level;
    }

    fn finish_sample(&mut self) {
        let level = self.sample_sum as f32 / self.sample_cycles as f32;
        let speaker = self.speaker_cycles as f32 / self.sample_cycles as f32;
        self.sample_sum = 0;
        self.speaker_cycles = 0;
        self.sample_cycles = 0;
        // The mixed output saturates: it is close to linear within one
        // channel's range, and two channels at full volume are only about
        // 1.5 times as loud as one.
        let mixed = 1.0 - (-level / 21.64).exp() + 0.3 * speaker;
        // The output is unipolar; remove the DC offset like the coupling
        // capacitor in the real audio path.
        self.dc += (mixed - self.dc) * 0.002;
        let sample = ((mixed - self.dc) * 24000.0).clamp(-32768.0, 32767.0) as i16;
        if self.samples.len() >= MAX_SAMPLES {
            self.samples.pop_front();
        }
        self.samples.push_back(sample);
    }

    /// Take `count` samples of the audio produced so far. If fewer are
    /// available the last one is held. If there are many more, the caller has
    /// skipped audio, and the oldest are dropped.
    pub fn take_samples(&mut self, count: usize) -> Vec<i16> {
        super::sampler::drop_skipped(&mut self.samples, count);
        (0..count)
            .map(|_| {
                if let Some(s) = self.samples.pop_front() {
                    self.last_sample = s;
                }
                self.last_sample
            })
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const AUDF1: u8 = 0;
    const AUDC1: u8 = 1;
    const AUDF2: u8 = 2;
    const AUDCTL: u8 = 8;
    const STIMER: u8 = 9;
    const RANDOM: u8 = 10;
    const POTGO: u8 = 11;
    const SEROUT: u8 = 13;
    const IRQEN: u8 = 14;
    const SKCTL: u8 = 15;

    fn running() -> Pokey {
        let mut p = Pokey::default();
        p.write(SKCTL, 0x03);
        p
    }

    /// Cycles from a STIMER write until `irqst` shows `bit`, then the period.
    fn timer_period(p: &mut Pokey, bit: u8) -> (u32, u32) {
        p.write(IRQEN, bit);
        p.write(STIMER, 0);
        let mut wait = || {
            let mut n = 0;
            while p.read(IRQEN) & bit != 0 {
                p.tick();
                n += 1;
                assert!(n < 1_000_000, "timer never fired");
            }
            p.write(IRQEN, 0);
            p.write(IRQEN, bit);
            n
        };
        (wait(), wait())
    }

    #[test]
    fn fast_timer_has_period_n_plus_4() {
        for n in [0, 1, 8, 255] {
            let mut p = running();
            p.write(AUDCTL, 0x40);
            p.write(AUDF1, n);
            assert_eq!(timer_period(&mut p, 0x01), (n as u32 + 8, n as u32 + 4));
        }
    }

    #[test]
    fn linked_fast_timer_has_period_n_plus_7() {
        for n in [0u16, 5, 0x0140, 0x1234] {
            let mut p = running();
            p.write(AUDCTL, 0x50);
            p.write(AUDF1, n as u8);
            p.write(AUDF2, (n >> 8) as u8);
            assert_eq!(timer_period(&mut p, 0x02).1, n as u32 + 7);
        }
    }

    #[test]
    fn slow_timers_use_the_28_and_114_cycle_clocks() {
        for (ctl, divisor) in [(0x00, 28), (0x01, 114)] {
            let mut p = running();
            p.write(AUDCTL, ctl);
            p.write(AUDF1, 9);
            assert_eq!(timer_period(&mut p, 0x01).1, 10 * divisor);
        }
    }

    #[test]
    fn noise_generator_sequences() {
        // Initialization mode locks RANDOM at $FF
        let mut p = Pokey::default();
        p.write(AUDCTL, 0x80);
        for _ in 0..9 {
            p.tick();
        }
        assert_eq!(p.read(RANDOM), 0xFF);

        p.write(SKCTL, 0x03);
        let bits = |p: &mut Pokey, f: fn(&Pokey) -> u8, n: usize| -> String {
            (0..n)
                .map(|_| {
                    let bit = if f(p) != 0 { '1' } else { '0' };
                    p.tick();
                    bit
                })
                .collect()
        };
        assert_eq!(bits(&mut p, |p| p.poly4 & 8, 15), "000011101100101");
        let mut p = running();
        assert_eq!(
            bits(&mut p, |p| p.poly5 & 16, 31),
            "0000011100100010101111011010011"
        );

        // RANDOM sampled once per scan line in 9-bit mode
        let mut p = running();
        p.write(AUDCTL, 0x80);
        let start = (0..511).position(|_| {
            p.tick();
            let mut q = p.clone();
            [0x00, 0xDF, 0xEE, 0x16, 0xB9].iter().all(|&expected| {
                let ok = q.read(RANDOM) == expected;
                (0..114).for_each(|_| q.tick());
                ok
            })
        });
        assert!(start.is_some());
    }

    #[test]
    fn noise_generator_periods() {
        for (ctl, period) in [(0x80, 511), (0x00, 131_071)] {
            let mut p = running();
            p.write(AUDCTL, ctl);
            for _ in 0..32 {
                p.tick();
            }
            let start = p.poly17;
            let mut n = 0;
            loop {
                p.tick();
                n += 1;
                // The low eight bits are not used in 9-bit mode
                if p.poly17 >> 8 == start >> 8 && (ctl != 0 || p.poly17 == start) {
                    break;
                }
            }
            assert_eq!(n, period);
        }
    }

    #[test]
    fn pot_scan_counts_scan_lines() {
        let mut p = running();
        p.set_pot(0, 114);
        p.set_pot(1, 20);
        p.write(POTGO, 0);
        for _ in 0..50 * 114 {
            p.tick();
        }
        assert_eq!(p.read(8) & 0x03, 0x01);
        assert_eq!(p.read(1), 20);
        assert_eq!(p.read(0), 50);
        for _ in 0..180 * 114 {
            p.tick();
        }
        assert_eq!(p.read(8), 0);
        assert_eq!(p.read(0), 114);
        assert_eq!(p.read(7), POT_MAX);
    }

    fn scan_frames(p: &mut Pokey, scans: u32) {
        for _ in 0..scans * 64 * 114 {
            p.tick();
        }
    }

    #[test]
    fn debounced_key_press() {
        let mut p = running();
        p.write(IRQEN, 0x40);
        p.set_keys(KeyMatrix {
            keys: 1 << 0x21,
            shift: true,
            ..Default::default()
        });
        scan_frames(&mut p, 3);
        assert_eq!(p.read(9), 0x61);
        assert!(p.irq_line());
        assert_eq!(p.read(15) & 0x0C, 0);
        p.set_keys(KeyMatrix::default());
        scan_frames(&mut p, 3);
        assert_eq!(p.read(15) & 0x0C, 0x0C);
        // Two keys at once are rejected
        p.write(IRQEN, 0);
        p.write(IRQEN, 0x40);
        p.set_keys(KeyMatrix {
            keys: 0x05,
            ..Default::default()
        });
        scan_frames(&mut p, 4);
        assert!(!p.irq_line());
    }

    #[test]
    fn break_key_is_edge_triggered() {
        let mut p = running();
        p.write(IRQEN, 0x80);
        p.set_keys(KeyMatrix {
            brk: true,
            ..Default::default()
        });
        scan_frames(&mut p, 2);
        assert!(p.irq_line());
        p.write(IRQEN, 0);
        p.write(IRQEN, 0x80);
        scan_frames(&mut p, 2);
        assert!(!p.irq_line());
    }

    #[test]
    fn serial_output_interrupts() {
        let mut p = running();
        p.write(SKCTL, 0x23);
        p.write(AUDCTL, 0x28);
        p.write(4, 0x28);
        p.write(6, 0x00);
        // Output complete is active while idle, even when disabled
        assert_eq!(p.read(IRQEN) & 0x08, 0);
        assert!(!p.irq_line());
        p.write(IRQEN, 0x10);
        p.write(SEROUT, 0x55);
        for _ in 0..200 {
            p.tick();
        }
        assert_eq!(p.read(IRQEN) & 0x18, 0x08);
        for _ in 0..10 * 2 * 47 {
            p.tick();
        }
        assert_eq!(p.read(IRQEN) & 0x08, 0);
    }

    #[test]
    fn pure_tone_frequency() {
        // 64 kHz / 73 / 2 = 437.8 Hz
        let mut p = running();
        p.write(AUDF1, 72);
        p.write(AUDC1, 0xAF);
        for _ in 0..NTSC_CLOCK as u32 / 5 {
            p.tick();
        }
        let samples = p.take_samples(8820);
        let rising = samples.windows(2).filter(|w| w[0] < 0 && w[1] >= 0).count();
        assert!((86..=89).contains(&rising), "{rising}");
    }

    #[test]
    fn volume_only_and_silence() {
        let mut p = running();
        p.write(AUDC1, 0x1F);
        assert_eq!(p.level, 15);
        p.write(AUDC1, 0x10);
        assert_eq!(p.level, 0);
    }

    #[test]
    fn save_state_round_trip() {
        let mut p = running();
        p.write(AUDCTL, 0x50);
        p.write(AUDF1, 33);
        for _ in 0..1000 {
            p.tick();
        }
        let json = serde_json::to_value(&p).unwrap();
        let mut q: Pokey = serde_json::from_value(json).unwrap();
        for _ in 0..1000 {
            p.tick();
            q.tick();
        }
        assert_eq!(p.read(RANDOM), q.read(RANDOM));
        assert_eq!(p.timers[0].count, q.timers[0].count);
    }
}

//! Intel 8254 Programmable Interval Timer (also covers the 8253 subset)
//!
//! Three independent 16-bit down counters clocked by an external CLK input
//! (1.193182 MHz in the IBM PC/AT). Each counter has a GATE input and an
//! OUT output and supports modes 0-5, binary or BCD counting, the four
//! read/write formats, counter latch commands and the 8254 read-back
//! command (count and status latching).
//!
//! The chip is host-agnostic: the owner clocks it with [`Pit8254::tick`],
//! drives the gates with [`Pit8254::set_gate`] and watches the outputs
//! (the PC wires OUT0 to IRQ 0 and OUT2 to the speaker).
//!
//! Reference: Intel 8254 Programmable Interval Timer data sheet
//! (order no. 231164), "Operation" and "Read-Back Command" sections.

/// Ports are addressed with A1:A0: 0-2 counters, 3 control word
pub const CONTROL: u8 = 3;

/// One counter of the 8254
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
struct Counter {
    /// Mode 0-5 (control word values 6 and 7 alias 2 and 3)
    mode: u8,
    /// Read/write format: 1 LSB only, 2 MSB only, 3 LSB then MSB
    rw: u8,
    /// BCD counting (4 decades) instead of binary
    bcd: bool,
    /// Count register: the last count written (CR)
    cr: u16,
    /// Counting element (CE). Mode 3 counts by two, so it is kept wide
    /// enough for odd counts of 65536.
    ce: u32,
    /// A count was written that has not reached the counting element yet
    load_pending: bool,
    /// Status bit 6: set when a count or control word is written and
    /// cleared when the count is loaded into the counting element
    null_count: bool,
    /// The counter has a valid count and runs (modes 1 and 5 wait for a
    /// gate trigger instead)
    armed: bool,
    /// Modes 1 and 5: a rising GATE edge was seen and the next CLK loads
    trigger: bool,
    /// Output latch (count latched by a latch or read-back command)
    ol: Option<u16>,
    /// Status latched by a read-back command
    status: Option<u8>,
    /// Next read returns the MSB (format 3)
    read_msb: bool,
    /// Next write is the MSB (format 3)
    write_msb: bool,
    /// LSB of a format 3 count written so far
    lsb: u8,
    out: bool,
    gate: bool,
}

impl Counter {
    fn new() -> Self {
        Self {
            mode: 0,
            rw: 3,
            bcd: false,
            cr: 0,
            ce: 0,
            load_pending: false,
            null_count: true,
            armed: false,
            trigger: false,
            ol: None,
            status: None,
            read_msb: false,
            write_msb: false,
            lsb: 0,
            out: false,
            gate: true,
        }
    }

    /// The count a CR value stands for (0 means the maximum count)
    fn initial(&self) -> u32 {
        match (self.cr, self.bcd) {
            (0, false) => 0x1_0000,
            (0, true) => 10_000,
            (v, false) => v as u32,
            (v, true) => bcd_to_bin(v),
        }
    }

    /// The counting element as it would be read
    fn visible(&self) -> u16 {
        let v = (self.ce & 0xFFFF) as u16;
        if self.bcd {
            bin_to_bcd((self.ce % 10_000) as u16)
        } else {
            v
        }
    }

    fn write_control(&mut self, cw: u8) {
        let rw = (cw >> 4) & 3;
        if rw == 0 {
            self.latch_count();
            return;
        }
        self.rw = rw;
        self.mode = match (cw >> 1) & 7 {
            6 => 2,
            7 => 3,
            m => m,
        };
        self.bcd = cw & 1 != 0;
        self.read_msb = false;
        self.write_msb = false;
        self.null_count = true;
        self.armed = false;
        self.load_pending = false;
        self.trigger = false;
        self.ol = None;
        self.status = None;
        // OUT is low after a mode 0 control word and high in every other mode
        self.out = self.mode != 0;
    }

    fn latch_count(&mut self) {
        if self.ol.is_none() {
            self.ol = Some(self.visible());
        }
    }

    fn latch_status(&mut self) {
        if self.status.is_none() {
            self.status = Some(
                (self.out as u8) << 7
                    | (self.null_count as u8) << 6
                    | self.rw << 4
                    | self.mode << 1
                    | self.bcd as u8,
            );
        }
    }

    fn write(&mut self, v: u8) {
        let complete = match self.rw {
            1 => {
                self.cr = v as u16;
                true
            }
            2 => {
                self.cr = (v as u16) << 8;
                true
            }
            _ => {
                if !self.write_msb {
                    self.lsb = v;
                    self.write_msb = true;
                    // Mode 0: writing the first byte stops the count
                    if self.mode == 0 {
                        self.armed = false;
                        self.out = false;
                    }
                    false
                } else {
                    self.write_msb = false;
                    self.cr = (v as u16) << 8 | self.lsb as u16;
                    true
                }
            }
        };
        if !complete {
            return;
        }
        self.null_count = true;
        match self.mode {
            0 => {
                self.out = false;
                self.load_pending = true;
                self.armed = true;
            }
            // Gate-triggered modes wait for a rising GATE edge
            1 | 5 => {}
            // Modes 2 and 3 take a new count at the end of the current
            // period, unless the counter was not running yet
            2 | 3 => {
                if !self.armed {
                    self.load_pending = true;
                    self.armed = true;
                }
            }
            _ => {
                // Mode 4: a new count is loaded on the next CLK
                self.load_pending = true;
                self.armed = true;
            }
        }
    }

    fn read(&mut self) -> u8 {
        if let Some(s) = self.status.take() {
            return s;
        }
        let value = self.ol.unwrap_or_else(|| self.visible());
        let (byte, done) = match self.rw {
            1 => (value as u8, true),
            2 => ((value >> 8) as u8, true),
            _ => {
                if !self.read_msb {
                    self.read_msb = true;
                    (value as u8, false)
                } else {
                    self.read_msb = false;
                    ((value >> 8) as u8, true)
                }
            }
        };
        if done {
            self.ol = None;
        }
        byte
    }

    fn set_gate(&mut self, level: bool) {
        let rising = level && !self.gate;
        self.gate = level;
        match self.mode {
            1 | 5 if rising => self.trigger = true,
            2 | 3 => {
                if !level {
                    // GATE low forces OUT high and stops the count
                    self.out = true;
                } else if rising && self.armed {
                    // Rising GATE reloads the counter on the next CLK
                    self.load_pending = true;
                }
            }
            _ => {}
        }
    }

    fn load_ce(&mut self) {
        self.ce = self.initial();
        self.load_pending = false;
        self.null_count = false;
    }

    /// Mode 3 load: odd counts spend one extra clock with OUT high
    fn load_square(&mut self) {
        let n = self.initial();
        self.ce = if n & 1 == 1 {
            if self.out {
                n + 1
            } else {
                n - 1
            }
        } else {
            n
        };
        self.load_pending = false;
        self.null_count = false;
    }

    fn dec(&mut self) {
        let wrap = if self.bcd { 10_000 } else { 0x1_0000 };
        self.ce = if self.ce == 0 { wrap - 1 } else { self.ce - 1 };
    }

    /// One CLK pulse. Returns true on a rising edge of OUT.
    fn clock(&mut self) -> bool {
        let before = self.out;
        match self.mode {
            0 => {
                if self.load_pending {
                    self.load_ce();
                } else if self.armed && self.gate {
                    self.dec();
                    if self.ce == 0 {
                        self.out = true;
                    }
                }
            }
            1 => {
                if self.trigger {
                    self.trigger = false;
                    self.load_ce();
                    self.armed = true;
                    self.out = false;
                } else if self.armed {
                    self.dec();
                    if self.ce == 0 {
                        self.out = true;
                        self.armed = false;
                    }
                }
            }
            2 => {
                if !self.armed {
                } else if self.load_pending {
                    self.load_ce();
                    self.out = true;
                } else if self.gate {
                    self.dec();
                    if self.ce == 1 {
                        self.out = false;
                    } else if self.ce == 0 {
                        self.out = true;
                        self.load_ce();
                    }
                }
            }
            3 => {
                if !self.armed {
                } else if self.load_pending {
                    self.out = true;
                    self.load_square();
                } else if self.gate {
                    self.ce = self.ce.saturating_sub(2);
                    if self.ce == 0 {
                        self.out = !self.out;
                        self.load_square();
                    }
                }
            }
            _ => {
                // Modes 4 (software) and 5 (hardware) triggered strobe
                let start = if self.mode == 4 {
                    self.load_pending
                } else {
                    self.trigger
                };
                if start {
                    self.trigger = false;
                    self.load_ce();
                    self.armed = true;
                    self.out = true;
                } else if !self.out {
                    // The strobe lasts one clock
                    self.out = true;
                } else if self.armed && (self.gate || self.mode == 5) {
                    self.dec();
                    if self.ce == 0 {
                        self.out = false;
                        self.armed = false;
                    }
                }
            }
        }
        !before && self.out
    }

    /// How many of the next CLK pulses only count down, without any change
    /// of OUT or a reload
    fn quiet_clocks(&self) -> u32 {
        let triggered = matches!(self.mode, 1 | 5);
        let waiting = if triggered {
            self.trigger
        } else {
            self.load_pending && (self.armed || matches!(self.mode, 0 | 4))
        };
        if waiting || (self.mode >= 4 && !self.out) {
            return 0;
        }
        if !self.armed || !(self.gate || triggered) {
            return u32::MAX;
        }
        match self.mode {
            2 => self.ce.saturating_sub(2),
            3 => self.ce.saturating_sub(1) / 2,
            _ => self.ce.saturating_sub(1),
        }
    }

    /// Let a count that waits for the next CLK reach the counting element
    fn finish_load(&mut self) {
        if self.load_pending && self.armed && !matches!(self.mode, 1 | 5) {
            self.clock();
        }
    }

    /// How many CLK pulses it takes until OUT rises. `None` if that is not foreseen.
    fn clocks_until_rise(&self) -> Option<u32> {
        let mut counter = self.clone();
        let mut clocks = 0;
        // A period has two parts at most, and there are single pulses between them.
        for _ in 0..8 {
            let quiet = counter.quiet_clocks();
            if quiet == u32::MAX {
                return None;
            }
            counter.clocks(quiet);
            clocks += quiet + 1;
            if counter.clock() {
                return Some(clocks);
            }
        }
        None
    }

    /// `n` CLK pulses. Returns the number of rising edges of OUT.
    fn clocks(&mut self, mut n: u32) -> u32 {
        let mut edges = 0;
        while n > 0 {
            let quiet = self.quiet_clocks().min(n);
            if quiet == 0 {
                edges += self.clock() as u32;
                n -= 1;
                continue;
            }
            if self.armed && (self.gate || matches!(self.mode, 1 | 5)) {
                self.ce -= if self.mode == 3 { 2 * quiet } else { quiet };
            }
            n -= quiet;
        }
        edges
    }
}

fn bcd_to_bin(v: u16) -> u32 {
    let d = |s: u16| ((v >> s) & 0xF).min(9) as u32;
    d(12) * 1000 + d(8) * 100 + d(4) * 10 + d(0)
}

fn bin_to_bcd(v: u16) -> u16 {
    (v / 1000 % 10) << 12 | (v / 100 % 10) << 8 | (v / 10 % 10) << 4 | (v % 10)
}

/// Intel 8254 with three counters
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct Pit8254 {
    counters: [Counter; 3],
}

impl Default for Pit8254 {
    fn default() -> Self {
        Self::new()
    }
}

impl Pit8254 {
    pub fn new() -> Self {
        Self {
            counters: [Counter::new(), Counter::new(), Counter::new()],
        }
    }

    /// For an owner whose bus cycles take longer than a CLK pulse: before a
    /// port of the chip is used, a count that waits for the next pulse has
    /// been loaded, also when the emulated time between the two accesses is
    /// shorter than that
    pub fn finish_loads(&mut self) {
        for counter in &mut self.counters {
            counter.finish_load();
        }
    }

    /// Power-on state: counters unprogrammed, gates high
    pub fn reset(&mut self) {
        *self = Self::new();
    }

    /// Write to address `a` (0-2 counter, 3 control word)
    pub fn write(&mut self, a: u8, v: u8) {
        match a & 3 {
            CONTROL => {
                let sc = v >> 6;
                if sc == 3 {
                    // Read-back: bit 5 = /COUNT, bit 4 = /STATUS, bits 3-1
                    // select counters 2-0. Status is latched before count.
                    for i in 0..3 {
                        if v & (2 << i) != 0 {
                            if v & 0x10 == 0 {
                                self.counters[i].latch_status();
                            }
                            if v & 0x20 == 0 {
                                self.counters[i].latch_count();
                            }
                        }
                    }
                } else {
                    self.counters[sc as usize].write_control(v);
                }
            }
            i => self.counters[i as usize].write(v),
        }
    }

    /// Read from address `a` (0-2 counter; the control word is write-only)
    pub fn read(&mut self, a: u8) -> u8 {
        match a & 3 {
            CONTROL => 0xFF,
            i => self.counters[i as usize].read(),
        }
    }

    /// Drive the GATE input of a counter
    pub fn set_gate(&mut self, counter: usize, level: bool) {
        self.counters[counter].set_gate(level);
    }

    pub fn gate(&self, counter: usize) -> bool {
        self.counters[counter].gate
    }

    /// Level of a counter's OUT pin
    pub fn out(&self, counter: usize) -> bool {
        self.counters[counter].out
    }

    /// The programmed count (CR) as a divisor, 0 standing for 65536
    pub fn divisor(&self, counter: usize) -> u32 {
        self.counters[counter].initial()
    }

    pub fn mode(&self, counter: usize) -> u8 {
        self.counters[counter].mode
    }

    /// How many clocks it takes until the OUT pin of `counter` rises, if nothing is written
    /// meanwhile. `None` if it does not, or not before a gate lets it.
    pub fn clocks_until_rise(&self, counter: usize) -> Option<u32> {
        self.counters[counter].clocks_until_rise()
    }

    /// Clock all counters `n` times. Returns how many rising edges each
    /// OUT pin produced.
    pub fn tick(&mut self, n: u32) -> [u32; 3] {
        std::array::from_fn(|i| self.counters[i].clocks(n))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn program(p: &mut Pit8254, c: u8, mode: u8, count: u16) {
        p.write(CONTROL, c << 6 | 0x30 | mode << 1);
        p.write(c, count as u8);
        p.write(c, (count >> 8) as u8);
    }

    #[test]
    fn a_rise_is_foreseen() {
        for mode in 0..6 {
            for count in [2, 3, 7, 10, 0x1234, 0] {
                for before in [0, 1, 2, 3, 5, 1000, 70_000] {
                    let mut pit = Pit8254::new();
                    program(&mut pit, 0, mode, count);
                    if matches!(mode, 1 | 5) {
                        pit.set_gate(0, false);
                        pit.set_gate(0, true);
                    }
                    pit.tick(before);
                    let foreseen = pit.clocks_until_rise(0);
                    let rise = (1..200_000).find(|_| pit.counters[0].clock());
                    assert_eq!(foreseen, rise, "{mode} {count} {before}");
                }
            }
        }
    }

    /// Many clocks at once are the same as one at a time
    #[test]
    fn clocks_can_be_joined() {
        for mode in 0..6 {
            for count in [1, 2, 3, 7, 10, 0x1234] {
                for gate in [0, 40, 90] {
                    let mut one = Pit8254::new();
                    program(&mut one, 0, mode, count);
                    let mut many = one.clone();
                    let mut edges = [0, 0];
                    for step in 0..200 {
                        if step == gate {
                            one.set_gate(0, false);
                            many.set_gate(0, false);
                        }
                        if step == gate + 5 {
                            one.set_gate(0, true);
                            many.set_gate(0, true);
                        }
                        let n = [1, 5, 64, 2, 1000][step % 5];
                        for _ in 0..n {
                            edges[0] += one.counters[0].clock() as u32;
                        }
                        edges[1] += many.tick(n)[0];
                        assert_eq!(edges[0], edges[1]);
                        assert_eq!(one.out(0), many.out(0));
                        assert_eq!(one.counters[0].ce, many.counters[0].ce);
                    }
                }
            }
        }
    }

    #[test]
    fn mode2_rate_generator_period_and_edges() {
        let mut p = Pit8254::new();
        program(&mut p, 0, 2, 10);
        p.tick(1); // load
        assert!(p.out(0));
        let e = p.tick(100);
        assert_eq!(e[0], 10, "one rising edge per 10 clocks");
    }

    #[test]
    fn mode3_square_wave_odd_count() {
        let mut p = Pit8254::new();
        program(&mut p, 2, 3, 5);
        p.tick(1);
        let mut high = 0;
        for _ in 0..50 {
            p.tick(1);
            high += p.out(2) as u32;
        }
        // 5: three clocks high, two low per period
        assert_eq!(high, 30);
    }

    #[test]
    fn mode0_terminal_count() {
        let mut p = Pit8254::new();
        program(&mut p, 0, 0, 3);
        assert!(!p.out(0));
        p.tick(1); // load
        p.tick(2);
        assert!(!p.out(0));
        assert_eq!(p.tick(1)[0], 1);
        assert!(p.out(0));
    }

    #[test]
    fn latch_holds_value_until_both_bytes_read() {
        let mut p = Pit8254::new();
        program(&mut p, 0, 2, 1000);
        p.tick(11); // load + 10
        p.write(CONTROL, 0x00); // latch counter 0
        p.tick(5);
        assert_eq!(p.read(0), (990 & 0xFF) as u8);
        p.tick(5);
        assert_eq!(p.read(0), (990 >> 8) as u8);
        // released: the next read follows the counter
        assert_eq!(p.read(0), (980 & 0xFF) as u8);
        assert_eq!(p.read(0), (980 >> 8) as u8);
        // a second latch takes a fresh value
        p.write(CONTROL, 0x00);
        assert_eq!(p.read(0), (980 & 0xFF) as u8);
        p.read(0);
    }

    #[test]
    fn read_back_latches_count_repeatedly() {
        let mut p = Pit8254::new();
        program(&mut p, 0, 2, 0x1234);
        p.tick(1);
        let mut last = None;
        for _ in 0..3 {
            p.write(CONTROL, 0xD2); // read-back: latch count of counter 0
            let v = p.read(0) as u16 | (p.read(0) as u16) << 8;
            if let Some(l) = last {
                assert_eq!(l - v, 7, "each read-back sees the running count");
            }
            last = Some(v);
            p.tick(7);
        }
    }

    #[test]
    fn read_back_status() {
        let mut p = Pit8254::new();
        p.write(CONTROL, 0x36); // counter 0, LSB/MSB, mode 3, binary
        p.write(CONTROL, 0xE2); // read-back status of counter 0
        assert_eq!(p.read(0), 0x40 | 0x80 | 0x36, "null count, OUT high");
        p.write(0, 0);
        p.write(0, 0);
        p.tick(1);
        p.write(CONTROL, 0xC2); // status and count
        assert_eq!(p.read(0) & 0x40, 0, "count loaded");
        p.read(0);
        p.read(0);
    }

    #[test]
    fn gate_controls_counter2() {
        let mut p = Pit8254::new();
        p.set_gate(2, false);
        program(&mut p, 2, 3, 4);
        assert_eq!(p.tick(20)[2], 0);
        p.set_gate(2, true);
        assert!(p.tick(20)[2] >= 4);
    }

    #[test]
    fn bcd_counting() {
        let mut p = Pit8254::new();
        p.write(CONTROL, 0x31); // counter 0, LSB/MSB, mode 0, BCD
        p.write(0, 0x00);
        p.write(0, 0x10); // 1000 BCD
        p.tick(1);
        p.tick(1);
        p.write(CONTROL, 0x00);
        assert_eq!(p.read(0), 0x99);
        assert_eq!(p.read(0), 0x09);
    }
}

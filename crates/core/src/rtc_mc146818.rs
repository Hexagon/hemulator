//! Motorola MC146818A Real-Time Clock with CMOS RAM
//!
//! The MC146818A keeps time of day and date, generates periodic, alarm and
//! update-ended interrupts, and holds 50 bytes of battery-backed RAM. The IBM
//! PC/AT accesses it through an index port (0x70) and a data port (0x71) and
//! wires its IRQ output to IRQ 8. Many compatible chips (e.g. DS12885) extend
//! the RAM to 114 bytes (128 addressable registers), which is what this
//! implementation provides.
//!
//! # Features
//! - Seconds, minutes, hours, day of week, date, month, year registers
//! - BCD or binary data mode (register B DM bit), 12/24 hour mode (24/12 bit)
//! - Time advances from emulated time, with SET bit to freeze updates
//! - Update-in-progress (UIP) flag in register A for 244 µs before each update
//! - Periodic interrupt with programmable rate (RS3-RS0)
//! - Alarm interrupt with "don't care" (0xC0-0xFF) alarm fields
//! - Update-ended interrupt
//! - Register C interrupt flags cleared on read, IRQF summary bit
//! - Register D valid RAM and time (VRT) bit
//! - Address register bit 7 (NMI mask on the PC) is ignored for indexing
//!
//! # References
//! - Motorola MC146818A datasheet
//! - Dallas DS12885 datasheet (extended RAM)
//! - OSDev Wiki: CMOS <https://wiki.osdev.org/CMOS>
//! - IBM PC/AT Technical Reference, CMOS RAM address map

use serde::{Deserialize, Serialize};

/// Register indices
pub const REG_SECONDS: usize = 0x00;
pub const REG_SECONDS_ALARM: usize = 0x01;
pub const REG_MINUTES: usize = 0x02;
pub const REG_MINUTES_ALARM: usize = 0x03;
pub const REG_HOURS: usize = 0x04;
pub const REG_HOURS_ALARM: usize = 0x05;
pub const REG_DAY_OF_WEEK: usize = 0x06;
pub const REG_DAY_OF_MONTH: usize = 0x07;
pub const REG_MONTH: usize = 0x08;
pub const REG_YEAR: usize = 0x09;
pub const REG_A: usize = 0x0A;
pub const REG_B: usize = 0x0B;
pub const REG_C: usize = 0x0C;
pub const REG_D: usize = 0x0D;

const REG_A_UIP: u8 = 0x80;
const REG_B_SET: u8 = 0x80;
const REG_B_PIE: u8 = 0x40;
const REG_B_AIE: u8 = 0x20;
const REG_B_UIE: u8 = 0x10;
const REG_B_DM_BINARY: u8 = 0x04;
const REG_B_24H: u8 = 0x02;
const REG_C_IRQF: u8 = 0x80;
const REG_C_PF: u8 = 0x40;
const REG_C_AF: u8 = 0x20;
const REG_C_UF: u8 = 0x10;

const NS_PER_SECOND: u64 = 1_000_000_000;
/// The UIP bit is set this long before an update (244 µs)
const UIP_WINDOW_NS: u64 = 244_000;

/// Calendar time used to seed the clock
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct RtcDateTime {
    pub year: u16,
    pub month: u8,
    pub day: u8,
    pub hour: u8,
    pub minute: u8,
    pub second: u8,
    /// 1 = Sunday .. 7 = Saturday
    pub weekday: u8,
}

impl RtcDateTime {
    /// Derive a calendar time from seconds since 1970-01-01 00:00:00
    pub fn from_unix(secs: u64) -> Self {
        let days = secs / 86_400;
        let rem = secs % 86_400;
        // Civil-from-days (Howard Hinnant's algorithm)
        let z = days as i64 + 719_468;
        let era = z.div_euclid(146_097);
        let doe = z.rem_euclid(146_097);
        let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
        let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
        let mp = (5 * doy + 2) / 153;
        let day = (doy - (153 * mp + 2) / 5 + 1) as u8;
        let month = if mp < 10 { mp + 3 } else { mp - 9 } as u8;
        let year = (yoe + era * 400 + if month <= 2 { 1 } else { 0 }) as u16;
        // 1970-01-01 was a Thursday (weekday 5 with Sunday = 1)
        let weekday = ((days + 4) % 7) as u8 + 1;
        Self {
            year,
            month,
            day,
            hour: (rem / 3600) as u8,
            minute: ((rem / 60) % 60) as u8,
            second: (rem % 60) as u8,
            weekday,
        }
    }

    /// Local time of the host, which is what these machines keep in their clock
    pub fn now() -> Self {
        Self::from_local(chrono::Local::now())
    }

    fn from_local<Tz: chrono::TimeZone>(time: chrono::DateTime<Tz>) -> Self {
        let local = time.naive_local().and_utc();
        Self::from_unix(local.timestamp().max(0) as u64)
    }
}

pub(crate) fn days_in_month(month: u8, year: u16) -> u8 {
    match month {
        1 | 3 | 5 | 7 | 8 | 10 | 12 => 31,
        4 | 6 | 9 | 11 => 30,
        2 => {
            let leap =
                (year.is_multiple_of(4) && !year.is_multiple_of(100)) || year.is_multiple_of(400);
            if leap {
                29
            } else {
                28
            }
        }
        _ => 31,
    }
}

fn to_bcd(v: u8) -> u8 {
    ((v / 10) << 4) | (v % 10)
}

fn from_bcd(v: u8) -> u8 {
    (v >> 4) * 10 + (v & 0x0F)
}

/// MC146818A RTC and CMOS RAM
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Mc146818 {
    /// Register file and RAM (128 bytes)
    #[serde(with = "serde_bytes_128")]
    regs: [u8; 128],
    /// Selected register (port 0x70)
    index: u8,
    /// Nanoseconds into the current second
    sub_second_ns: u64,
    /// Nanoseconds into the current periodic interrupt period
    periodic_ns: u64,
    /// Century byte location (IBM: 0x32), updated on year rollover
    century_register: Option<usize>,
    /// Current IRQ output level
    irq: bool,
}

mod serde_bytes_128 {
    use serde::{Deserialize, Deserializer, Serialize, Serializer};

    pub fn serialize<S: Serializer>(v: &[u8; 128], s: S) -> Result<S::Ok, S::Error> {
        v.as_slice().serialize(s)
    }

    pub fn deserialize<'de, D: Deserializer<'de>>(d: D) -> Result<[u8; 128], D::Error> {
        let v: Vec<u8> = Vec::deserialize(d)?;
        let mut out = [0u8; 128];
        let n = v.len().min(128);
        out[..n].copy_from_slice(&v[..n]);
        Ok(out)
    }
}

impl Default for Mc146818 {
    fn default() -> Self {
        Self::new(RtcDateTime::from_unix(0))
    }
}

impl Mc146818 {
    /// Create an RTC seeded with `time`, in BCD 24-hour mode (PC default)
    pub fn new(time: RtcDateTime) -> Self {
        let mut rtc = Self {
            regs: [0; 128],
            index: 0,
            sub_second_ns: 0,
            periodic_ns: 0,
            century_register: Some(0x32),
            irq: false,
        };
        rtc.regs[REG_A] = 0x26; // 32.768 kHz time base, 1024 Hz periodic rate
        rtc.regs[REG_B] = REG_B_24H;
        rtc.regs[REG_D] = 0x80; // Valid RAM and time
        rtc.set_time(time);
        rtc
    }

    /// Choose where (if anywhere) the century byte lives
    pub fn set_century_register(&mut self, reg: Option<usize>) {
        self.century_register = reg;
    }

    fn binary(&self) -> bool {
        self.regs[REG_B] & REG_B_DM_BINARY != 0
    }

    fn encode(&self, v: u8) -> u8 {
        if self.binary() {
            v
        } else {
            to_bcd(v)
        }
    }

    fn decode(&self, v: u8) -> u8 {
        if self.binary() {
            v
        } else {
            from_bcd(v)
        }
    }

    fn encode_hour(&self, hour24: u8) -> u8 {
        if self.regs[REG_B] & REG_B_24H != 0 {
            self.encode(hour24)
        } else {
            let pm = hour24 >= 12;
            let h12 = match hour24 % 12 {
                0 => 12,
                h => h,
            };
            self.encode(h12) | if pm { 0x80 } else { 0 }
        }
    }

    fn decode_hour(&self, raw: u8) -> u8 {
        if self.regs[REG_B] & REG_B_24H != 0 {
            self.decode(raw)
        } else {
            let pm = raw & 0x80 != 0;
            let h = self.decode(raw & 0x7F) % 12;
            if pm {
                h + 12
            } else {
                h
            }
        }
    }

    /// Set the clock registers to `time`
    pub fn set_time(&mut self, time: RtcDateTime) {
        self.regs[REG_SECONDS] = self.encode(time.second);
        self.regs[REG_MINUTES] = self.encode(time.minute);
        self.regs[REG_HOURS] = self.encode_hour(time.hour);
        self.regs[REG_DAY_OF_WEEK] = self.encode(time.weekday);
        self.regs[REG_DAY_OF_MONTH] = self.encode(time.day);
        self.regs[REG_MONTH] = self.encode(time.month);
        self.regs[REG_YEAR] = self.encode((time.year % 100) as u8);
        if let Some(c) = self.century_register {
            self.regs[c] = self.encode((time.year / 100) as u8);
        }
    }

    /// Read the clock registers as a calendar time
    pub fn time(&self) -> RtcDateTime {
        let century = self
            .century_register
            .map(|c| self.decode(self.regs[c]) as u16)
            .unwrap_or(19);
        RtcDateTime {
            year: century * 100 + self.decode(self.regs[REG_YEAR]) as u16,
            month: self.decode(self.regs[REG_MONTH]),
            day: self.decode(self.regs[REG_DAY_OF_MONTH]),
            hour: self.decode_hour(self.regs[REG_HOURS]),
            minute: self.decode(self.regs[REG_MINUTES]),
            second: self.decode(self.regs[REG_SECONDS]),
            weekday: self.decode(self.regs[REG_DAY_OF_WEEK]),
        }
    }

    /// Write the index port (0x70). Bit 7 is the NMI mask on the PC.
    pub fn write_index(&mut self, value: u8) {
        self.index = value & 0x7F;
    }

    /// Currently selected register
    pub fn index(&self) -> u8 {
        self.index
    }

    /// Read the data port (0x71)
    pub fn read_data(&mut self) -> u8 {
        let idx = self.index as usize;
        match idx {
            REG_A => {
                let uip = if self.update_in_progress() {
                    REG_A_UIP
                } else {
                    0
                };
                (self.regs[REG_A] & 0x7F) | uip
            }
            REG_C => {
                let value = self.regs[REG_C];
                self.regs[REG_C] = 0;
                self.update_irq();
                value
            }
            _ => self.regs[idx],
        }
    }

    /// Write the data port (0x71)
    pub fn write_data(&mut self, value: u8) {
        let idx = self.index as usize;
        match idx {
            REG_A => self.regs[REG_A] = value & 0x7F, // UIP is read-only
            REG_B => {
                let mut v = value;
                if v & REG_B_SET != 0 {
                    // Setting SET clears UIE
                    v &= !REG_B_UIE;
                }
                self.regs[REG_B] = v;
                self.update_irq();
            }
            REG_C | REG_D => {} // Read-only
            _ => self.regs[idx] = value,
        }
    }

    /// Direct RAM read without side effects (for host-side BIOS code)
    pub fn peek(&self, reg: usize) -> u8 {
        self.regs[reg & 0x7F]
    }

    /// Direct RAM write without side effects (for host-side BIOS code)
    pub fn poke(&mut self, reg: usize, value: u8) {
        self.regs[reg & 0x7F] = value;
    }

    /// IBM-compatible checksum over 0x10-0x2D stored at 0x2E/0x2F
    pub fn update_pc_checksum(&mut self) {
        let sum: u16 = self.regs[0x10..=0x2D].iter().map(|&b| b as u16).sum();
        self.regs[0x2E] = (sum >> 8) as u8;
        self.regs[0x2F] = sum as u8;
    }

    fn update_in_progress(&self) -> bool {
        self.regs[REG_B] & REG_B_SET == 0
            && self.divider_running()
            && self.sub_second_ns >= NS_PER_SECOND - UIP_WINDOW_NS
    }

    fn divider_running(&self) -> bool {
        // DV2-DV0 = 010 selects the 32.768 kHz time base; 11x holds reset
        (self.regs[REG_A] >> 4) & 0x07 == 0x02
    }

    /// Periodic interrupt period in nanoseconds, if enabled by RS bits
    fn periodic_period_ns(&self) -> Option<u64> {
        let rs = self.regs[REG_A] & 0x0F;
        if rs == 0 {
            return None;
        }
        // 32.768 kHz base: rates 1 and 2 are 256 Hz and 128 Hz,
        // 3..15 give 32768 >> (rs - 1)
        let hz: u64 = match rs {
            1 => 256,
            2 => 128,
            n => 32_768 >> (n - 1),
        };
        Some(NS_PER_SECOND / hz)
    }

    fn update_irq(&mut self) {
        let b = self.regs[REG_B];
        let c = self.regs[REG_C] & 0x70;
        let active = (c & REG_C_PF != 0 && b & REG_B_PIE != 0)
            || (c & REG_C_AF != 0 && b & REG_B_AIE != 0)
            || (c & REG_C_UF != 0 && b & REG_B_UIE != 0);
        if active {
            self.regs[REG_C] |= REG_C_IRQF;
        } else {
            self.regs[REG_C] &= !REG_C_IRQF;
        }
        self.irq = active;
    }

    /// IRQ output level (active high on the PC after inversion)
    pub fn irq(&self) -> bool {
        self.irq
    }

    /// Time until the next periodic interrupt, if it is on
    pub fn ns_until_periodic(&self) -> Option<u64> {
        if !self.divider_running() || self.regs[REG_B] & REG_B_PIE == 0 {
            return None;
        }
        Some(self.periodic_period_ns()?.saturating_sub(self.periodic_ns))
    }

    /// Advance emulated time by `ns` nanoseconds
    pub fn advance(&mut self, ns: u64) {
        if !self.divider_running() {
            return;
        }
        if let Some(period) = self.periodic_period_ns() {
            self.periodic_ns += ns;
            if self.periodic_ns >= period {
                self.periodic_ns %= period;
                self.regs[REG_C] |= REG_C_PF;
            }
        }
        self.sub_second_ns += ns;
        while self.sub_second_ns >= NS_PER_SECOND {
            self.sub_second_ns -= NS_PER_SECOND;
            if self.regs[REG_B] & REG_B_SET == 0 {
                self.tick_second();
                self.regs[REG_C] |= REG_C_UF;
                if self.alarm_matches() {
                    self.regs[REG_C] |= REG_C_AF;
                }
            }
        }
        self.update_irq();
    }

    fn alarm_matches(&self) -> bool {
        let field = |alarm: usize, cur: usize| {
            let a = self.regs[alarm];
            a & 0xC0 == 0xC0 || a == self.regs[cur]
        };
        field(REG_SECONDS_ALARM, REG_SECONDS)
            && field(REG_MINUTES_ALARM, REG_MINUTES)
            && field(REG_HOURS_ALARM, REG_HOURS)
    }

    fn tick_second(&mut self) {
        let mut t = self.time();
        t.second += 1;
        if t.second >= 60 {
            t.second = 0;
            t.minute += 1;
            if t.minute >= 60 {
                t.minute = 0;
                t.hour += 1;
                if t.hour >= 24 {
                    t.hour = 0;
                    t.weekday = t.weekday % 7 + 1;
                    t.day += 1;
                    if t.day > days_in_month(t.month, t.year) {
                        t.day = 1;
                        t.month += 1;
                        if t.month > 12 {
                            t.month = 1;
                            t.year += 1;
                        }
                    }
                }
            }
        }
        self.set_time(t);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample() -> RtcDateTime {
        RtcDateTime {
            year: 1992,
            month: 4,
            day: 6,
            hour: 23,
            minute: 59,
            second: 58,
            weekday: 2,
        }
    }

    fn read(rtc: &mut Mc146818, reg: u8) -> u8 {
        rtc.write_index(reg);
        rtc.read_data()
    }

    fn write(rtc: &mut Mc146818, reg: u8, v: u8) {
        rtc.write_index(reg);
        rtc.write_data(v);
    }

    #[test]
    fn bcd_registers() {
        let mut rtc = Mc146818::new(sample());
        assert_eq!(read(&mut rtc, 0x00), 0x58);
        assert_eq!(read(&mut rtc, 0x02), 0x59);
        assert_eq!(read(&mut rtc, 0x04), 0x23);
        assert_eq!(read(&mut rtc, 0x07), 0x06);
        assert_eq!(read(&mut rtc, 0x08), 0x04);
        assert_eq!(read(&mut rtc, 0x09), 0x92);
        assert_eq!(read(&mut rtc, 0x32), 0x19);
        assert_eq!(read(&mut rtc, 0x0D), 0x80);
    }

    #[test]
    fn time_rolls_over_midnight() {
        let mut rtc = Mc146818::new(sample());
        rtc.advance(2 * NS_PER_SECOND);
        let t = rtc.time();
        assert_eq!((t.hour, t.minute, t.second), (0, 0, 0));
        assert_eq!(t.day, 7);
        assert_eq!(t.weekday, 3);
    }

    #[test]
    fn year_and_century_rollover() {
        let mut rtc = Mc146818::new(RtcDateTime {
            year: 1999,
            month: 12,
            day: 31,
            hour: 23,
            minute: 59,
            second: 59,
            weekday: 6,
        });
        rtc.advance(NS_PER_SECOND);
        let t = rtc.time();
        assert_eq!((t.year, t.month, t.day), (2000, 1, 1));
        assert_eq!(read(&mut rtc, 0x32), 0x20);
    }

    #[test]
    fn leap_day() {
        let mut rtc = Mc146818::new(RtcDateTime {
            year: 2000,
            month: 2,
            day: 28,
            hour: 23,
            minute: 59,
            second: 59,
            weekday: 2,
        });
        rtc.advance(NS_PER_SECOND);
        assert_eq!(rtc.time().day, 29);
    }

    #[test]
    fn set_bit_freezes_clock() {
        let mut rtc = Mc146818::new(sample());
        write(&mut rtc, 0x0B, 0x82);
        rtc.advance(5 * NS_PER_SECOND);
        assert_eq!(rtc.time().second, 58);
        write(&mut rtc, 0x00, 0x10);
        write(&mut rtc, 0x0B, 0x02);
        rtc.advance(NS_PER_SECOND);
        assert_eq!(rtc.time().second, 11);
    }

    #[test]
    fn binary_and_12h_modes() {
        let mut rtc = Mc146818::new(sample());
        write(&mut rtc, 0x0B, 0x04); // binary, 12h
        rtc.set_time(sample());
        assert_eq!(read(&mut rtc, 0x00), 58);
        assert_eq!(read(&mut rtc, 0x04), 0x80 | 11); // 11 PM
        assert_eq!(rtc.time().hour, 23);
    }

    #[test]
    fn uip_flag_before_update() {
        let mut rtc = Mc146818::new(sample());
        assert_eq!(read(&mut rtc, 0x0A) & 0x80, 0);
        rtc.advance(NS_PER_SECOND - 100_000);
        assert_eq!(read(&mut rtc, 0x0A) & 0x80, 0x80);
    }

    #[test]
    fn periodic_interrupt() {
        let mut rtc = Mc146818::new(sample());
        write(&mut rtc, 0x0A, 0x26); // 1024 Hz
        write(&mut rtc, 0x0B, 0x42); // PIE
        rtc.advance(NS_PER_SECOND / 2048);
        assert!(!rtc.irq());
        rtc.advance(NS_PER_SECOND / 1024);
        assert!(rtc.irq());
        assert_eq!(read(&mut rtc, 0x0C) & 0xC0, 0xC0);
        assert!(!rtc.irq());
        assert_eq!(read(&mut rtc, 0x0C), 0);
    }

    #[test]
    fn alarm_interrupt_with_dont_care() {
        let mut rtc = Mc146818::new(sample());
        write(&mut rtc, 0x01, 0x00); // seconds = 00
        write(&mut rtc, 0x03, 0xC0); // any minute
        write(&mut rtc, 0x05, 0xC0); // any hour
        write(&mut rtc, 0x0B, 0x22); // AIE
        rtc.advance(NS_PER_SECOND);
        assert!(!rtc.irq());
        rtc.advance(NS_PER_SECOND);
        assert!(rtc.irq());
        assert_eq!(read(&mut rtc, 0x0C) & 0x20, 0x20);
    }

    #[test]
    fn update_ended_interrupt() {
        let mut rtc = Mc146818::new(sample());
        write(&mut rtc, 0x0B, 0x12); // UIE
        rtc.advance(NS_PER_SECOND);
        assert!(rtc.irq());
    }

    #[test]
    fn ram_and_checksum() {
        let mut rtc = Mc146818::new(sample());
        write(&mut rtc, 0x10, 0x40);
        write(&mut rtc, 0x15, 0x80);
        write(&mut rtc, 0x16, 0x02);
        rtc.update_pc_checksum();
        assert_eq!(read(&mut rtc, 0x2E), 0x00);
        assert_eq!(read(&mut rtc, 0x2F), 0xC2);
        write(&mut rtc, 0x8F, 0x0A); // NMI mask bit ignored for indexing
        assert_eq!(rtc.peek(0x0F), 0x0A);
    }

    #[test]
    fn the_clock_has_the_local_time() {
        let zone = chrono::FixedOffset::east_opt(3600).unwrap();
        // 23:30 UTC on 28 February 2026, a Saturday
        let time = chrono::DateTime::from_timestamp(1_772_321_400, 0).unwrap();
        let t = RtcDateTime::from_local(time.with_timezone(&zone));
        assert_eq!((t.year, t.month, t.day), (2026, 3, 1));
        assert_eq!((t.hour, t.minute, t.weekday), (0, 30, 1));
    }

    #[test]
    fn from_unix_epoch() {
        let t = RtcDateTime::from_unix(0);
        assert_eq!((t.year, t.month, t.day, t.weekday), (1970, 1, 1, 5));
        let t = RtcDateTime::from_unix(951_782_400); // 2000-02-29 00:00:00
        assert_eq!((t.year, t.month, t.day), (2000, 2, 29));
    }
}
